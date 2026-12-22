//! Work that comes back by itself. Each job remembers when it last ran, across starts, and
//! waits for the conditions it needs instead of failing without them.
use crate::App;
use std::{future::Future, pin::Pin, time::Duration};
use sumiya_core::{Ctl, Event, Notice, NoticeLevel, Priority, Result, Settings, Timestamp};
use sumiya_library::UpdateScope;

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(86_400);
/// The first screen comes first.
const SETTLE: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Default)]
struct Needs {
    network: bool,
    /// Not while saving energy.
    energy: bool,
    /// Nobody at the keyboard.
    quiet: bool,
}
type Work = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
struct Job {
    name: &'static str,
    /// `None` when the reader does not want it.
    every: fn(&Settings) -> Option<Duration>,
    needs: Needs,
    run: fn(App, Ctl) -> Work,
}

const NOTHING: Needs = Needs {
    network: false,
    energy: false,
    quiet: false,
};
const JOBS: &[Job] = &[
    Job {
        name: "updates",
        // Which titles are due is decided one by one: this is only how often to look.
        every: |s| (s.updates.library_hours > 0).then_some(HOUR),
        needs: Needs {
            network: true,
            ..NOTHING
        },
        run: |app, ctl| {
            Box::pin(async move { app.update_library(UpdateScope::Due, &ctl).await.map(drop) })
        },
    },
    Job {
        name: "caches",
        every: |_| Some(Duration::from_secs(20 * 60)),
        needs: NOTHING,
        run: |app, ctl| Box::pin(async move { app.trim_caches(&ctl).await }),
    },
    Job {
        name: "newer",
        every: |s| s.updates.application.then_some(DAY),
        needs: Needs {
            network: true,
            ..NOTHING
        },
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
        needs: NOTHING,
        run: |app, ctl| {
            Box::pin(async move {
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
        every: |_| Some(Duration::from_secs(7 * 86_400)),
        needs: Needs {
            energy: true,
            quiet: true,
            ..NOTHING
        },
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
        Ok(())
    }

    pub(crate) fn start_upkeep(&self) {
        for job in JOBS {
            let app = self.clone();
            self.exec().service(job.name, move |stop| async move {
                let ctl = Ctl::new(Priority::Background).cancel_with(stop.clone());
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = tokio::time::sleep(SETTLE) => {}
                }
                let mark = format!("job:{}", job.name);
                loop {
                    // Asked for before looking, so a change in between is not missed.
                    let changed = app.0.changed.notified();
                    let wait = match (job.every)(&app.settings()) {
                        None => Duration::MAX,
                        Some(every) => {
                            let last = app.last_run(&mark).await;
                            let ago =
                                Duration::from_secs(Timestamp::now().since(last).max(0) as u64);
                            every.saturating_sub(ago)
                        }
                    };
                    if wait.is_zero() && app.allows(job.needs) {
                        let result = (job.run)(app.clone(), ctl.clone()).await;
                        match result {
                            Ok(()) => tracing::debug!(job = job.name, "done"),
                            Err(e) if e.is_cancelled() => return,
                            Err(e) => tracing::warn!(job = job.name, "{e:#}"),
                        }
                        // A failure too: trying again at once would fail again.
                        let (db, mark) = (app.database().clone(), mark.clone());
                        let _ = app
                            .exec()
                            .disk(&Ctl::new(Priority::Background), move || {
                                db.set(&mark, &Timestamp::now().0)
                            })
                            .await;
                        continue;
                    }
                    // Clocks change and computers sleep: never wait for long in one piece.
                    let wait = if wait.is_zero() {
                        MINUTE * 2
                    } else {
                        wait.min(HOUR)
                    };
                    tokio::select! {
                        () = stop.cancelled() => return,
                        () = changed => {}
                        () = tokio::time::sleep(wait) => {}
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
    fn allows(&self, needs: Needs) -> bool {
        !(needs.network && self.is_offline()
            || needs.energy && self.is_saving()
            || needs.quiet && !self.is_idle(MINUTE * 5))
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
                for manga in titles {
                    if let Err(e) = app.downloads().after_finish(manga).await {
                        tracing::warn!("keeping chapters ahead: {e:#}");
                    }
                }
            }
        });
    }
}
