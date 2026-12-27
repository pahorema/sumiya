//! Where the reader is, written behind their back.
//!
//! A page turn only notes the position in memory. One write a moment later carries the
//! last position of every chapter that moved, and closing the application waits for it.
use crate::{Library, chapters, lock, row};
use std::{
    sync::{MutexGuard, atomic::Ordering},
    time::Duration,
};
use sumiya_core::{ChapterId, Ctl, Event, MangaId, Priority, Result, Timestamp};
use sumiya_database::{OptionalExtension, params};

const DELAY: Duration = Duration::from_millis(800);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub chapter: ChapterId,
    /// The page on screen, counted from zero.
    pub page: u32,
    /// How far into that page, 0 to 1.
    pub offset: f32,
    /// How many pages the chapter has.
    pub pages: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct Pending {
    last: Progress,
    at: Timestamp,
    finished: bool,
    /// Only the settings revision at the time of the turn may authorise it.
    unverified: bool,
}

impl Library {
    /// Remember the position in a chapter. Returns at once, from any thread.
    pub fn progress(&self, now: Progress) {
        let (policy, revision) = self.policy_now();
        if policy.is_some_and(|p| p.incognito) || now.pages == 0 {
            return;
        }
        if policy.is_none() {
            self.warm();
        }
        let page = now.page.min(now.pages - 1);
        let offset = if now.offset.is_finite() {
            now.offset.clamp(0., 1.)
        } else {
            0.
        };
        let next = Pending {
            last: Progress {
                page,
                offset,
                ..now
            },
            at: Timestamp::now(),
            finished: page + 1 == now.pages,
            unverified: policy.is_none(),
        };
        lock(&self.0.pending)
            .entry((revision, now.chapter))
            .and_modify(|p| {
                *p = Pending {
                    finished: p.finished || next.finished,
                    ..next
                };
            })
            .or_insert(next);
        self.schedule_progress(DELAY);
    }

    fn schedule_progress(&self, delay: Duration) {
        if self.0.scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let library = self.clone();
        self.0.exec.vital(async move {
            let exec = library.0.exec.clone();
            tokio::select! {
                () = tokio::time::sleep(delay) => {}
                () = exec.stopping().cancelled() => {}
            }
            library.0.scheduled.store(false, Ordering::Release);
            let work = library.clone();
            let written = exec
                .disk(&Ctl::new(Priority::Adjacent), move || work.flush_progress())
                .await;
            if let Err(e) = written {
                tracing::error!("saving positions: {e:#}");
            }
        });
    }

    /// Write the positions noted so far, now.
    pub fn flush_progress(&self) -> Result<()> {
        self.settle_progress().map(drop)
    }

    /// Keep later turns queued until the caller finishes changing history.
    pub(super) fn settle_progress(&self) -> Result<MutexGuard<'_, ()>> {
        let settling = lock(&self.0.settling);
        self.write_progress()?;
        Ok(settling)
    }

    fn write_progress(&self) -> Result<()> {
        let mut batch = std::mem::take(&mut *lock(&self.0.pending));
        if batch.is_empty() {
            return Ok(());
        }
        let (policy, revision) = self.read_policy();
        batch.retain(|(at, _), p| {
            if p.unverified && (*at != revision || policy.incognito) {
                return false;
            }
            p.unverified = false;
            true
        });
        if batch.is_empty() {
            return Ok(());
        }
        let mut touched: Vec<(MangaId, ChapterId)> = Vec::with_capacity(batch.len());
        let written = self.write(|tx| {
            for p in batch.values() {
                let manga = tx
                    .prepare_cached(
                        "UPDATE chapter SET progress=?1,offset=?2,visited=?3,pages=?4,finished=max(finished,?5) WHERE id=?6
                         RETURNING manga",
                    )?
                    .query_row(
                        params![p.last.page + 1, p.last.offset, p.at.0, p.last.pages, p.finished, p.last.chapter.0],
                        |r| r.get(0).map(MangaId),
                    )
                    .optional()?;
                // The chapter may have been removed while it was open.
                if let Some(manga) = manga {
                    touched.push((manga, p.last.chapter));
                }
            }
            touched.sort_unstable();
            touched.dedup();
            if policy.auto_state {
                for same in touched.chunk_by(|a, b| a.0 == b.0) {
                    chapters::auto_state(tx, same[0].0, true)?;
                }
            }
            Ok(())
        });
        if let Err(e) = written {
            // A newer position wins, but reaching the end is sticky even across
            // a failed write and a turn back to an earlier page.
            let mut pending = lock(&self.0.pending);
            for (key, p) in batch {
                pending
                    .entry(key)
                    .and_modify(|newer| newer.finished |= p.finished)
                    .or_insert(p);
            }
            drop(pending);
            if !self.0.exec.stopping().is_cancelled() {
                self.schedule_progress(crate::RETRY);
            }
            return Err(e);
        }
        for same in touched.chunk_by(|a, b| a.0 == b.0) {
            self.emit(Event::Chapters(
                same[0].0,
                same.iter().map(|t| t.1).collect(),
            ));
        }
        touched.dedup_by_key(|t| t.0);
        self.changed(touched.into_iter().map(|t| t.0).collect());
        Ok(())
    }

    /// Titles whose chapters are in the queue of the positions to write.
    #[cfg(test)]
    pub(crate) fn unsaved(&self) -> usize {
        lock(&self.0.pending).len()
    }
}

