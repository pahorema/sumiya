//! Decides what runs and when, and sees every job through to its end.
use crate::{
    Downloads, Policy,
    fetch::{MAX_PAGES, settled},
    lock,
    progress::{Group, Hold, QueueProgress, summarise},
    queue::{self, Claim, Control, Outcome, Pick, Place, Target},
    storage::{self, RESERVE},
};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use sumiya_core::{
    CancellationToken, ChapterId, Context, Ctl, Download, DownloadState, Error, ErrorKind, Event,
    MangaId, Notice, NoticeLevel, PageId, Priority, Result, Settings, Timestamp, ensure,
};
use sumiya_diagnostics::Gauge;
use tokio::task::JoinSet;

/// Pages asked for together by a job. The extension is shared with whoever is
/// reading, so no request should keep it for long.
const BATCH: u32 = 8;
/// How often progress reaches the database.
const SAVE_EVERY: Duration = Duration::from_secs(2);
/// Running jobs, free space and changes by another process have no reliable notification.
const LOOK_EVERY: Duration = Duration::from_secs(5);
const TIDY_EVERY: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy)]
enum Next {
    Empty,
    Watch,
    Held(Hold),
    Retry(i64),
}

impl Next {
    fn wait(
        self,
        now: time::OffsetDateTime,
        hours: Option<(u16, u16)>,
        tidy_in: Duration,
        shared: bool,
    ) -> Duration {
        // Changes to the clock or time zone and waking from suspend can move a deadline.
        let clock = Duration::from_secs(60);
        let mut wait = if shared {
            tidy_in.min(LOOK_EVERY)
        } else {
            tidy_in
        };
        let fraction = Duration::from_nanos(u64::from(now.nanosecond()));
        match self {
            Self::Empty
            | Self::Held(Hold::Away | Hold::Battery | Hold::Offline | Hold::Metered) => {
                return wait;
            }
            Self::Held(Hold::Schedule) => wait = wait.min(clock),
            Self::Retry(at) => {
                let left = at.saturating_sub(now.unix_timestamp()).max(0);
                wait = wait
                    .min(clock)
                    .min(Duration::from_secs(left as u64).saturating_sub(fraction));
            }
            Self::Watch | Self::Held(_) => wait = wait.min(LOOK_EVERY),
        }
        if let Some((from, to)) = hours.filter(|(from, to)| from % 1440 != to % 1440) {
            let minute = u16::from(now.hour()) * 60 + u16::from(now.minute());
            let open = within((from, to), minute);
            if matches!(self, Self::Held(Hold::Schedule)) && open {
                return Duration::ZERO;
            }
            let edge = if open { to } else { from };
            let minutes = (edge % 1440 + 1440 - minute) % 1440;
            let seconds = u64::from(minutes) * 60 - u64::from(now.second());
            wait = wait.min(Duration::from_secs(seconds).saturating_sub(fraction));
        }
        wait
    }
}

/// Work done on complete page files before publication, such as enhancement on the GPU.
#[async_trait::async_trait]
pub trait PageProcessor: Send + Sync + 'static {
    async fn process(&self, page: PageId, file: PathBuf, ctl: &Ctl) -> Result<()>;
}

/// Whether minute `now` of the day lies in a window that may span midnight. A window
/// that starts where it ends is the whole day.
fn within(window: (u16, u16), now: u16) -> bool {
    let (from, to) = (window.0 % 1440, window.1 % 1440);
    match from.cmp(&to) {
        std::cmp::Ordering::Less => (from..to).contains(&now),
        std::cmp::Ordering::Equal => true,
        std::cmp::Ordering::Greater => now >= from || now < to,
    }
}
fn minute_of_day() -> u16 {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    u16::from(now.hour()) * 60 + u16::from(now.minute())
}
/// The limit as bytes per second.
fn rate_of(settings: &Settings) -> u64 {
    u64::from(settings.downloads.bandwidth) * 1024
}
/// Fewer pages at a time when the allowance is small: a request that has started
/// cannot be slowed down, only the next one can wait.
fn batch_size(rate: u64, average_page: u64) -> u32 {
    if rate == 0 {
        return BATCH;
    }
    (rate * 2 / average_page.max(1)).clamp(1, u64::from(BATCH)) as u32
}

impl Policy {
    fn apply(self, progress: &mut QueueProgress, lease: Option<Timestamp>) {
        match self {
            Self::Checked(None) => progress.own_lease = lease,
            Self::Checked(Some(reason)) => {
                progress.hold = Some(reason);
                progress.next_ready = None;
            }
            Self::Unchecked => progress.next_ready = None,
        }
    }
}

impl Downloads {
    pub(crate) fn rate(&self) -> u64 {
        rate_of(&(self.0.settings)())
    }

    /// A process holds a shared lock while it can own a job. A vacant lock after
    /// a crash lets the next process start immediately, without stealing live jobs.
    async fn register(&self) -> Result<std::fs::File> {
        self.disk(&settled(), |i| {
            let tmp = i.paths.temp();
            std::fs::create_dir_all(&tmp)?;
            let marker = |pid| tmp.join(format!("queue-{pid}"));
            let owners = i.db.read(|db| {
                Ok(db.prepare("SELECT owner FROM download WHERE state='active' AND owner IS NOT NULL")?
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<sumiya_database::rusqlite::Result<Vec<_>>>()?)
            })?;
            let mut released = false;
            for owner in owners {
                let Some(pid) = owner.split_once('-').and_then(|(pid, _)| pid.parse::<u32>().ok()) else {
                    continue;
                };
                // Without a marker (older versions) let the lease expire as usual.
                if let Ok(file) = std::fs::File::options().read(true).write(true).open(marker(pid))
                    && file.try_lock().is_ok()
                {
                    released |= i.db.write(|tx| Ok(tx.execute(
                        "UPDATE download SET state='queued',lease=NULL,owner=NULL WHERE state='active' AND owner=?",
                        [owner],
                    )? > 0))?;
                }
            }
            if released {
                i.exec.emit(Event::Queue);
            }
            let file = std::fs::File::options().create(true).truncate(false).read(true).write(true)
                .open(marker(std::process::id()))?;
            file.lock_shared()?;
            Ok(file)
        }).await
    }

