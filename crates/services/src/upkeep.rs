//! Work that comes back by itself. Each job remembers when it last ran, across starts, and
//! waits for the conditions it needs instead of failing without them.
use crate::App;
use std::{future::Future, pin::Pin, time::Duration};
use sumiya_core::{Ctl, Event, Notice, NoticeLevel, Priority, Result, Timestamp};
use sumiya_library::UpdateScope;

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(86_400);
/// The first screen comes first.
const SETTLE: Duration = Duration::from_secs(20);

type Work = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
struct Job {
    name: &'static str,
    /// `None` until a change of settings, network or power permits the job.
    every: fn(&App) -> Option<Duration>,
    /// Nobody at the keyboard. Unlike the conditions above, this has no notification.
    quiet: bool,
    run: fn(App, Ctl) -> Work,
}
const JOBS: &[Job] = &[
    Job {
        name: "updates",
        // Which titles are due is decided one by one: this is only how often to look.
        every: |app| app.automatic_updates_allowed().then_some(HOUR),
        quiet: false,
        run: |app, ctl| {
            Box::pin(async move {
                let update = app.update_library(UpdateScope::Due, &ctl);
                tokio::pin!(update);
                loop {
                    let changed = app.0.changed.notified();
                    if !app.automatic_updates_allowed() {
                        // A long check can span a change to a metered network. Keep
                        // what was found, but leave the remaining titles due.
                        ctl.cancel.cancel();
                        return update.await.map(drop);
                    }
                    tokio::select! {
                        biased;
                        () = changed => {}
                        result = &mut update => return result.map(drop),
                    }
                }
            })
        },
    },
    Job {
        name: "caches",
        every: |_| Some(Duration::from_secs(20 * 60)),
        quiet: false,
        run: |app, ctl| Box::pin(async move { app.trim_caches(&ctl).await }),
    },
    Job {
        name: "newer",
        every: |app| {
            (app.settings().updates.application && app.background_network()).then_some(DAY)
        },
        quiet: false,
        run: |app, _| {
            Box::pin(async move {
                if !app.can_update() {
                    return Ok(());
                }
                app.check_update().await?;
                if let crate::Update::Available(found) = app.update() {
                    let notice = Notice::new(NoticeLevel::Info, "app-update-available");
                    let notice = notice.arg("version", &found.manifest.version);
                    app.exec().emit(Event::Notice(notice));
                }
                Ok(())
            })
        },
    },
    Job {
        name: "history",
        every: |_| Some(DAY),
        quiet: false,
        run: |app, ctl| {
            Box::pin(async move {
                if app
                    .settings()
                    .backup
                    .sync_target
                    .as_deref()
                    .is_some_and(|target| !target.trim().is_empty())
                {
                    app.sync().note_changes(&ctl).await?;
                }
                app.query_with(&ctl, |library| {
                    library.prune_history()?;
                    library.prune_releases(180)?;
                    Ok(())
                })
                .await
            })
        },
    },
    Job {
        name: "database",
        every: |app| (!app.is_saving()).then_some(DAY * 7),
        quiet: true,
        run: |app, ctl| {
            Box::pin(async move {
                let db = app.database().clone();
                app.exec()
                    .disk(&ctl, move || {
                        db.tidy()?;
                        let health = db.check()?;
                        if !health.problems.is_empty() {
                            tracing::error!(problems = ?health.problems, "the database is damaged");
                        }
                        Ok(())
                    })
                    .await
            })
        },
    },
];

impl App {
    /// Give back the room taken by files that can be made again.
    pub async fn trim_caches(&self, ctl: &Ctl) -> Result<()> {
        let budgets = self.budgets();
        self.0.covers.set_limit(budgets.covers);
        self.0.results.set_limit(budgets.results);
        let app = self.clone();
        self.exec()
            .disk(ctl, move || {
                app.0.covers.trim()?;
                app.0.results.trim()?;
                app.0.pages.shelf.prune(sumiya_reader::KEEP_INDEXES)?;
                Ok(())
            })
            .await?;
        self.downloads().trim_online(budgets.online).await?;
        self.text().ai().trim(ctl).await?;
        Ok(())
    }