/// Recount a title whose chapters were moved from or to another one.
pub(crate) fn recount(db: &sumiya_database::Connection, id: MangaId) -> Result<()> {
    row::execute(
        db,
        "INSERT OR REPLACE INTO manga_stat(manga,total,unread,saved,bookmarks,visited,latest)
         SELECT ?1,coalesce(sum(NOT hidden),0),coalesce(sum(NOT finished AND NOT hidden),0),
           coalesce(sum(offline!=0),0),coalesce(sum(bookmark!=0),0),
           max(visited),max(coalesce(fetched,uploaded)) FROM chapter WHERE manga=?1",
        &[&id.0],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    fn turn(t: &Fixture, chapter: ChapterId, page: u32) {
        t.lib.progress(Progress {
            chapter,
            page,
            offset: 0.25,
            pages: 20,
        });
    }

    #[test]
    fn many_turns_become_one_write() {
        let t = Fixture::new();
        let id = t.title(&["2", "1"]);
        let c = t.lib.chapters(id).unwrap();
        t.events();
        for page in 0..15 {
            turn(&t, c[1].id, page);
        }
        assert_eq!(t.lib.unsaved(), 1);
        assert!(t.events().is_empty());
        t.wait(|| t.lib.unsaved() == 0);
        // Looking at a chapter always sees the last turn.
        turn(&t, c[1].id, 16);
        let now = t.lib.chapter(c[1].id).unwrap();
        assert_eq!(
            (now.progress, now.offset, now.pages, now.finished),
            (17, 0.25, Some(20), false)
        );
        turn(&t, c[1].id, 19);
        turn(&t, c[1].id, 3);
        let now = t.lib.chapter(c[1].id).unwrap();
        assert_eq!((now.progress, now.finished), (4, true));
        assert_eq!(t.lib.summary(id).unwrap().unwrap().counts.unread, 1);
    }

    #[test]
    fn a_failed_write_is_retried_without_another_turn() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        let chapter = t.lib.chapters(id).unwrap()[0].id;
        t.fail_once("UPDATE OF progress ON chapter");
        turn(&t, chapter, 7);
        // Asking the library for the chapter would itself write the position.
        t.wait(|| {
            t.lib
                .read(|db| {
                    row::count(
                        db,
                        "SELECT count(*) FROM chapter WHERE id=? AND progress=8",
                        [chapter.0],
                    )
                })
                .unwrap()
                == 1
        });
    }

    #[test]
    fn closing_waits_for_the_last_turn() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        let c = t.lib.chapters(id).unwrap()[0].id;
        turn(&t, c, 7);
        assert!(t.exec.shutdown(Duration::from_secs(10)));
        let saved: i64 = t
            .lib
            .database()
            .read(|db| {
                Ok(
                    db.query_row("SELECT progress FROM chapter WHERE id=?", [c.0], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(saved, 8);
    }

    #[test]
    fn private_turns_cannot_finish_an_earlier_public_position() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        let chapter = t.lib.chapters(id).unwrap()[0].id;
        let mut settings = sumiya_core::Settings::default();
        t.lib.apply_settings(&settings);
        turn(&t, chapter, 3);
        settings.privacy.incognito = true;
        t.lib.apply_settings(&settings);
        turn(&t, chapter, 19);
        settings.privacy.incognito = false;
        t.lib.apply_settings(&settings);
        let resume = t.lib.resume(id).unwrap().unwrap();
        assert_eq!(
            (resume.chapter, resume.page, resume.offset),
            (chapter, 3, 0.25)
        );
        assert_eq!(t.lib.get(id).unwrap().counts.unread, 1);
    }

    #[test]
    fn recount_after_a_move_still_excludes_hidden_releases() {
        let t = Fixture::new();
        let id = t.title(&["2", "1"]);
        let c = t.lib.chapters(id).unwrap();
        t.lib
            .database()
            .write(|tx| {
                tx.execute(
                    "UPDATE chapter SET scanlator='Other' WHERE id=?",
                    [c[0].id.0],
                )?;
                Ok(())
            })
            .unwrap();
        t.lib.hide_group(id, "Other", true).unwrap();
        t.lib.database().write(|tx| recount(tx, id)).unwrap();
        let counts = t.lib.summary(id).unwrap().unwrap().counts;
        assert_eq!((counts.total, counts.unread), (1, 1));
    }

    #[test]
    fn incognito_leaves_no_trace() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        let c = t.lib.chapters(id).unwrap()[0].id;
        t.settings(|s| s.privacy.incognito = true);
        turn(&t, c, 7);
        t.lib.flush_progress().unwrap();
        let now = t.lib.chapter(c).unwrap();
        assert_eq!((now.progress, now.visited), (0, None));
        turn(&t, c, 7);
        assert_eq!(t.lib.unsaved(), 0);
        t.settings(|s| s.privacy.incognito = false);
        turn(&t, c, 7);
        assert_eq!(t.lib.chapter(c).unwrap().progress, 8);
    }
}
