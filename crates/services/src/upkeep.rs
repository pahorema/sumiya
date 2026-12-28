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

type Work = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
struct Job {
    name: &'static str,
    /// `None` until a change of settings, network or power permits the job.
    every: fn(&App) -> Option<Duration>,
    /// Nobody at the keyboard. Unlike the conditions above, this has no notification.
    quiet: bool,
    run: fn(App, Ctl) -> Work,
}
const BACKUPS: Job = Job {
    name: "backups",
    every: |app| (!app.is_away() && app.settings().backup.every_hours > 0).then_some(MINUTE * 10),
    quiet: false,
    run: |app, ctl| {
        Box::pin(async move {
            // Finish a copy even if the window disappears during the write.
            app.backups()
                .run_if_due(&ctl)
                .await
                .inspect_err(|e| {
                    if !e.is_cancelled() {
                        app.exec().emit(Event::Notice(Notice::from_error(e)));
                    }
                })
                .map(drop)
        })
    },
};
const JOBS: &[Job] = &[
    BACKUPS,
    Job {
        name: "updates",
        // Which titles are due is decided one by one: this is only how often to look.
        every: |app| app.automatic_updates_allowed().then_some(HOUR),
        quiet: false,
        run: |app, ctl| {
            Box::pin(async move {
                app.while_allowed(
                    &ctl,
                    App::automatic_updates_allowed,
                    app.update_library(UpdateScope::Due, &ctl),
                )
                .await
            })
        },
    },
    Job {
        name: "extensions",
        every: |app| app.extension_updates_allowed().then_some(MINUTE * 30),
        quiet: false,
        run: |app, ctl| {
            Box::pin(async move {
                app.while_allowed(
                    &ctl,
                    App::extension_updates_allowed,
                    app.extensions().update_automatically(&ctl),
                )
                .await
            })
        },
    },
    Job {
        name: "caches",
        every: |app| (!app.is_away()).then_some(MINUTE * 20),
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
        every: |app| (!app.is_away()).then_some(DAY),
        quiet: false,
        run: |app, ctl| {
            Box::pin(async move {
                app.prune_visits(&ctl).await?;
                app.query_with(&ctl, |library| {
                    sumiya_platform::refresh_time_zone();
                    library.prune_releases(180)?;
                    library.sweep(30)?;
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

fn wait_until_due(now: Timestamp, last: Timestamp, every: Duration) -> Duration {
    if last > now {
        return Duration::ZERO;
    }
    every.saturating_sub(Duration::from_secs(now.since(last) as u64))
}

impl App {
    /// Recheck the computer's time zone when the window gets focus.
    pub fn refresh_time_zone(&self) {
        let _ = self.exec().disk_pool().post(
            &Ctl::new(Priority::Background),
            sumiya_platform::refresh_time_zone,
        );
    }

    async fn prune_visits(&self, ctl: &Ctl) -> Result<()> {
        if self
            .settings()
            .backup
            .sync_target
            .as_deref()
            .is_some_and(|target| !target.trim().is_empty())
        {
            self.sync().note_changes(ctl).await?;
        }
        let app = self.clone();
        self.query_with(ctl, move |library| {
            if let Some(days) = app.settings().privacy.history_days {
                library.keep_history_days(days)?;
            }
            Ok(())
        })
        .await
    }

    pub(crate) fn upkeep_follows(&self, before: &Settings, after: &Settings) {
        if before.privacy.history_days != after.privacy.history_days
            && after.privacy.history_days.is_some()
        {
            let app = self.clone();
            self.exec().vital(async move {
                if let Err(e) = app.prune_visits(&Ctl::new(Priority::Background)).await {
                    tracing::warn!("pruning history: {e:#}");
                }
            });
        }
        if after.downloads.keep_ahead > before.downloads.keep_ahead {
            let app = self.clone();
            self.exec().spawn(async move {
                let downloads = app.downloads();
                let titles = match downloads.reading_titles().await {
                    Ok(titles) => titles,
                    Err(e) => {
                        tracing::warn!("finding titles being read: {e:#}");
                        return;
                    }
                };
                for title in titles {
                    if app.exec().stopping().is_cancelled() {
                        break;
                    }
                    if let Err(e) = downloads.keep_ahead(title).await {
                        tracing::warn!("keeping chapters ahead: {e:#}");
                    }
                }
            });
        }
    }

    /// A long check may span a switch to mobile data. Keep what finished but leave
    /// the remaining titles or extensions due when conditions improve.
    async fn while_allowed<T>(
        &self,
        ctl: &Ctl,
        allowed: fn(&Self) -> bool,
        work: impl Future<Output = Result<T>>,
    ) -> Result<()> {
        tokio::pin!(work);
        loop {
            let changed = self.0.changed.notified();
            if !allowed(self) {
                ctl.cancel.cancel();
                return work.await.map(drop);
            }
            tokio::select! {
                biased;
                () = changed => {}
                result = &mut work => return result.map(drop),
            }
        }
    }

    fn extension_updates_allowed(&self) -> bool {
        self.background_network() && !self.is_saving()
    }

    /// Give back the room taken by files that can be made again.
    pub async fn trim_caches(&self, ctl: &Ctl) -> Result<()> {
        let budgets = self.budgets();
        self.0.covers.set_limit(budgets.covers);
        self.0.results.set_limit(budgets.results);
        let app = self.clone();
        self.exec()
            .disk(ctl, move || {
                for (kind, cache) in [("covers", &app.0.covers), ("results", &app.0.results)] {
                    if let Err(e) = cache.reconcile().and_then(|_| cache.trim()) {
                        tracing::warn!(kind, "trimming cache: {e:#}");
                    }
                }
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
                Self::maintain(&app, job, stop).await;
            });
        }
    }

    async fn maintain(app: &Self, job: &Job, stop: sumiya_core::CancellationToken) {
        let mark = format!("job:{}", job.name);
        let mut last = None;
        while !stop.is_cancelled() {
            // Asked for before looking, so a change in between is not missed.
            let changed = app.0.changed.notified();
            let Some(every) = (job.every)(app) else {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = changed => continue,
                }
            };
            let Some(when) = last else {
                last = Some(app.last_run(&mark).await);
                continue;
            };
            let mut wait = wait_until_due(Timestamp::now(), when, every);
            if wait.is_zero() && job.quiet {
                let idle = app
                    .exec()
                    .disk(&Ctl::new(Priority::Background), || {
                        Ok(sumiya_platform::idle_time().is_some_and(|t| t >= MINUTE * 5))
                    })
                    .await;
                if !matches!(idle, Ok(true)) {
                    wait = MINUTE * 2;
                } else if (job.every)(app).is_none() {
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
            let events = app.exec().bus().subscribe_to(
                Some(std::sync::Arc::new(move || ring.notify_one())),
                |event| matches!(event, Event::Chapters(..)),
            );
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
    fn switching_to_energy_saving_stops_a_check_in_progress() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        let ctl = Ctl::new(Priority::Background);
        app.exec().block_on(async {
            let work = async {
                ctl.check()?;
                app.change_settings(|settings| settings.power.always_save = true);
                ctl.cancel.cancelled().await;
                ctl.check()
            };
            let check = app.while_allowed(&ctl, |app| !app.is_saving(), work);
            assert!(
                tokio::time::timeout(Duration::from_secs(2), check)
                    .await
                    .unwrap()
                    .unwrap_err()
                    .is_cancelled()
            );
            assert!(app.is_saving());
        });
        app.shutdown();
    }

    #[test]
    fn putting_the_clock_back_does_not_suspend_upkeep() {
        assert_eq!(
            wait_until_due(Timestamp(10), Timestamp(100), DAY),
            Duration::ZERO
        );
        assert_eq!(wait_until_due(Timestamp(100), Timestamp(100), DAY), DAY);
    }

    #[test]
    fn automatic_backups_wait_for_the_window_and_keep_their_due_time() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        app.change_settings_here(|s| s.backup.every_hours = 0);
        assert!((BACKUPS.every)(&app).is_none());
        app.change_settings_here(|s| s.backup.every_hours = 24);
        app.set_away(true);
        assert!(JOBS.iter().all(|job| (job.every)(&app).is_none()));
        let stop = sumiya_core::CancellationToken::new();
        app.exec().block_on(async {
            let worker = App::maintain(&app, &BACKUPS, stop.clone());
            tokio::pin!(worker);
            // After settling, the only thing that can wake the suspended job is the return.
            let (wake, mut called) = tokio::sync::mpsc::unbounded_channel();
            struct Signal(tokio::sync::mpsc::UnboundedSender<()>);
            impl std::task::Wake for Signal {
                fn wake(self: std::sync::Arc<Self>) {
                    self.0.send(()).unwrap();
                }
            }
            let waker = std::task::Waker::from(std::sync::Arc::new(Signal(wake)));
            assert!(
                worker
                    .as_mut()
                    .poll(&mut std::task::Context::from_waker(&waker))
                    .is_pending()
            );
            assert!(
                app.backups()
                    .automatic_state()
                    .await
                    .unwrap()
                    .path
                    .is_none()
            );
            app.set_away(false);
            called.try_recv().expect("the waiting job was not woken");
            tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(&mut worker, async {
                    loop {
                        if let Some(path) = app.backups().automatic_state().await.unwrap().path {
                            assert!(path.is_file());
                            stop.cancel();
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                });
            })
            .await
            .unwrap();
        });
        app.shutdown();
    }

    #[test]
    fn a_failed_automatic_backup_warns_once_and_retries_after_an_hour() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, []).unwrap();
        app.change_settings_here(|s| {
            s.backup.folder = Some(blocked.clone());
            s.backup.every_hours = 24;
        });
        let notices = app.exec().bus().subscribe(None);
        let run = || {
            app.exec()
                .block_on((BACKUPS.run)(app.clone(), Ctl::new(Priority::Background)))
        };
        assert!(run().is_err());
        assert!(matches!(notices.drain().as_slice(), [Event::Notice(_)]));
        std::fs::remove_file(blocked).unwrap();
        let mut state = app
            .exec()
            .block_on(app.backups().automatic_state())
            .unwrap();
        let first = state.last.unwrap().0;
        for minutes in [10, 30, 50] {
            state.last = Some(Timestamp(first - minutes * 60));
            app.database().set("backup/auto", &state).unwrap();
            run().unwrap();
            assert_eq!(
                app.exec()
                    .block_on(app.backups().automatic_state())
                    .unwrap(),
                state
            );
            assert!(notices.drain().is_empty());
        }
        state.last = Some(Timestamp(first - 3600));
        app.database().set("backup/auto", &state).unwrap();
        run().unwrap();
        let next = app
            .exec()
            .block_on(app.backups().automatic_state())
            .unwrap();
        assert!(next.path.unwrap().is_file() && next.error.is_none());
        app.shutdown();
    }

    #[test]
    fn reducing_history_applies_without_waiting_for_the_daily_job() {
        let b = Bench::new(1);
        b.app
            .database()
            .write(|tx| {
                tx.execute("UPDATE chapter SET visited=1", [])?;
                Ok(())
            })
            .unwrap();
        b.app.change_settings(|s| s.privacy.history_days = Some(7));
        assert!(b.app.shutdown());
        assert!(
            b.app
                .library()
                .history(None, 1, &sumiya_library::Zone::fixed(0))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn increasing_the_reserve_queues_chapters_without_another_page_turn() {
        // No chapter event: only the setting can start the downloads.
        let b = Bench::new(0);
        b.app
            .database()
            .write(|tx| {
                tx.execute(
                    "INSERT INTO manga(id,package,source,url,title,state) VALUES(1,'pkg',7,'/a','A',?)",
                    [sumiya_core::ReadingState::Reading.code()],
                )?;
                tx.execute(
                    "INSERT INTO chapter(manga,url,position,number) VALUES(1,'1',2,1),(1,'2',1,2),(1,'3',0,3)",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        let bell = std::sync::Arc::new(tokio::sync::Notify::new());
        let ring = bell.clone();
        let events = b
            .app
            .exec()
            .bus()
            .subscribe(Some(std::sync::Arc::new(move || ring.notify_one())));
        b.app.change_settings(|s| {
            s.network.offline = true;
            s.downloads.keep_ahead = 2;
        });
        b.app.exec().block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    bell.notified().await;
                    if events.drain().contains(&Event::Queue) {
                        break;
                    }
                }
            })
            .await
            .unwrap();
        });
        assert_eq!(b.run(b.app.downloads().list()).unwrap().len(), 2);
        b.app.shutdown();
    }

    #[test]
    fn trimming_includes_covers_and_results_left_out_of_the_accounts() {
        let b = Bench::new(0);
        let result = b
            .app
            .paths()
            .upscaled()
            .join(format!("{}.png", sumiya_core::ContentHash::of(b"result")));
        let cover = b.app.paths().cover(sumiya_core::MangaId(4), 0);
        for path in [&cover, &result] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"orphan").unwrap();
        }
        b.run(b.app.trim_caches(&Ctl::new(Priority::Background)))
            .unwrap();
        assert_eq!(b.app.results().usage().unwrap().bytes, 6);
        assert_eq!(b.app.cover_cache().usage().unwrap().bytes, 6);
        b.app.shutdown();
    }

    #[test]
    fn trimming_a_chosen_folder_only_removes_enhanced_pages() {
        let b = Bench::new(0);
        let dir = tempfile::tempdir().unwrap();
        b.run(b.app.move_results(Some(dir.path().to_owned())))
            .unwrap();
        let folder = dir.path().join("Sumiya");
        let hash = sumiya_core::ContentHash::of(b"page");
        let result = folder.join(format!("{hash}.png"));
        let foreign = folder.join("artwork.png");
        let longer = folder.join(format!("{hash}0.png"));
        let sub = folder.join(format!("{}.png", sumiya_core::ContentHash::of(b"album")));
        std::fs::create_dir(&sub).unwrap();
        let nested = sub.join(format!("{hash}.png"));
        for path in [&result, &foreign, &longer, &nested] {
            let file = std::fs::File::create(path).unwrap();
            file.set_len(10).unwrap();
            file.set_modified(std::time::UNIX_EPOCH + DAY).unwrap();
        }
        let cache = b.app.results();
        cache.set_limit(0);
        cache.reconcile().unwrap();
        assert_eq!(cache.trim().unwrap(), 10);
        assert!(!result.exists());
        assert!(foreign.is_file() && longer.is_file() && nested.is_file());
        b.app.shutdown();
    }

    #[test]
    fn an_unreadable_results_folder_does_not_stop_text_cache_trimming() {
        let b = Bench::new(0);
        let dir = tempfile::tempdir().unwrap();
        b.run(b.app.move_results(Some(dir.path().to_owned())))
            .unwrap();
        let results = dir.path().join("Sumiya");
        std::fs::remove_dir(&results).unwrap();
        std::fs::write(&results, b"not a folder").unwrap();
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