    /// Run the queue until the application closes.
    pub fn start(&self) {
        if self.0.started.swap(true, Ordering::Relaxed) {
            return;
        }
        let me = self.clone();
        self.0.exec.service("downloads", move |stop| async move {
            let _marker = me
                .register()
                .await
                .inspect_err(|e| tracing::warn!("registering the download queue: {e:#}"));
            if let Err(e) = me.reconcile_profile().await {
                tracing::warn!("saved chapters not checked: {e:#}");
            }
            // An unavailable external disk must not delay the queue.
            tokio::join!(me.serve(stop), async {
                if let Err(e) = me.tidy_external().await {
                    tracing::warn!("cleaning the download folder: {e:#}");
                }
            });
        });
    }

    async fn serve(&self, stop: CancellationToken) {
        let mut jobs: JoinSet<()> = JoinSet::new();
        let mut tidy = Instant::now();
        loop {
            let next = self.fill(&mut jobs, &stop).await.unwrap_or_else(|e| {
                tracing::warn!("download queue: {e:#}");
                Next::Watch
            });
            if Instant::now() >= tidy {
                tidy = Instant::now() + TIDY_EVERY;
                if let Err(e) = self.housekeeping().await {
                    tracing::warn!("download housekeeping: {e:#}");
                }
            }
            let hours = if self.0.forced.load(Ordering::Relaxed) {
                None
            } else {
                (self.0.settings)().downloads.schedule
            };
            let now = if hours.is_some() {
                time::OffsetDateTime::now_local()
                    .unwrap_or_else(|_| time::OffsetDateTime::now_utc())
            } else {
                time::OffsetDateTime::now_utc()
            };
            // Only on a computer can another process put work in this profile.
            let wait = next.wait(
                now,
                hours,
                tidy.saturating_duration_since(Instant::now()),
                !cfg!(target_os = "android"),
            );
            tokio::select! {
                () = stop.cancelled() => break,
                () = self.0.wake.notified() => {}
                Some(_) = jobs.join_next(), if !jobs.is_empty() => {}
                () = tokio::time::sleep(wait) => {}
            }
        }
        // Every job hands itself back to the queue before leaving.
        while jobs.join_next().await.is_some() {}
    }

    async fn housekeeping(&self) -> Result<()> {
        if let Some(days) = (self.0.settings)().downloads.remove_read_days {
            self.expire(days).await?;
        }
        Ok(())
    }

