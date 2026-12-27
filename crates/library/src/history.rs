//! What was read, and when.
use crate::{Library, Zone, row};
use sumiya_core::{ChapterId, Day, Event, HistoryEntry, MangaId, Result, Timestamp};
use sumiya_database::{Transaction, params, rusqlite::ToSql};

// CROSS JOIN keeps the order written here: from the newest visit on, not title by title.
pub(crate) const PAGE: &str =
    "SELECT c.manga,c.id,m.title,c.title,c.progress,c.pages,c.finished,c.offline,c.visited,m.cover_revision,
     iif(m.source=0,m.url,NULL)
     FROM chapter c CROSS JOIN manga m ON m.id=c.manga
     WHERE c.visited<=?1 AND (c.visited<?1 OR c.id>?2) ORDER BY c.visited DESC,c.id LIMIT ?3";

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryDay {
    pub day: Day,
    /// Latest first.
    pub entries: Vec<HistoryEntry>,
}

impl Library {
    /// One page of history, latest first. The next page continues after the last entry
    /// of this one.
    pub fn history(
        &self,
        after: Option<(Timestamp, ChapterId)>,
        limit: u32,
        zone: &Zone,
    ) -> Result<Vec<HistoryDay>> {
        let (at, id) = after.map_or((i64::MAX, 0), |(t, c)| (t.0, c.0));
        let entries = self.fresh(|db| {
            row::collect(db, PAGE, params![at, id, limit], |r| {
                Ok(HistoryEntry {
                    manga: MangaId(r.get(0)?),
                    chapter: ChapterId(r.get(1)?),
                    title: r.get(2)?,
                    chapter_title: r.get(3)?,
                    progress: r.get(4)?,
                    pages: r.get(5)?,
                    finished: r.get(6)?,
                    offline: r.get(7)?,
                    visited: Timestamp(r.get(8)?),
                    cover_revision: r.get(9)?,
                    path: r.get::<_, Option<String>>(10)?.map(Into::into),
                })
            })
        })?;
        let mut days: Vec<HistoryDay> = Vec::new();
        for entry in entries {
            let day = zone.day(entry.visited);
            match days.last_mut().filter(|d| d.day == day) {
                Some(d) => d.entries.push(entry),
                None => days.push(HistoryDay {
                    day,
                    entries: vec![entry],
                }),
            }
        }
        Ok(days)
    }