    pub(crate) fn start_upkeep(&self) {
        for job in JOBS {
            let app = self.clone();
            self.exec().service(job.name, move |stop| async move {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = tokio::time::sleep(SETTLE) => {}
                }
                let mark = format!("job:{}", job.name);
                let mut last = None;
                while !stop.is_cancelled() {
                    // Asked for before looking, so a change in between is not missed.
                    let changed = app.0.changed.notified();
                    let Some(every) = (job.every)(&app) else {
                        tokio::select! {
                            () = stop.cancelled() => return,
                            () = changed => continue,
                        }
                    };
                    let Some(when) = last else {
                        last = Some(app.last_run(&mark).await);
                        continue;
                    };
                    let elapsed = Duration::from_secs(Timestamp::now().since(when) as u64);
                    let mut wait = every.saturating_sub(elapsed);
                    if wait.is_zero() && job.quiet {
                        let idle = app
                            .exec()
                            .disk(&Ctl::new(Priority::Background), || {
                                Ok(sumiya_platform::idle_time().is_some_and(|t| t >= MINUTE * 5))
                            })
                            .await;
                        if !matches!(idle, Ok(true)) {
                            wait = MINUTE * 2;
                        } else if (job.every)(&app).is_none() {
                            continue;
                        }
                    }
                    if !wait.is_zero() {
                        // Clocks change and computers sleep: never wait for long in one piece.
                        tokio::select! {
                            () = stop.cancelled() => return,
                            () = changed => {}
                            () = tokio::time::sleep(wait.min(HOUR)) => {}
                        }
                        continue;
                    }
                    let ctl = Ctl::new(Priority::Background).cancel_with(stop.child_token());
                    let result = (job.run)(app.clone(), ctl.clone()).await;
                    if ctl.cancel.is_cancelled() {
                        continue;
                    }
                    match result {
                        Ok(()) => tracing::debug!(job = job.name, "done"),
                        Err(e) => tracing::warn!(job = job.name, "{e:#}"),
                    }
                    // Remember a failure too, even if the disk itself is full.
                    // Otherwise the same job starts again in a tight loop.
                    let now = Timestamp::now();
                    last = Some(now);
                    let (db, mark) = (app.database().clone(), mark.clone());
                    if let Err(e) = app.exec().disk(&ctl, move || db.set(&mark, &now.0)).await {
                        tracing::warn!(job = job.name, "saving last run: {e:#}");
                    }
                }
            });
        }
    }
    async fn last_run(&self, mark: &str) -> Timestamp {
        let (db, mark) = (self.database().clone(), mark.to_owned());
        self.exec()
            .disk(&Ctl::new(Priority::Background), move || {
                db.get::<i64>(&mark)
            })
            .await
            .ok()
            .flatten()
            .map_or(Timestamp(0), Timestamp)
    }

    /// Chapters that come to their end bring others along.
    pub(crate) fn follow_reading(&self) {
        let app = self.clone();
        self.exec().service("ahead", move |stop| async move {
            let bell = std::sync::Arc::new(tokio::sync::Notify::new());
            let ring = bell.clone();
            let events = app
                .exec()
                .bus()
                .subscribe(Some(std::sync::Arc::new(move || ring.notify_one())));
            loop {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = bell.notified() => {}
                }
                let settings = app.settings();
                if settings.downloads.keep_ahead == 0
                    && settings.downloads.remove_read_days.is_none()
                {
                    events.drain();
                    continue;
                }
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
                let mut titles: Vec<_> = events
                    .drain()
                    .into_iter()
                    .filter_map(|e| match e {
                        Event::Chapters(manga, _) => Some(manga),
                        _ => None,
                    })
                    .collect();
                titles.sort_unstable();
                titles.dedup();
                if let Err(e) = app.downloads().after_finish(&titles).await {
                    tracing::warn!("keeping chapters ahead: {e:#}");
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn upkeep_makes_room_for_recent_text_by_removing_old_results() {
        let b = Bench::new(0);
        let folder = b.app.paths().cache().join("text");
        std::fs::create_dir_all(&folder).unwrap();
        let old = folder.join("old.json");
        std::fs::write(&old, b"{}").unwrap();
        b.app
            .database()
            .write(|tx| {
                tx.execute(
                    "INSERT INTO cache_entry(kind,key,bytes,used)
                     VALUES('text','old',2,1),('text','recent',256<<20,unixepoch())",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        b.run(b.app.trim_caches(&Ctl::new(Priority::Background)))
            .unwrap();
        assert!(!old.exists());
        b.app.shutdown();
    }
}