    /// Claim jobs until every allowed worker has one.
    async fn fill(&self, jobs: &mut JoinSet<()>, stop: &CancellationToken) -> Result<Next> {
        while jobs.try_join_next().is_some() {}
        if jobs.is_empty() {
            // Usually one index lookup suffices. Only look for the earliest retry
            // when no claim is ready and no lease might have expired.
            let ready = self.disk(&settled(), |i| {
                i.db.read(|db| {
                    Ok(db.prepare_cached(
                        "SELECT CASE WHEN EXISTS(SELECT 1 FROM download WHERE state='active')
                          OR EXISTS(SELECT 1 FROM download WHERE state='queued' AND ready<=unixepoch())
                          THEN 0 ELSE (SELECT min(ready) FROM download WHERE state='queued') END",
                    )?.query_row([], |r| r.get::<_, Option<i64>>(0))?)
                })
            }).await?;
            let Some(ready) = ready else {
                self.0.forced.store(false, Ordering::Relaxed);
                if matches!(
                    std::mem::take(&mut *lock(&self.0.hold)),
                    Policy::Checked(Some(_))
                ) {
                    self.0.exec.emit(Event::Queue);
                }
                return Ok(Next::Empty);
            };
            if ready > 0 {
                return Ok(self
                    .look_for_hold()
                    .await?
                    .map_or(Next::Retry(ready), Next::Held));
            }
        }
        loop {
            while jobs.try_join_next().is_some() {}
            if stop.is_cancelled() {
                return Ok(Next::Watch);
            }
            // A change of hours, power or network applies to running jobs too.
            if let Some(reason) = self.look_for_hold().await? {
                return Ok(Next::Held(reason));
            }
            if jobs.len() >= usize::from((self.0.settings)().downloads.workers) {
                return Ok(Next::Watch);
            }
            let Some((claim, owner)) = self.take().await? else {
                return Ok(Next::Watch);
            };
            let me = self.clone();
            let token = stop.child_token();
            lock(&self.0.jobs).insert(claim.chapter, token.clone());
            // The window can go away while the claim is on the disk.
            if lock(&self.0.asked).reason == Some(Hold::Away) {
                token.cancel();
            }
            lock(&self.0.live).start(claim.chapter, claim.manga, claim.completed, claim.bytes);
            Gauge::DownloadsActive.add(1);
            self.0.exec.emit(Event::Queue);
            jobs.spawn_on(
                async move {
                    me.run(claim, owner, token).await;
                    Gauge::DownloadsActive.add(-1);
                },
                self.0.exec.handle(),
            );
        }
    }
    async fn take(&self) -> Result<Option<(Claim, String)>> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let owner = format!(
            "{}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed),
            Timestamp::now().0
        );
        let settings = (self.0.settings)();
        let (workers, per_source) = (
            u32::from(settings.downloads.workers),
            u32::from(settings.downloads.per_source),
        );
        let name = owner.clone();
        let claim = self
            .disk(&settled(), move |i| {
                let running: Vec<_> = lock(&i.jobs).keys().copied().collect();
                i.db.write(|tx| {
                    queue::claim(tx, &name, workers, per_source, Timestamp::now(), &running)
                })
            })
            .await?;
        Ok(claim.map(|c| (c, owner)))
    }

    /// Whether something outside the queue keeps it from working.
    async fn look_for_hold(&self) -> Result<Option<Hold>> {
        let settings = (self.0.settings)();
        let forced = self.0.forced.load(Ordering::Relaxed);
        let asked = lock(&self.0.asked).reason;
        let hold = if asked == Some(Hold::Away) {
            Some(Hold::Away)
        } else if settings.network.offline {
            Some(Hold::Offline)
        } else if let Some(hold) = asked.filter(|h| !forced || *h == Hold::Offline) {
            Some(hold)
        } else if !forced
            && settings
                .downloads
                .schedule
                .is_some_and(|w| !within(w, minute_of_day()))
        {
            Some(Hold::Schedule)
        } else {
            self.disk(&settled(), |i| {
                if let Some((path, at)) = &*lock(&i.blocked)
                    && at.elapsed() < Duration::from_secs(30)
                    && (i.settings)().downloads.folder.as_ref() == Some(path)
                {
                    return Ok(Some(Hold::Folder));
                }
                Ok(match storage::free_space(i) {
                    Err(_) => Some(Hold::Folder),
                    Ok(Some(free)) if free < RESERVE => Some(Hold::Space),
                    _ => None,
                })
            })
            .await?
        };
        let checked = Policy::Checked(hold);
        let before = std::mem::replace(&mut *lock(&self.0.hold), checked);
        if before != checked {
            self.0.exec.emit(Event::Queue);
            if let Some(reason @ (Hold::Space | Hold::Folder)) = hold {
                self.0.exec.emit(Event::Notice(Notice::new(
                    NoticeLevel::Warning,
                    if reason == Hold::Folder {
                        "error-download-place"
                    } else {
                        "notice-download-space"
                    },
                )));
            }
        }
        // A storage failure blocks new claims, not jobs writing elsewhere.
        if !matches!(hold, None | Some(Hold::Space | Hold::Folder)) {
            self.stop_running();
        }
        Ok(hold)
    }

    fn stop_running(&self) {
        for token in lock(&self.0.jobs).values() {
            token.cancel();
        }
    }

    /// Whether this process is downloading chapters, not just reading pages.
    pub fn running(&self) -> bool {
        !lock(&self.0.jobs).is_empty()
    }

    /// Stop or resume work because of something only the caller can see, such as a
    /// laptop running on its battery or a metered connection.
    pub fn hold(&self, reason: Option<Hold>) {
        self.apply_hold(reason, false);
    }

    /// Keep the queue, not online reading or repair, when its window is gone.
    pub fn apply_hold(&self, reason: Option<Hold>, queue_only: bool) {
        let mut asked = lock(&self.0.asked);
        if queue_only || reason == Some(Hold::Away) {
            asked.readers.cancel();
        } else if asked.readers.is_cancelled() {
            asked.readers = CancellationToken::new();
        }
        if reason == Some(Hold::Away) {
            asked.away.cancel();
        } else if asked.reason == Some(Hold::Away) {
            asked.away = CancellationToken::new();
        }
        asked.reason = reason;
        drop(asked);
        if reason == Some(Hold::Away) {
            // No timer is guaranteed to run once the window is out of sight.
            self.stop_running();
        }
        self.0.wake.notify_one();
    }
    /// Ignore the hours, the battery and the kind of connection until the queue is empty.
    pub fn force(&self) {
        self.0.forced.store(true, Ordering::Relaxed);
        self.0.wake.notify_one();
    }
    /// Look at the queue and at the settings again now.
    pub fn nudge(&self) {
        lock(&self.0.blocked).take();
        self.0.wake.notify_one();
    }

    async fn run(&self, claim: Claim, owner: String, token: CancellationToken) {
        let ctl = Ctl::new(Priority::Background).cancel_with(token);
        let result = self.supervise(&claim, &owner, &ctl).await;
        let chapter = claim.chapter;
        let manga = claim.manga;
        let mut progress = lock(&self.0.live).progress(chapter, Instant::now());
        let state = match result {
            // Publication committed both the chapter and the queue row.
            Ok((pages, bytes)) => {
                if let Some(p) = &mut progress {
                    (p.pages, p.completed, p.bytes) = (Some(pages), pages, bytes);
                }
                self.changed(&[(manga, chapter)]);
                Some(DownloadState::Done)
            }
            Err(e) => {
                let released = ctl.cancel.is_cancelled()
                    || e.is_cancelled()
                    || e.message_key() == "error-download-place"
                    || (e.kind() == ErrorKind::Offline && (self.0.settings)().network.offline);
                let counts = progress
                    .as_ref()
                    .map_or((claim.completed, claim.bytes), |p| (p.completed, p.bytes));
                let settled = self
                    .disk(&settled(), move |i| {
                        // If the queue still has its reserve, only this archive
                        // does not fit. Do not remake it ahead of smaller chapters.
                        let low = e.message_key() == "error-download-space"
                            && matches!(storage::free_space(i), Ok(Some(free)) if free < RESERVE);
                        let outcome = if released || low {
                            Outcome::Released
                        } else {
                            tracing::warn!(chapter = chapter.0, "download: {e:#}");
                            Outcome::Failed(&e)
                        };
                        i.db.write(|tx| {
                            queue::settle(tx, &claim, &owner, outcome, counts, Timestamp::now())
                        })
                    })
                    .await;
                match settled {
                    Ok(state) => state,
                    Err(e) => {
                        tracing::warn!("download not settled: {e:#}");
                        None
                    }
                }
            }
        };
        lock(&self.0.live).jobs.remove(&chapter);
        lock(&self.0.jobs).remove(&chapter);
        if let (Some(state), Some(mut p)) = (state, progress) {
            p.state = state;
            p.bytes_per_second = 0;
            p.seconds_left = None;
            self.0.exec.emit(Event::Download(p));
        }
        self.0.exec.emit(Event::Queue);
        self.0.wake.notify_one();
    }
    /// Work on a job while keeping the claim alive.
    async fn supervise(&self, claim: &Claim, owner: &str, ctl: &Ctl) -> Result<(u32, u64)> {
        let work = self.work(claim, owner, ctl);
        tokio::pin!(work);
        let mut tick = tokio::time::interval(SAVE_EVERY);
        loop {
            tokio::select! {
                result = &mut work => return result,
                _ = tick.tick() => {
                    match self.renew(claim, owner).await {
                        // Paused, removed, or taken over by someone who thought us dead.
                        Ok(false) => ctl.cancel.cancel(),
                        Ok(true) => self.announce(claim.chapter),
                        Err(e) => tracing::warn!("download progress not saved: {e:#}"),
                    }
                }
            }
        }
    }
    async fn renew(&self, claim: &Claim, owner: &str) -> Result<bool> {
        let chapter = claim.chapter;
        let (completed, bytes) = lock(&self.0.live)
            .jobs
            .get(&chapter)
            .map_or((0, 0), |j| (j.completed, j.bytes));
        let owner = owner.to_owned();
        self.disk(&settled(), move |i| {
            i.db.write(|tx| queue::renew(tx, chapter, &owner, completed, bytes, Timestamp::now()))
        })
        .await
    }

    /// Bring every page that is not here yet, then turn them into a saved chapter.
    async fn work(&self, claim: &Claim, owner: &str, ctl: &Ctl) -> Result<(u32, u64)> {
        let chapter = claim.chapter;
        let _guard = self.guard(chapter);
        let mut before = None;
        let (pages, saved) = loop {
            let (total, first, run, here, saved) = self
                .disk(ctl, move |i| {
                    let (total, offline, bytes) = i.db.read(|db| {
                        Ok(db.query_row(
                            "SELECT pages,offline,bytes FROM chapter WHERE id=?",
                            [chapter.0],
                            |r| {
                                Ok((
                                    r.get::<_, Option<u32>>(0)?,
                                    r.get::<_, bool>(1)?,
                                    r.get::<_, i64>(2)? as u64,
                                ))
                            },
                        )?)
                    })?;
                    ensure!(
                        total.is_none_or(|n| (1..=MAX_PAGES).contains(&n)),
                        Corrupt,
                        "invalid length for chapter {chapter}"
                    );
                    // An older version could have been interrupted between saving
                    // the chapter and finishing the queue entry.
                    if offline {
                        let pages =
                            total.or_kind(ErrorKind::Corrupt, "saved chapter without a length")?;
                        return Ok((total, pages, 0, (pages, bytes), Some(bytes)));
                    }
                    let saved = storage::saved_pages(&i.paths.chapter(chapter));
                    let have = |n: u32| saved.binary_search_by_key(&n, |p| p.0).is_ok();
                    let first = (0..).find(|n| !have(*n)).unwrap_or(0);
                    let run = (first..first + BATCH).take_while(|n| !have(*n)).count() as u32;
                    let here: (u32, u64) = (saved.len() as u32, saved.iter().map(|p| p.1).sum());
                    Ok((total, first, run, here, None))
                })
                .await?;
            if let Some(job) = lock(&self.0.live).jobs.get_mut(&chapter) {
                job.pages = total.or(job.pages);
                (job.completed, job.bytes) = here;
            }
            if let Some(total) = total
                && first >= total
            {
                break (total, saved);
            }
            ensure!(
                before.replace((first, total)) != Some((first, total)),
                Corrupt,
                "page {first} never arrived"
            );
            let free = self
                .disk(ctl, storage::free_space)
                .await?
                .unwrap_or(u64::MAX);
            if free < RESERVE {
                return Err(Error::new(ErrorKind::Storage, format!("{free} bytes left"))
                    .key("error-download-space"));
            }
            let rate = self.rate();
            loop {
                let wait = lock(&self.0.bucket).delay(Instant::now(), self.rate());
                if wait.is_zero() {
                    break;
                }
                // Short steps, so a new limit takes effect at once.
                tokio::select! {
                    () = tokio::time::sleep(wait.min(Duration::from_secs(1))) => {}
                    () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
                }
            }
            let average = if here.0 > 0 {
                here.1 / u64::from(here.0)
            } else {
                400 << 10
            };
            let limit = run.min(batch_size(rate, average));
            self.obtain(chapter, first, limit, ctl).await?;
        };
        // Before the enhancement, whose results belong to the pixels of the saved page.
        if saved.is_none() {
            self.compress(chapter, pages, ctl).await?;
        }
        // Enhancement only warms the cache. It must not cost us a complete chapter.
        let processor = claim
            .upscale
            .then(|| lock(&self.0.processor).clone())
            .flatten();
        if let Some(processor) = processor {
            for index in 0..pages {
                ctl.check()?;
                let page = PageId::new(chapter, index);
                let result = if saved.is_none() {
                    processor
                        .process(page, self.0.paths.page(chapter, index), ctl)
                        .await
                } else {
                    self.process_saved(processor.as_ref(), page, ctl).await
                };
                if let Err(e) = result {
                    if e.is_cancelled() {
                        return Err(e);
                    }
                    tracing::warn!(
                        chapter = chapter.0,
                        index,
                        "enhancing a downloaded page: {e:#}"
                    );
                }
            }
        }
        let (claim, name, inner) = (claim.clone(), owner.to_owned(), ctl.clone());
        // Once the disk operation starts, wait for its commit or rollback even
        // when cancellation races the final rename.
        self.disk(&settled(), move |i| {
            if let Some(bytes) = saved {
                return i.db.write(|tx| {
                    inner.check()?;
                    let counts = (pages, bytes);
                    let done =
                        queue::settle(tx, &claim, &name, Outcome::Done, counts, Timestamp::now())?;
                    ensure!(done.is_some(), Cancelled, "the download was taken away");
                    Ok(counts)
                });
            }
            storage::publish(i, &claim, &name, pages, &inner)
        })
        .await
    }

    async fn process_saved(
        &self,
        processor: &dyn PageProcessor,
        page: PageId,
        ctl: &Ctl,
    ) -> Result<()> {
        match self.page(page.chapter, page.index, ctl).await? {
            crate::PageData::File(file) => processor.process(page, file, ctl).await,
            crate::PageData::Bytes(raw) => {
                let file = self
                    .disk(ctl, move |i| {
                        std::fs::create_dir_all(i.paths.temp())?;
                        let file = tempfile::NamedTempFile::new_in(i.paths.temp())?;
                        std::fs::write(file.path(), &*raw)?;
                        Ok(file)
                    })
                    .await?;
                processor.process(page, file.path().to_owned(), ctl).await
            }
        }
    }

    pub(crate) fn announce(&self, chapter: ChapterId) {
        let progress = lock(&self.0.live).progress(chapter, Instant::now());
        if let Some(p) = progress {
            self.0.exec.emit(Event::Download(p));
        }
    }
    pub(crate) fn changed(&self, touched: &[(MangaId, ChapterId)]) {
        let mut titles: Vec<MangaId> = touched.iter().map(|t| t.0).collect();
        titles.sort_unstable();
        titles.dedup();
        for manga in &titles {
            let chapters = touched
                .iter()
                .filter(|t| t.0 == *manga)
                .map(|t| t.1)
                .collect();
            self.0.exec.emit(Event::Chapters(*manga, chapters));
        }
        if !titles.is_empty() {
            self.0.exec.emit(Event::Manga(titles));
        }
    }
    pub(crate) fn stop_jobs(&self, chapters: &[ChapterId]) {
        let jobs = lock(&self.0.jobs);
        for chapter in chapters {
            if let Some(token) = jobs.get(chapter) {
                token.cancel();
            }
        }
    }

    /// Put chapters in the queue. Returns how many were added or started again.
    pub async fn enqueue(&self, pick: Pick, place: Place, upscale: bool) -> Result<usize> {
        let restart = matches!(
            pick,
            Pick::Chapters(_) | Pick::Title(_) | Pick::Range { .. } | Pick::Volume { .. }
        );
        self.disk(&Ctl::new(Priority::Adjacent), move |i| {
            let chapters = i.db.read(|db| queue::select(db, &pick))?;
            let count =
                i.db.write(|tx| queue::insert(tx, &chapters, place, upscale, restart))?;
            // Once the write starts it outlives the caller, so must its wake-up.
            if count > 0 {
                i.exec.emit(Event::Queue);
                i.wake.notify_one();
            }
            Ok(count)
        })
        .await
    }

    /// A check in the browser succeeded for this source.
    pub async fn site_checked(&self, source: sumiya_core::SourceId) -> Result<()> {
        self.disk(&settled(), move |i| {
            if i.db.write(|tx| queue::checked(tx, source))? > 0 {
                i.exec.emit(Event::Queue);
                i.wake.notify_one();
            }
            Ok(())
        })
        .await
    }

    /// Whether a worker is busy or could start by the given time.
    pub async fn work_by(&self, until: Timestamp) -> Result<bool> {
        self.disk(&Ctl::new(Priority::Adjacent), move |i| {
            i.db.read(|db| {
                Ok(db.prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM download WHERE state='active' OR (state='queued' AND ready<=?))"
                )?.query_row([until.0], |r| r.get(0))?)
            })
        }).await
    }

    /// Pause, resume, move or cancel one job, a title, a source or everything.
    pub async fn control(&self, target: Target, action: Control) -> Result<usize> {
        let me = self.clone();
        self.disk(&Ctl::new(Priority::Adjacent), move |i| {
                let touched = i.db.write(|tx| {
                    let touched = queue::control(tx, &target, action)?;
                    if matches!(action, Control::Pause | Control::Cancel) {
                        // Don't cancel a replacement claimed after this transaction.
                        me.stop_jobs(&touched);
                    }
                    if action == Control::Pause {
                        let live = lock(&i.live);
                        let mut save = tx.prepare_cached(
                            "UPDATE download SET completed=?2,bytes=?3 WHERE chapter=?1 AND state='paused'",
                        )?;
                        for chapter in &touched {
                            if let Some(job) = live.jobs.get(chapter) {
                                save.execute(sumiya_database::params![chapter.0, job.completed, job.bytes as i64])?;
                            }
                        }
                    }
                    Ok(touched)
                })?;
                if !touched.is_empty() {
                    i.exec.emit(Event::Queue);
                }
                i.wake.notify_one();
                Ok(touched.len())
            })
            .await
    }

    /// Give these jobs this order among themselves.
    pub async fn arrange(&self, order: Vec<ChapterId>) -> Result<()> {
        self.disk(&Ctl::new(Priority::Adjacent), move |i| {
            i.db.write(|tx| queue::arrange(tx, &order))
        })
        .await?;
        self.0.exec.emit(Event::Queue);
        Ok(())
    }

    async fn rows(&self) -> Result<(Vec<Download>, Option<Timestamp>)> {
        self.disk(&Ctl::new(Priority::Adjacent), |i| i.db.read(queue::list))
            .await
    }

    /// Every job, in the order it will be done, finished ones last. `error` starts with
    /// a line holding the localisation key; technical detail follows.
    pub async fn list(&self) -> Result<Vec<Download>> {
        let (mut rows, _) = self.rows().await?;
        lock(&self.0.live).update(&mut rows);
        Ok(rows)
    }

    /// The list and totals from the same queue and progress snapshot.
    pub async fn snapshot(&self) -> Result<(Vec<Download>, QueueProgress)> {
        let (mut rows, lease) = self.rows().await?;
        let mut live = lock(&self.0.live);
        live.update(&mut rows);
        let mut all = summarise(rows.iter().map(Group::from), &mut live, Instant::now());
        lock(&self.0.hold).apply(&mut all, lease);
        Ok((rows, all))
    }
    pub async fn progress(&self) -> Result<QueueProgress> {
        let (groups, lease) = self
            .disk(&Ctl::new(Priority::Adjacent), |i| i.db.read(queue::groups))
            .await?;
        let mut all = summarise(groups, &mut lock(&self.0.live), Instant::now());
        lock(&self.0.hold).apply(&mut all, lease);
        Ok(all)
    }
    pub fn set_processor(&self, processor: Option<std::sync::Arc<dyn PageProcessor>>) {
        *lock(&self.0.processor) = processor;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hours_may_span_midnight() {
        assert!(within((60, 120), 60) && within((60, 120), 119));
        assert!(!within((60, 120), 120) && !within((60, 120), 0));
        let night = (22 * 60, 6 * 60);
        assert!(within(night, 23 * 60) && within(night, 0) && within(night, 359));
        assert!(!within(night, 360) && !within(night, 12 * 60));
        assert!(within((0, 0), 700));
    }
    #[test]
    fn only_a_shared_empty_queue_needs_to_keep_looking() {
        let now = time::OffsetDateTime::UNIX_EPOCH;
        let tidy = Duration::from_secs(540);
        assert_eq!(Next::Empty.wait(now, None, tidy, false), tidy);
        assert!(Next::Empty.wait(now, None, tidy, true) < tidy);
        assert_eq!(Next::Held(Hold::Away).wait(now, None, tidy, false), tidy);
        assert!(Next::Held(Hold::Space).wait(now, None, tidy, false) <= Duration::from_secs(5));
        assert_eq!(
            Next::Retry(40).wait(now, None, Duration::from_secs(2), false),
            Duration::from_secs(2)
        );
        let late = now + Duration::from_secs(50);
        assert_eq!(
            Next::Retry(40).wait(late, None, tidy, false),
            Duration::ZERO
        );
        // A clock moved backwards must not put a retry to sleep for hours.
        assert!(Next::Retry(36000).wait(now, None, tidy, false) <= Duration::from_secs(60));
    }

    #[test]
    fn a_night_schedule_wakes_at_both_edges() {
        let midnight = time::OffsetDateTime::UNIX_EPOCH;
        let night = Some((23 * 60, 2 * 60));
        let wait = |next: Next, hour: u64| {
            let when = midnight + Duration::from_secs(hour * 3600) - Duration::from_millis(450);
            next.wait(when, night, TIDY_EVERY, false)
        };
        assert_eq!(
            wait(Next::Held(Hold::Schedule), 23),
            Duration::from_millis(450)
        );
        assert_eq!(wait(Next::Watch, 2), Duration::from_millis(450));
        assert_eq!(wait(Next::Retry(7203), 2), Duration::from_millis(450));
        assert_eq!(
            Next::Held(Hold::Schedule).wait(midnight, night, TIDY_EVERY, false),
            Duration::ZERO
        );
    }

    async fn wait_until_saved(d: &Downloads) {
        let ring = std::sync::Arc::new(tokio::sync::Notify::new());
        let wake = ring.clone();
        let events =
            d.0.exec
                .bus()
                .subscribe(Some(std::sync::Arc::new(move || wake.notify_one())));
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                events.drain();
                if d.progress().await.unwrap().all.done == 1 {
                    return;
                }
                ring.notified().await;
            }
        })
        .await
        .unwrap();
    }

    #[test]
    fn a_retry_starts_when_due_without_another_event() {
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        d.0.exec.block_on(async {
            d.now(vec![ChapterId(1)], false).await.unwrap();
            d.0.wake.notified().await;
            let at = Timestamp::now().0 + 1;
            d.0.db
                .write(|tx| Ok(tx.execute("UPDATE download SET ready=?", [at])?))
                .unwrap();
            let stop = CancellationToken::new();
            tokio::join!(d.serve(stop.clone()), async {
                wait_until_saved(d).await;
                assert!(Timestamp::now().0 >= at);
                stop.cancel();
            });
        });
    }

    #[test]
    fn leaving_during_enqueue_still_wakes_a_sleeping_queue_after_commit() {
        use sumiya_database::rusqlite::functions::FunctionFlags;
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        let (entered, mut waiting) = tokio::sync::mpsc::unbounded_channel();
        let (release, gate) = std::sync::mpsc::channel();
        d.0.db.write(|tx| {
            tx.create_scalar_function("writing", 0, FunctionFlags::SQLITE_UTF8, move |_| {
                entered.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(3)).unwrap();
                Ok(0)
            })?;
            tx.execute_batch("CREATE TEMP TRIGGER writing BEFORE INSERT ON download BEGIN SELECT writing(); END;")?;
            Ok(())
        }).unwrap();
        // Clearing an old hold tells us the scheduler has seen the empty queue.
        *lock(&d.0.hold) = Policy::Checked(Some(Hold::Away));
        let ring = std::sync::Arc::new(tokio::sync::Notify::new());
        let wake = ring.clone();
        let _events =
            d.0.exec
                .bus()
                .subscribe(Some(std::sync::Arc::new(move || wake.notify_one())));
        d.0.exec.block_on(async {
            let stop = CancellationToken::new();
            tokio::join!(d.serve(stop.clone()), async {
                tokio::time::timeout(Duration::from_secs(2), ring.notified())
                    .await
                    .unwrap();
                tokio::select! {
                    _ = d.now(vec![ChapterId(1)], false) => panic!("write was still in progress"),
                    result = waiting.recv() => result.unwrap(),
                }
                release.send(()).unwrap();
                wait_until_saved(d).await;
                stop.cancel();
            });
        });
    }

    #[derive(Default)]
    struct Processor {
        started: tokio::sync::Notify,
        calls: std::sync::atomic::AtomicU32,
    }
    #[async_trait::async_trait]
    impl PageProcessor for Processor {
        async fn process(&self, page: PageId, file: PathBuf, ctl: &Ctl) -> Result<()> {
            assert_eq!(page, PageId::new(ChapterId(1), 0));
            assert!(file.ends_with("0.img"));
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                self.started.notify_one();
                ctl.cancel.cancelled().await;
            }
            ctl.check()
        }
    }

    #[test]
    fn going_away_returns_even_forced_jobs_without_spending_an_attempt() {
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        let processor = std::sync::Arc::new(Processor::default());
        d.set_processor(Some(processor.clone()));
        d.0.exec.block_on(async {
            let stop = CancellationToken::new();
            let mut jobs = JoinSet::new();
            d.now(vec![ChapterId(1)], true).await.unwrap();
            d.0.db
                .write(|tx| Ok(tx.execute("UPDATE download SET attempts=2", [])?))
                .unwrap();
            d.force();
            d.fill(&mut jobs, &stop).await.unwrap();
            tokio::time::timeout(Duration::from_secs(5), processor.started.notified())
                .await
                .unwrap();
            assert!(d.running());
            d.hold(Some(Hold::Away));
            tokio::time::timeout(Duration::from_secs(5), jobs.join_next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            d.force();
            d.fill(&mut jobs, &stop).await.unwrap();
            let (rows, progress) = d.snapshot().await.unwrap();
            assert_eq!(progress.hold, Some(Hold::Away));
            assert_eq!(
                (rows[0].state, rows[0].attempts),
                (DownloadState::Queued, 2)
            );
            assert!(!d.running());
            d.hold(None);
            d.fill(&mut jobs, &stop).await.unwrap();
            while let Some(done) = jobs.join_next().await {
                done.unwrap();
            }
            assert_eq!(d.list().await.unwrap()[0].state, DownloadState::Done);
        });
    }

    #[test]
    fn full_queue_honours_a_hold_and_force_survives_backoff() {
        let profile = crate::TestProfile::new(true);
        let d = &profile.downloads;
        let processor = std::sync::Arc::new(Processor::default());
        d.set_processor(Some(processor.clone()));
        d.0.exec.block_on(async {
            let stop = CancellationToken::new();
            let mut jobs = JoinSet::new();
            let chapter = ChapterId(1);
            d.now(vec![chapter], true).await.unwrap();
            d.fill(&mut jobs, &stop).await.unwrap();
            tokio::time::timeout(Duration::from_secs(5), processor.started.notified())
                .await
                .unwrap();
            d.hold(Some(Hold::Metered));
            d.fill(&mut jobs, &stop).await.unwrap();
            assert_eq!(d.progress().await.unwrap().hold, Some(Hold::Metered));
            jobs.join_next().await.unwrap().unwrap();
            let (rows, totals) = d.snapshot().await.unwrap();
            assert_eq!(
                (rows[0].state, rows[0].attempts, rows[0].completed),
                (DownloadState::Queued, 0, 1)
            );
            assert_eq!(totals.all.pages_done, 1);
            assert_eq!(d.usage().await.unwrap().chapters, 0);
            assert!(d.0.paths.page(chapter, 0).is_file());

            d.0.db
                .write(|tx| Ok(tx.execute("UPDATE download SET ready=unixepoch()+3600", [])?))
                .unwrap();
            d.force();
            d.fill(&mut jobs, &stop).await.unwrap();
            assert!(jobs.is_empty());
            d.control(Target::All, Control::Resume).await.unwrap();
            d.fill(&mut jobs, &stop).await.unwrap();
            while let Some(done) = jobs.join_next().await {
                done.unwrap();
            }
            assert_eq!(processor.calls.load(Ordering::SeqCst), 2);
            let (rows, totals) = d.snapshot().await.unwrap();
            assert_eq!((rows[0].state, totals.all.done), (DownloadState::Done, 1));
            assert_eq!(d.usage().await.unwrap().bytes, rows[0].bytes);
            assert!(!d.0.paths.page(chapter, 0).exists());
        });
    }

    #[test]
    fn publication_rolls_back_if_the_queue_cannot_commit() {
        let profile = crate::TestProfile::new(true);
        let d = &profile.downloads;
        let chapter = ChapterId(1);
        let folder = (d.0.settings)().downloads.folder.clone().unwrap();
        let execute = |sql: &str| d.0.db.write(|tx| Ok(tx.execute_batch(sql)?)).unwrap();
        execute(
            "CREATE TRIGGER refuse BEFORE UPDATE OF state ON download
                 WHEN new.state='done' BEGIN SELECT raise(ABORT,'cannot commit'); END;",
        );
        d.0.exec.block_on(async {
            let mut jobs = JoinSet::new();
            let stop = CancellationToken::new();
            d.now(vec![chapter], false).await.unwrap();
            d.fill(&mut jobs, &stop).await.unwrap();
            while let Some(done) = jobs.join_next().await {
                done.unwrap();
            }
            let row = d.list().await.unwrap().remove(0);
            assert_eq!((row.state, row.attempts), (DownloadState::Queued, 1));
            assert_eq!(d.usage().await.unwrap().chapters, 0);
            assert_eq!(d.online_usage().await.unwrap().0, 1);
            assert!(d.0.paths.page(chapter, 0).is_file());
            assert!(!folder.join("B.cbz").exists());

            execute("DROP TRIGGER refuse");
            d.control(Target::All, Control::Resume).await.unwrap();
            d.fill(&mut jobs, &stop).await.unwrap();
            while let Some(done) = jobs.join_next().await {
                done.unwrap();
            }
            assert_eq!(d.list().await.unwrap()[0].state, DownloadState::Done);
            assert_eq!(d.online_usage().await.unwrap(), (0, 0));
            assert_eq!(d.usage().await.unwrap().chapters, 1);
            assert_eq!(
                sumiya_reader::Book::open(&folder.join("B.cbz"))
                    .unwrap()
                    .len(),
                1
            );
        });
    }

    #[test]
    fn a_crash_releases_fresh_claims_but_another_running_queue_keeps_its_own() {
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        d.0.exec.block_on(async {
            let marker = d.register().await.unwrap();
            d.now(vec![ChapterId(1)], false).await.unwrap();
            let (claim, _) = d.take().await.unwrap().unwrap();
            let other = d.register().await.unwrap();
            assert!(d.take().await.unwrap().is_none());
            drop((marker, other));
            let _new = d.register().await.unwrap();
            assert_eq!(d.take().await.unwrap().unwrap().0.chapter, claim.chapter);
        });
    }

    #[test]
    fn a_long_retry_is_not_imminent_work_unless_another_job_is_ready_or_active() {
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        d.0.exec.block_on(async {
            d.now(vec![ChapterId(1)], false).await.unwrap();
            d.0.db
                .write(|tx| Ok(tx.execute("UPDATE download SET ready=500", [])?))
                .unwrap();
            assert!(!d.work_by(Timestamp(499)).await.unwrap());
            assert!(d.work_by(Timestamp(500)).await.unwrap());
            d.0.db
                .write(|tx| Ok(tx.execute("UPDATE download SET state='active'", [])?))
                .unwrap();
            assert!(d.work_by(Timestamp(499)).await.unwrap());
        });
    }

    #[test]
    fn a_quiet_queue_clears_the_override_and_the_previous_hold() {
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        d.hold(Some(Hold::Offline));
        *lock(&d.0.hold) = Policy::Checked(Some(Hold::Offline));
        d.force();
        d.0.exec.block_on(async {
            d.fill(&mut JoinSet::new(), &CancellationToken::new())
                .await
                .unwrap();
            assert!(!d.0.forced.load(Ordering::Relaxed));
            assert_eq!(d.progress().await.unwrap().hold, None);
        });
    }

    #[test]
    fn only_a_checked_unblocked_queue_can_offer_the_next_start() {
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        d.0.db.write(|tx| {
            tx.execute_batch(
                "INSERT INTO chapter(id,manga,url,position) VALUES(2,1,'c',1),(3,1,'d',2);
                 INSERT INTO download(chapter,state,ready) VALUES(1,'queued',300),(2,'queued',100),(3,'paused',0);"
            )?;
            Ok(())
        }).unwrap();
        d.0.exec.block_on(async {
            let next = || async {
                let progress = d.progress().await.unwrap();
                assert_eq!(progress, d.snapshot().await.unwrap().1);
                progress.next_ready
            };
            assert_eq!(next().await, None);
            d.hold(Some(Hold::Metered));
            d.look_for_hold().await.unwrap();
            assert_eq!(next().await, None);
            d.hold(None);
            d.look_for_hold().await.unwrap();
            assert_eq!(next().await, Some(Timestamp(100)));
            d.take().await.unwrap().unwrap();
            assert_eq!(next().await, None);
        });
    }

    #[test]
    fn progress_matches_a_snapshot_including_jobs_ahead_of_the_disk() {
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        d.0.db
            .write(|tx| {
                tx.execute_batch(
                    "INSERT INTO manga(id,package,source,url,title) VALUES(2,'b',42,'z','Second');
                 INSERT INTO chapter(id,manga,url,position,pages) VALUES
                    (2,1,'c',1,20),(3,2,'d',2,NULL),(4,2,'e',3,4),(5,2,'f',4,8),(6,2,'g',5,4);
                 INSERT INTO download(chapter,state,priority,completed,bytes) VALUES
                    (1,'active',6,0,0),(2,'done',2,20,800),(3,'queued',5,0,0),
                    (4,'queued',4,5,50),(5,'paused',3,2,40),(6,'failed',1,1,25);",
                )?;
                Ok(())
            })
            .unwrap();
        let chapter = ChapterId(1);
        lock(&d.0.live).start(chapter, MangaId(1), 1, 100);
        d.0.exec.block_on(async {
            d.look_for_hold().await.unwrap();
            let progress = d.progress().await.unwrap();
            assert_eq!(progress, d.snapshot().await.unwrap().1);
            assert_eq!(progress.all.bytes, 1015);
            assert_eq!(
                (
                    progress.all.pages,
                    progress.all.pages_done,
                    progress.all.unknown
                ),
                (17, 8, 1)
            );
            let pid = std::process::id();
            d.0.db
                .write(|tx| {
                    tx.execute(
                        "UPDATE download SET state='active',owner=?1,lease=100 WHERE chapter=1",
                        [format!("{pid}-1-1")],
                    )?;
                    tx.execute(
                        "UPDATE download SET state='active',owner=?1,lease=9999 WHERE chapter=3",
                        [format!("{pid}0-1-1")],
                    )?;
                    Ok(())
                })
                .unwrap();
            let past = d.progress().await.unwrap();
            assert_eq!(past, d.snapshot().await.unwrap().1);
            assert_eq!(past.own_lease, Some(Timestamp(100)));
            d.0.db
                .write(|tx| {
                    tx.execute(
                        "UPDATE download SET state='active',owner=?1,lease=500 WHERE chapter=4",
                        [format!("{pid}-2-1")],
                    )?;
                    Ok(())
                })
                .unwrap();
            let later = d.progress().await.unwrap();
            assert_eq!(later, d.snapshot().await.unwrap().1);
            assert_eq!(later.own_lease, Some(Timestamp(500)));
        });
    }

    #[test]
    fn small_allowances_ask_for_fewer_pages() {
        assert_eq!(batch_size(0, 400_000), BATCH);
        assert_eq!(batch_size(100_000, 400_000), 1);
        assert_eq!(batch_size(800_000, 400_000), 4);
        assert_eq!(batch_size(10_000_000, 0), BATCH);
    }
}