    /// Forget that these chapters were open. What was read stays read.
    pub fn forget_visits(&self, chapters: &[ChapterId]) -> Result<()> {
        self.clear(
            "id IN (SELECT value FROM json_each(?))",
            &row::chapter_ids(chapters),
        )
        .map(drop)
    }
    pub fn forget_title_visits(&self, titles: &[MangaId]) -> Result<()> {
        self.clear(
            "manga IN (SELECT value FROM json_each(?))",
            &row::manga_ids(titles),
        )
        .map(drop)
    }
    /// Forget the visits from this moment on, or all of them.
    pub fn clear_history(&self, since: Option<Timestamp>) -> Result<usize> {
        self.clear("visited>=?", &since.map_or(i64::MIN, |t| t.0))
    }
    /// Forget visits older than the reader wants to keep. Meant for regular upkeep.
    pub fn prune_history(&self) -> Result<usize> {
        let Some(days) = self.0.db.settings()?.privacy.history_days else {
            return Ok(0);
        };
        self.keep_history_days(days)
    }
    /// Apply a live setting before the settings write reaches disk.
    pub fn keep_history_days(&self, days: u16) -> Result<usize> {
        let through = Timestamp::now().0 - i64::from(days) * 86_400 - 1;
        self.edit_history(|tx| {
            tx.execute(
                "INSERT INTO setting(key,value) VALUES('history:expired',?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE CAST(setting.value AS INTEGER)<?1",
                [through],
            )?;
            // RETURNING sees the movement time before the trigger dates the change.
            let mut prune = tx.prepare_cached(
                "UPDATE chapter SET visited=NULL WHERE visited<=? RETURNING id,modified",
            )?;
            let mut keep = tx.prepare_cached("UPDATE chapter SET modified=?2 WHERE id=?1")?;
            let mut rows = prune.query([through])?;
            let mut count = 0;
            while let Some(row) = rows.next()? {
                keep.execute([row.get::<_, i64>(0)?, row.get::<_, i64>(1)?])?;
                count += 1;
            }
            Ok(count)
        })
    }
    fn clear(&self, filter: &str, value: &dyn ToSql) -> Result<usize> {
        self.edit_history(|tx| {
            row::execute(
                tx,
                &format!("UPDATE chapter SET visited=NULL WHERE visited IS NOT NULL AND {filter}"),
                &[value],
            )
        })
    }
    fn edit_history(&self, edit: impl FnOnce(&Transaction<'_>) -> Result<usize>) -> Result<usize> {
        let settled = self.settle_progress()?;
        let count = self.write(edit)?;
        drop(settled);
        if count > 0 {
            self.emit(Event::Library);
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    #[test]
    fn clear_includes_pending_turns_and_imported_visits_before_the_epoch() {
        let t = Fixture::new();
        let id = t.title(&["2", "1"]);
        let chapters = t.lib.chapters(id).unwrap();
        t.lib
            .database()
            .write(|tx| {
                tx.execute(
                    "UPDATE chapter SET visited=-1 WHERE id=?",
                    [chapters[0].id.0],
                )?;
                Ok(())
            })
            .unwrap();
        t.lib.progress(crate::Progress {
            chapter: chapters[1].id,
            page: 4,
            offset: 0.5,
            pages: 5,
        });
        assert_eq!(t.lib.clear_history(None).unwrap(), 2);
        assert!(t.lib.history(None, 10, &Zone::fixed(0)).unwrap().is_empty());
        let saved = t.lib.chapter(chapters[1].id).unwrap();
        assert_eq!(
            (saved.progress, saved.finished, saved.visited),
            (5, true, None)
        );
    }

    #[test]
    fn expiry_keeps_the_movement_time_and_never_moves_backwards() {
        let t = Fixture::new();
        let manga = t.title(&["1"]);
        let id = t.lib.chapters(manga).unwrap()[0].id;
        let db = t.lib.database();
        db.write(|tx| {
            tx.execute(
                "UPDATE chapter SET visited=10,progress=4,modified=100 WHERE id=?",
                [id.0],
            )?;
            Ok(())
        })
        .unwrap();
        t.settings(|s| s.privacy.history_days = Some(1));
        let before = Timestamp::now().0 - 86_401;
        assert_eq!(t.lib.prune_history().unwrap(), 1);
        let expired = db.get::<i64>("history:expired").unwrap().unwrap();
        assert!((before..=Timestamp::now().0 - 86_401).contains(&expired));
        let modified: i64 = db
            .read(|c| {
                Ok(
                    c.query_row("SELECT modified FROM chapter WHERE id=?", [id.0], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(modified, 100);
        t.settings(|s| s.privacy.history_days = Some(30));
        assert_eq!(t.lib.prune_history().unwrap(), 0);
        assert_eq!(db.get("history:expired").unwrap(), Some(expired));
    }

    #[test]
    fn days_pages_and_forgetting() {
        let t = Fixture::new();
        let id = t.title(&["6", "5", "4", "3", "2", "1"]);
        let c = t.lib.chapters(id).unwrap();
        let day = Day::from_civil(2026, 5, 10);
        let visit = |i: usize, at: i64| {
            t.lib
                .database()
                .write(|tx| {
                    row::execute(
                        tx,
                        "UPDATE chapter SET visited=?,progress=3,finished=1 WHERE id=?",
                        &[&at, &c[i].id.0],
                    )
                })
                .unwrap();
        };
        let start = day.start(3600).0;
        for (i, at) in [
            (0, start - 60),
            (1, start + 60),
            (2, start + 600),
            (3, start + 86_400),
        ] {
            visit(i, at);
        }
        let zone = Zone::fixed(3600);
        let days = t.lib.history(None, 10, &zone).unwrap();
        assert_eq!(
            days.iter()
                .map(|d| (d.day.0 - day.0, d.entries.len()))
                .collect::<Vec<_>>(),
            [(1, 1), (0, 2), (-1, 1)]
        );
        let page = t.lib.history(None, 2, &zone).unwrap();
        let last = page.last().unwrap().entries.last().unwrap();
        let rest = t
            .lib
            .history(Some((last.visited, last.chapter)), 10, &zone)
            .unwrap();
        assert_eq!(rest.iter().map(|d| d.entries.len()).sum::<usize>(), 2);
        assert_eq!(
            t.lib
                .clear_history(Some(Timestamp(start + 86_400)))
                .unwrap(),
            1
        );
        t.lib.forget_visits(&[c[2].id]).unwrap();
        assert_eq!(
            t.lib.summary(id).unwrap().unwrap().counts.visited,
            Some(Timestamp(start + 60))
        );
        assert_eq!(t.lib.summary(id).unwrap().unwrap().counts.unread, 2);
        visit(5, Timestamp::now().0);
        t.settings(|s| s.privacy.history_days = Some(1));
        assert_eq!(t.lib.prune_history().unwrap(), 2);
        assert_eq!(t.lib.history(None, 10, &zone).unwrap().len(), 1);
        t.lib.forget_title_visits(&[id]).unwrap();
        assert!(t.lib.history(None, 10, &zone).unwrap().is_empty());
        assert_eq!(t.lib.summary(id).unwrap().unwrap().counts.visited, None);
    }
}
