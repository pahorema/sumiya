//! The few numbers the frame of the window always shows.
use crate::App;
use std::{sync::PoisonError, time::Duration};
use sumiya_core::{Event, Result};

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
    async fn count(&self) -> Result<Status> {
        let updates = self.extension_updates().await?;
        self.query(move |library| {
            let queued = library.database().read(|db| {
                Ok(db
                    .prepare_cached(
                        "SELECT count(*) FROM download WHERE state IN ('queued','active')",
                    )?
                    .query_row([], |r| r.get::<_, i64>(0))?)
            })?;
            Ok(Status {
                new_releases: library.unseen_releases()?,
                extension_updates: updates,
                queued_downloads: queued as u32,
            })
        })
        .await
    }
    pub(crate) fn watch_status(&self) {
        let app = self.clone();
        self.exec().service("status", move |stop| async move {
            let bell = std::sync::Arc::new(tokio::sync::Notify::new());
            let ring = bell.clone();
            let events = app
                .exec()
                .bus()
                .subscribe(Some(std::sync::Arc::new(move || ring.notify_one())));
            let mut due = true;
            loop {
                if due {
                    match app.count().await {
                        Ok(next) => {
                            let mut now =
                                app.0.status.lock().unwrap_or_else(PoisonError::into_inner);
                            let changed = *now != next;
                            *now = next;
                            drop(now);
                            if changed {
                                app.exec().emit(Event::Status);
                            }
                        }
                        Err(e) => tracing::warn!("counting: {e:#}"),
                    }
                }
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = bell.notified() => {}
                }
                // A burst of events is counted once.
                tokio::time::sleep(Duration::from_millis(150)).await;
                due = events.drain().iter().any(|e| {
                    matches!(
                        e,
                        Event::Library
                            | Event::Queue
                            | Event::Extensions
                            | Event::Chapters(..)
                            | Event::LibraryUpdate { .. }
                    )
                });
            }
        });
    }
}
