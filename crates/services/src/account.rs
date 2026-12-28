//! Reading trackers, what Discord shows, and what the reader says about chapters.
use crate::App;
use std::{
    sync::{Arc, PoisonError},
    time::Duration,
};
use sumiya_core::{ChapterId, Ctl, Event, MangaId, Priority, Result, Timestamp};
use sumiya_i18n::t;
use sumiya_library::Mark;
use sumiya_tracking::{Account, Activity, DiscordLink, PageTexts, Service, Tracking};

/// Shows an address in the browser.
pub type ShowPage = Arc<dyn Fn(&str) -> Result<()> + Send + Sync>;

/// Open readers, with the most recent one last.
#[derive(Default)]
pub(crate) struct Readers(Vec<(u64, Activity)>);

impl Readers {
    fn set(&mut self, reader: u64, activity: Option<Activity>) -> Option<&Activity> {
        self.0.retain(|(id, _)| *id != reader);
        if let Some(activity) = activity {
            self.0.push((reader, activity));
        }
        self.0.last().map(|(_, activity)| activity)
    }
}

impl App {
    pub fn tracking(&self) -> &Tracking {
        &self.0.tracking
    }
    /// Sign in to a tracker through the browser. `open` shows it an address.
    pub async fn sign_in(&self, service: Service, open: ShowPage, ctl: &Ctl) -> Result<Account> {
        let texts = PageTexts {
            title: t("sign-in-page-title").into_owned(),
            done: t("sign-in-page-done").into_owned(),
            failed: t("sign-in-page-failed").into_owned(),
        };
        self.tracking().sign_in(service, &*open, &texts, ctl).await
    }

    /// How things stand with Discord.
    pub fn discord(&self) -> DiscordLink {
        self.0.presence.link()
    }
    /// Discord follows the last reader still open, never in incognito.
    pub fn reading_now(&self, reader: u64, what: Option<(String, String)>) {
        let activity = what.map(|(title, chapter)| Activity {
            generic: t("presence-reading").into_owned(),
            title,
            chapter,
            since: Some(Timestamp::now()),
        });
        let mut readers = self
            .0
            .readers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.0.presence.show(readers.set(reader, activity).cloned());
    }

    pub async fn mark_read(&self, chapters: Vec<ChapterId>, read: bool) -> Result<()> {
        let mark = if read { Mark::Read } else { Mark::Unread };
        self.query(move |library| library.mark(&chapters, mark))
            .await?;
        Ok(())
    }
    /// The chapter to go on with: the last one left half way, or the next of that title.
    pub async fn resume_last(&self) -> Result<Option<ChapterId>> {
        self.query(|library| {
            let recent = library.continue_reading(1)?;
            Ok(recent.first().map(|(_, resume)| resume.chapter))
        })
        .await
    }

    /// Trackers hear about what changed here once things settle.
    pub(crate) fn follow_changes(&self) {
        let bell = Arc::new(tokio::sync::Notify::new());
        let ring = bell.clone();
        self.0.tracker_events.get_or_init(|| {
            self.exec()
                .bus()
                .subscribe_to(Some(Arc::new(move || ring.notify_one())), |event| {
                    matches!(
                        event,
                        Event::Manga(_) | Event::Chapters(..) | Event::Settings
                    )
                })
        });
        let app = self.clone();
        self.exec().service("trackers", move |stop| async move {
            loop {
                tokio::select! {
                    () = stop.cancelled() => break,
                    () = bell.notified() => {}
                }
                tokio::select! {
                    () = stop.cancelled() => break,
                    () = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
                app.note_tracker_changes().await;
            }
            app.note_tracker_changes().await;
        });
    }

    /// Keep the queue on disk up to date even if the debounce was interrupted.
    pub(crate) async fn note_tracker_changes(&self) {
        let Some(events) = self.0.tracker_events.get() else {
            return;
        };
        let mut titles: Vec<MangaId> = Vec::new();
        for event in events.drain() {
            match event {
                Event::Manga(ids) => titles.extend(ids),
                Event::Chapters(id, _) => titles.push(id),
                Event::Settings => self.0.presence.refresh(),
                _ => {}
            }
        }
        titles.sort_unstable();
        titles.dedup();
        for id in titles {
            if let Err(e) = self.tracking().changed(id).await {
                tracing::warn!("noting a change for the trackers: {e:#}");
            }
        }
    }
    /// Wait, unless the application is closing.
    pub async fn pause_for(&self, time: Duration) {
        tokio::select! {
            () = self.exec().stopping().cancelled() => {}
            () = tokio::time::sleep(time) => {}
        }
    }
    /// Add the file to the system's recent documents.
    pub(crate) fn remember_file(&self, path: std::path::PathBuf) {
        if self.settings().privacy.incognito || !self.settings().windows.jump_list {
            return;
        }
        let exec = self.exec().clone();
        self.exec().spawn(async move {
            let _ = exec
                .disk(&Ctl::new(Priority::Background), move || {
                    sumiya_platform::remember_file(&path)
                })
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_immediately_after_reading_keeps_the_tracker_change() {
        let b = crate::testing::Bench::new(1);
        let id = b.titles[0];
        b.app.change_settings_here(|s| s.network.offline = true);
        b.app
            .database()
            .write(|tx| {
                tx.execute(
                    "INSERT INTO track_account(service,user,name) VALUES('anilist','1','Reader')",
                    [],
                )?;
                tx.execute(
                    "INSERT INTO tracking(manga,service,remote) VALUES(?,'anilist','2')",
                    [id.0],
                )?;
                Ok(())
            })
            .unwrap();
        let chapter = b.app.library().chapters(id).unwrap().last().unwrap().id;
        b.app.library().progress(sumiya_library::Progress {
            chapter,
            page: 4,
            offset: 0.,
            pages: 5,
        });
        assert!(b.app.shutdown());
        let queued: bool = b
            .app
            .database()
            .read(|db| {
                Ok(db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM track_queue WHERE manga=? AND service='anilist')",
                    [id.0],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert!(queued);
    }

    #[test]
    fn closing_either_reader_leaves_the_other_one_on_discord() {
        let mut readers = Readers::default();
        let activity = |title: &str| Activity {
            generic: String::new(),
            title: title.into(),
            chapter: String::new(),
            since: None,
        };
        readers.set(1, Some(activity("A")));
        readers.set(2, Some(activity("B")));
        assert_eq!(readers.set(1, None), Some(&activity("B")));
        readers.set(1, Some(activity("C")));
        assert_eq!(readers.set(1, None), Some(&activity("B")));
        assert_eq!(readers.set(2, None), None);
    }
}
