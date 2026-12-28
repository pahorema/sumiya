//! The few numbers the frame of the window always shows.
use crate::App;
use std::{sync::PoisonError, time::Duration};
use sumiya_core::{Ctl, Event, Priority, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub new_releases: u32,
    pub extension_updates: u32,
    /// Chapters waiting or arriving.
    pub queued_downloads: u32,
}

impl App {
    /// Cheap: called for every frame.
    pub fn status(&self) -> Status {
        *self.0.status.lock().unwrap_or_else(PoisonError::into_inner)
    }
    async fn count(&self, events: &[Event], retry: &mut bool) -> Result<Status> {
        let full = *retry || events.contains(&Event::Library);
        let extensions = full || events.contains(&Event::Extensions);
        let queue = full || events.contains(&Event::Queue);
        let releases = full || events.iter().any(|e| matches!(e, Event::Chapters(..)));
        let app = self.clone();
        let mut next = self.status();
        let result = self
            .exec()
            .disk(&Ctl::new(Priority::Background), move || {
                if extensions {
                    next.extension_updates = app.extensions().updates()?;
                }
                if queue {
                    next.queued_downloads = app.database().read(|db| {
                        let sql =
                            "SELECT count(*) FROM download WHERE state IN ('queued','active')";
                        Ok(db.prepare_cached(sql)?.query_row([], |r| r.get(0))?)
                    })?;
                }
                if releases {
                    next.new_releases = app.library().unseen_releases()?;
                }
                Ok(next)
            })
            .await;
        // A failed batch has already consumed every change it was counting.
        *retry = result.is_err();
        result
    }
    pub(crate) fn watch_status(&self) {
        let app = self.clone();
        self.exec().service("status", move |stop| async move {
            let bell = std::sync::Arc::new(tokio::sync::Notify::new());
            let ring = bell.clone();
            let events = app.exec().bus().subscribe_to(
                Some(std::sync::Arc::new(move || ring.notify_one())),
                |event| {
                    matches!(
                        event,
                        Event::Library | Event::Queue | Event::Extensions | Event::Chapters(..)
                    )
                },
            );
            let mut retry = true;
            let mut counted = app.count(&[], &mut retry).await;
            loop {
                match counted {
                    Ok(next) => {
                        let mut now = app.0.status.lock().unwrap_or_else(PoisonError::into_inner);
                        let changed = *now != next;
                        *now = next;
                        drop(now);
                        if changed {
                            app.exec().emit(Event::Status);
                        }
                    }
                    Err(e) => tracing::warn!("counting: {e:#}"),
                }
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = bell.notified() => {}
                }
                // A burst of events is counted once.
                tokio::time::sleep(Duration::from_millis(150)).await;
                counted = app.count(&events.drain(), &mut retry).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_queue_change_does_not_depend_on_rereading_the_news() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        app.database().write(|tx| {
            tx.execute_batch(
                "INSERT INTO manga(id,package,source,url,title,favorite) VALUES(1,'pkg',7,'a','A',1);
                 INSERT INTO chapter(id,manga,url,position) VALUES(1,1,'c',1);
                 INSERT INTO release(chapter,manga,detected) VALUES(1,1,1);",
            )?;
            Ok(())
        }).unwrap();
        let mut retry = false;
        let first = app
            .exec()
            .block_on(app.count(&[Event::Library], &mut retry))
            .unwrap();
        assert_eq!(first.new_releases, 1);
        *app.0.status.lock().unwrap() = first;

        // A damaged feed must not freeze an unrelated queue counter.
        app.database()
            .write(|tx| {
                tx.execute_batch(
                    "DROP TABLE release;
                 INSERT INTO download(chapter,state) VALUES(1,'queued');",
                )?;
                Ok(())
            })
            .unwrap();
        let next = app
            .exec()
            .block_on(app.count(&[Event::Queue], &mut retry))
            .unwrap();
        assert_eq!((next.new_releases, next.queued_downloads), (1, 1));
        let batch = [
            Event::Queue,
            Event::Chapters(sumiya_core::MangaId(1), Vec::new()),
        ];
        assert!(app.exec().block_on(app.count(&batch, &mut retry)).is_err());
        app.database()
            .write(|tx| {
                tx.execute_batch("CREATE TABLE release(chapter,manga,seen);")?;
                Ok(())
            })
            .unwrap();
        let recovered = app
            .exec()
            .block_on(app.count(&[Event::Extensions], &mut retry))
            .unwrap();
        assert_eq!((recovered.new_releases, recovered.queued_downloads), (0, 1));
        app.shutdown();
    }
}
