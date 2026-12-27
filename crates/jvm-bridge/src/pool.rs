//! Workers kept alive between requests, one for each package.
//!
//! A package needs a process of its own: AndroidCompat has one folder for preferences,
//! one cookie jar and one set of services for the whole JVM.
use crate::{
    lease::Lease,
    os::{self, Isolation, Spawn},
    process::{Answer, Pages, Worker},
    protocol::{self, Loaded, LoadedSource, Op, Origin, Vitals, WebCookie},
    queue::Queue,
    runtime::{JvmRuntime, Prepared},
};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use sumiya_core::{
    CancellationToken, ContentHash, Context, Ctl, Error, ErrorKind, Feed, Field, FieldValue,
    NetworkSettings, PackageName, PageArrival, Priority, Result, SourceChapter, SourceDetails,
    SourceId, SourceManga, SourcePage, digest, ensure,
};
use sumiya_diagnostics::{Counter, Gauge, Metric};
use sumiya_exec::Exec;
use tokio::sync::Notify;

const MIB: u64 = 1 << 20;
/// What a worker weighs, for deciding how many fit.
const WEIGHT: u64 = 320 * MIB;
/// Memory a worker may use besides its Java heap.
const OUTSIDE_HEAP: u64 = 640 * MIB;
const JAR_LIMIT: u64 = 96 * MIB;
/// Longest lists of the reader's own chapters stay below this.
const MOST_PAGES: u32 = 3000;
const TICK: Duration = Duration::from_millis(500);
/// At the end of the application, how long to wait for workers to leave by themselves.
const FAREWELL: Duration = Duration::from_millis(1500);
const HEARTBEAT: Duration = Duration::from_secs(10);
const START: Duration = Duration::from_secs(30);
const LOAD: Duration = Duration::from_secs(60);
const PATIENCE: Duration = Duration::from_secs(3);
/// A worker is replaced after this many requests: nothing that leaks can grow for ever.
const SERVICE_LIFE: u64 = 3000;
/// Says that a folder has been given to the container it names.
const CONTAINED: &str = "access.container";
const VERIFIER: &str = "verify";
const CONVERTER: &str = "convert";

/// The program that calls [`crate::worker_main`], and the folders to use.
#[derive(Clone, Debug)]
pub struct PoolConfig {
    pub program: PathBuf,
    /// Arguments before those the pool adds: `--jvm` for the application itself.
    pub args: Vec<OsString>,
    /// One folder per package is made in here: [`sumiya_core::Paths::jvm`].
    pub homes: PathBuf,
    /// For files that can be made again.
    pub cache: PathBuf,
    pub limits: Limits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Processes alive at once; 0 decides from the memory that is free.
    pub workers: usize,
    /// How long a process without requests stays.
    pub idle: Duration,
    /// For a request that brings its own none. Pages count from the last piece received.
    pub timeout: Duration,
    pub heap_mib: u32,
    /// The strongest confinement to try. On computers weaker ones may follow.
    pub isolation: Isolation,
}
impl Default for Limits {
    fn default() -> Self {
        Self::from(&NetworkSettings::default())
    }
}
impl From<&NetworkSettings> for Limits {
    fn from(s: &NetworkSettings) -> Self {
        Self {
            workers: usize::from(s.workers),
            idle: Duration::from_secs(u64::from(s.idle_minutes.max(1)) * 60),
            timeout: Duration::from_secs(u64::from(s.timeout_seconds.max(5))),
            heap_mib: 512,
            isolation: Isolation::Container,
        }
    }
}

/// One installed version of an extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub package: PackageName,
    pub jar: PathBuf,
    pub hash: ContentHash,
    pub classes: String,
    /// The reader lets this extension talk to servers on this very computer, which a
    /// container cannot. It then runs with low integrity instead.
    pub this_computer: bool,
}

/// A downloaded package before anyone trusts it. The files belong in [`Pool::staging`].
#[derive(Clone, Debug)]
pub struct Candidate {
    pub package: PackageName,
    pub version: i64,
    /// Fingerprint of the certificate the repository signs with.
    pub key: String,
    pub apk: PathBuf,
    /// The same code as a JAR, when the repository publishes it.
    pub jar: Option<PathBuf>,
}
/// A package whose signature holds.
#[derive(Clone, Debug)]
pub struct Verified {
    pub jar: PathBuf,
    pub classes: String,
    /// The JAR was made here from Android code.
    pub converted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkerState {
    Starting,
    Busy,
    Idle,
    /// Ended by itself; the next request starts it again.
    Crashed,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct WorkerStatus {
    pub process: Option<u32>,
    pub package: String,
    pub state: WorkerState,
    pub isolation: Isolation,
    /// Resident and private bytes, or zero when the system does not report them.
    pub working_set: u64,
    pub private: u64,
    /// Bytes of the Java heap in use, as of the last heartbeat.
    pub heap: u64,
    pub requests: u64,
    pub running: usize,
    pub waiting: usize,
    pub last_ms: u32,
    pub restarts: u32,
    pub uptime_seconds: u64,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct PoolStatus {
    /// The Java runtime is installed.
    pub available: bool,
    /// The strongest confinement that works on this computer, as far as tried.
    pub isolation: Isolation,
    /// Classes have been prepared, so that workers start in half the time.
    pub archived: bool,
    pub most: usize,
    pub workers: Vec<WorkerStatus>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Record {
    requests: u64,
    last_ms: u32,
    restarts: u32,
    /// Crashes in a row, and when the next attempt may be made.
    streak: u32,
    not_before: Option<Instant>,
    starting: bool,
}
/// Everything about one package that outlives its processes.
struct Seat {
    package: String,
    queue: Queue,
    /// Held while a worker is started or ended.
    door: Arc<tokio::sync::Mutex<()>>,
    live: Mutex<Option<Arc<Live>>>,
    record: Mutex<Record>,
}
impl Seat {
    fn live(&self) -> Option<Arc<Live>> {
        lock(&self.live).clone()
    }
}

/// What a process is started for.
#[derive(Clone, PartialEq, Eq)]
struct Purpose {
    /// The extension to load, or none for verifying packages.
    artifact: Option<Artifact>,
    /// The strongest confinement it works with.
    most: Isolation,
}
impl From<&Artifact> for Purpose {
    fn from(a: &Artifact) -> Self {
        Self {
            most: if a.this_computer {
                Isolation::LowIntegrity
            } else {
                Isolation::Container
            },
            artifact: Some(a.clone()),
        }
    }
}

enum Ending {
    Retired,
    Crashed,
}

struct Live {
    worker: Worker,
    purpose: Purpose,
    configured: Isolation,
    isolation: Isolation,
    sources: Vec<LoadedSource>,
    /// The lock on the folder, and the JAR nobody may change while it is in use.
    held: Mutex<Option<(Lease, Option<File>)>>,
    _room: Room,
    served: AtomicU64,
    used: Mutex<Instant>,
    trimmed: AtomicBool,
    /// Only a crash should cause a pending request to start another process.
    ending: Mutex<Option<Ending>>,
    asked: Mutex<Instant>,
    vitals: Mutex<Vitals>,
}
impl Live {
    fn touch(&self) {
        *lock(&self.used) = Instant::now();
        self.trimmed.store(false, Ordering::Relaxed);
    }
    fn rested(&self) -> Duration {
        lock(&self.used).elapsed()
    }
    fn usable(&self, purpose: &Purpose, configured: Isolation) -> bool {
        // A permitted fallback is not the same as permission to keep a less confined
        // process after the reader revoked access to this computer.
        !self.worker.gone().is_cancelled()
            && !self.worker.spoiled()
            && self.served.load(Ordering::Relaxed) < SERVICE_LIFE
            && lock(&self.ending).is_none()
            && self.purpose == *purpose
            && self.configured == configured
    }
    async fn close(&self) {
        lock(&self.ending).get_or_insert(Ending::Retired);
        self.worker.quit(PATIENCE).await;
        lock(&self.held).take();
    }
    fn wanted_elsewhere(&self) -> bool {
        lock(&self.held)
            .as_ref()
            .is_some_and(|(lease, _)| lease.wanted())
    }
}

/// Per runtime. A second failure leaves the workers starting without an archive.
#[derive(Debug, Default)]
pub(crate) struct Archiving(std::sync::atomic::AtomicU8);

impl Archiving {
    fn start(&self) -> Option<u8> {
        let failures = self.0.load(Ordering::Relaxed);
        if failures >= 2 {
            return None;
        }
        self.0
            .compare_exchange(failures, 2, Ordering::Relaxed, Ordering::Relaxed)
            .ok()
    }

    fn failed(&self, before: u8) {
        self.0.store(before + 1, Ordering::Relaxed);
    }
}

#[test]
fn the_archive_may_retry_one_failure_but_never_run_twice_at_once() {
    let archive = Archiving::default();
    let first = archive.start().unwrap();
    assert!(archive.start().is_none());
    archive.failed(first);
    let next = archive.start().unwrap();
    archive.failed(next);
    assert!(archive.start().is_none());
}

struct Inner {
    exec: Exec,
    config: PoolConfig,
    limits: Mutex<Limits>,
    runtime: Mutex<Option<JvmRuntime>>,
    available: AtomicBool,
    prepared: tokio::sync::Mutex<Option<Arc<Prepared>>>,
    ready: Mutex<Option<Arc<Prepared>>>,
    /// Lowered when a confinement turns out not to work.
    isolation: Mutex<Isolation>,
    seats: Mutex<HashMap<String, Arc<Seat>>>,
    alive: Arc<Rooms>,
    /// Someone should look after the workers.
    awake: Notify,
}
#[derive(Default)]
struct Rooms {
    taken: Mutex<usize>,
    freed: Notify,
}
/// The place of one process among those that may be alive.
struct Room(Arc<Rooms>);
impl Drop for Room {
    fn drop(&mut self) {
        *lock(&self.0.taken) -= 1;
        self.0.freed.notify_waiters();
    }
}

/// Cheap to clone.
#[derive(Clone)]
pub struct Pool(Arc<Inner>);

impl Pool {
    pub fn new(exec: &Exec, runtime: Option<JvmRuntime>, config: PoolConfig) -> Self {
        let pool = Self(Arc::new(Inner {
            exec: exec.clone(),
            limits: Mutex::new(config.limits),
            isolation: Mutex::new(config.limits.isolation),
            config,
            available: AtomicBool::new(runtime.as_ref().is_some_and(JvmRuntime::is_present)),
            runtime: Mutex::new(runtime),
            prepared: tokio::sync::Mutex::default(),
            ready: Mutex::default(),
            seats: Mutex::default(),
            alive: Arc::default(),
            awake: Notify::new(),
        }));
        let keeper = pool.clone();
        exec.service("extension workers", move |stop| async move {
            keeper.look_after(stop).await;
        });
        pool
    }

    /// Follow a change of the settings.
    pub fn configure(&self, limits: Limits) {
        let before = std::mem::replace(&mut *lock(&self.0.limits), limits);
        if before.isolation != limits.isolation {
            *lock(&self.0.isolation) = limits.isolation;
        }
        self.0.awake.notify_one();
    }
    /// Return whether the runtime changed. Even a repair installs to a new folder;
    /// verifying the same files leaves running requests alone.
    pub async fn set_runtime(&self, runtime: Option<JvmRuntime>) -> bool {
        let available = runtime.as_ref().is_some_and(JvmRuntime::is_present);
        let mut prepared = self.0.prepared.lock().await;
        if self.is_available() == available && *lock(&self.0.runtime) == runtime {
            return false;
        }
        *prepared = None;
        *lock(&self.0.ready) = None;
        *lock(&self.0.runtime) = runtime;
        self.0.available.store(available, Ordering::Relaxed);
        drop(prepared);
        self.retire_all().await;
        true
    }
    pub fn is_available(&self) -> bool {
        self.0.available.load(Ordering::Relaxed)
    }

    /// The strongest confinement found, without inspecting the workers.
    pub fn isolation(&self) -> Isolation {
        *lock(&self.0.isolation)
    }

    // ── Requests ──

    /// The sources the extension offers. Starts it if needed: a way to try a version.
    pub async fn open(&self, at: &Artifact, ctl: &Ctl) -> Result<Vec<LoadedSource>> {
        let seat = self.seat(at.package.as_str());
        let _turn = seat.queue.turn(ctl).await?;
        let live = self.live(&seat, &at.into(), ctl).await?;
        live.touch();
        Ok(live.sources.clone())
    }
    pub async fn list(
        &self,
        at: &Artifact,
        source: SourceId,
        feed: &Feed,
        page: u32,
        ctl: &Ctl,
    ) -> Result<SourcePage> {
        let (feed, query, filters) = match feed {
            Feed::Popular => ("popular", String::new(), Vec::new()),
            Feed::Latest => ("latest", String::new(), Vec::new()),
            Feed::Search { query, filters } => ("search", query.clone(), filters.clone()),
        };
        let op = Op::List {
            source,
            feed,
            page,
            query,
            filters,
        };
        protocol::parse(&self.ask(at, &op, ctl).await?.0)
    }
    pub async fn details(
        &self,
        at: &Artifact,
        source: SourceId,
        manga: &SourceManga,
        ctl: &Ctl,
    ) -> Result<SourceDetails> {
        let op = Op::Details {
            source,
            manga: manga.clone(),
        };
        protocol::parse(&self.ask(at, &op, ctl).await?.0)
    }
    /// Bring pages `first..first + limit` into `dir`. If the process has to be started
    /// again half way, a page may be reported twice.
    pub async fn pages(
        &self,
        at: &Artifact,
        source: SourceId,
        chapter: &SourceChapter,
        first: u32,
        limit: u32,
        dir: &Path,
        arrival: &(dyn Fn(PageArrival) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<u32> {
        let end = first.saturating_add(limit).min(MOST_PAGES);
        let op = Op::Pages {
            source,
            chapter: chapter.clone(),
            first,
            limit: end.saturating_sub(first),
            parallel: if ctl.priority() == Priority::Prefetch {
                2
            } else {
                3
            },
        };
        let pages = || Pages {
            dir,
            first,
            end,
            arrival,
        };
        let (answer, _) = self
            .run(at.package.as_str(), &at.into(), &op, Some(&pages), ctl)
            .await?;
        Ok(protocol::parse::<protocol::Count>(&answer)?.count)
    }
    pub async fn cover(
        &self,
        at: &Artifact,
        source: SourceId,
        url: &str,
        ctl: &Ctl,
    ) -> Result<Vec<u8>> {
        let url = url.to_owned();
        Ok(self.ask(at, &Op::Cover { source, url }, ctl).await?.1)
    }
    pub async fn filters(&self, at: &Artifact, source: SourceId, ctl: &Ctl) -> Result<Vec<Field>> {
        let (answer, _) = self.ask(at, &Op::Filters { source }, ctl).await?;
        Ok(protocol::parse::<protocol::Fields>(&answer)?.fields)
    }
    /// The preferences after making the given changes, if any.
    pub async fn preferences(
        &self,
        at: &Artifact,
        source: SourceId,
        edits: Vec<(String, FieldValue)>,
        ctl: &Ctl,
    ) -> Result<Vec<Field>> {
        let (answer, _) = self
            .ask(at, &Op::Preferences { source, edits }, ctl)
            .await?;
        Ok(protocol::parse::<protocol::Fields>(&answer)?.fields)
    }
    /// Where a person can pass the check of a site: `page`, if it belongs to the site of
    /// the source, or else its front page.
    pub async fn origin(
        &self,
        at: &Artifact,
        source: SourceId,
        page: Option<String>,
        ctl: &Ctl,
    ) -> Result<Origin> {
        protocol::parse(&self.ask(at, &Op::Origin { source, page }, ctl).await?.0)
    }
    /// Give the extension the cookies of a manual check. Returns how many fit its site.
    pub async fn import_cookies(
        &self,
        at: &Artifact,
        source: SourceId,
        origin: &Origin,
        cookies: Vec<WebCookie>,
        ctl: &Ctl,
    ) -> Result<u32> {
        let op = Op::Cookies {
            source,
            url: origin.url.clone(),
            agent: origin.agent.clone(),
            cookies,
        };
        Ok(protocol::parse::<protocol::Imported>(&self.ask(at, &op, ctl).await?.0)?.imported)
    }

    /// A fresh folder for a package to be verified, removed with the guard.
    pub fn staging(&self) -> Result<tempfile::TempDir> {
        let parent = self.home(VERIFIER);
        fs::create_dir_all(&parent)?;
        Ok(tempfile::Builder::new()
            .prefix("package-")
            .tempdir_in(parent)?)
    }
    /// Check the signature of a package. Runs none of it.
    #[cfg(target_os = "android")]
    pub async fn verify(&self, candidate: &Candidate, ctl: &Ctl) -> Result<Verified> {
        let candidate = candidate.clone();
        self.0.exec.disk(ctl, move || os::verify(&candidate)).await
    }
    /// Check the signatures of a package, converting its code if needed. Runs none of it.
    #[cfg(not(target_os = "android"))]
    pub async fn verify(&self, candidate: &Candidate, ctl: &Ctl) -> Result<Verified> {
        // The verifier may write in the folder these files are in, but not to them.
        let held = [Some(&candidate.apk), candidate.jar.as_ref()]
            .into_iter()
            .flatten()
            .map(|path| Held::new(path))
            .collect::<Result<Vec<Held>>>()?;
        let op = Op::Verify {
            apk: candidate.apk.clone(),
            jar: candidate.jar.clone(),
            key: candidate.key.clone(),
            package: candidate.package.to_string(),
            version: candidate.version,
        };
        let mut purpose = Purpose {
            artifact: None,
            most: Isolation::Container,
        };
        let (answer, _) = self.run(VERIFIER, &purpose, &op, None, ctl).await?;
        let protocol::Checked { classes } = protocol::parse(&answer)?;
        held.iter().try_for_each(Held::check)?;
        if let Some(jar) = &candidate.jar {
            return Ok(Verified {
                jar: jar.clone(),
                classes,
                converted: false,
            });
        }
        // Java takes every ZIP file for read-only in a confined process: it asks Windows in
        // a way that does not know about the confinement. The converter has to write one,
        // so there it runs without, in a process of its own. It sees only packages whose
        // signature holds. Elsewhere the verifier does it, which has their folder already.
        let mut who = VERIFIER;
        if cfg!(windows) {
            who = CONVERTER;
            purpose.most = Isolation::Job;
        }
        let out = candidate.apk.with_file_name("converted.jar");
        let op = Op::Convert {
            apk: candidate.apk.clone(),
            out: out.clone(),
        };
        self.run(who, &purpose, &op, None, ctl).await?;
        Ok(Verified {
            jar: out,
            classes,
            converted: true,
        })
    }

    async fn ask(&self, at: &Artifact, op: &Op, ctl: &Ctl) -> Result<Answer> {
        self.run(at.package.as_str(), &at.into(), op, None, ctl)
            .await
    }

    async fn run<'a>(
        &self,
        name: &str,
        purpose: &Purpose,
        op: &Op,
        pages: Option<&(dyn Fn() -> Pages<'a> + Sync)>,
        ctl: &Ctl,
    ) -> Result<Answer> {
        ensure!(
            !self.0.exec.stopping().is_cancelled(),
            Cancelled,
            "the application is closing"
        );
        Gauge::WorkerRequests.add(1);
        let _count = scopeguard(|| Gauge::WorkerRequests.add(-1));
        let seat = self.seat(name);
        let limit = ctl.timeout.unwrap_or(lock(&self.0.limits).timeout);
        let mut retried = false;
        loop {
            let turn = seat.queue.turn(ctl).await?;
            let live = self.live(&seat, purpose, ctl).await?;
            let start = Instant::now();
            let result = live
                .worker
                .call(op, pages.map(|p| p()), &ctl.cancel, limit)
                .await;
            live.touch();
            live.served.fetch_add(1, Ordering::Relaxed);
            {
                let mut record = lock(&seat.record);
                record.requests += 1;
                record.last_ms = start.elapsed().as_millis() as u32;
                if result.is_ok() {
                    record.streak = 0;
                }
            }
            if result.is_ok() {
                Metric::SourceRequest.record(start.elapsed());
            }
            let died = live.worker.gone().is_cancelled();
            let retired = died && !self.crashed(&seat, &live);
            drop((live, turn));
            match result {
                Err(e) if retired && e.kind() == ErrorKind::Worker => {
                    return Err(Error::cancelled());
                }
                Err(e) if died && e.kind() == ErrorKind::Worker && op.repeatable() && !retried => {
                    tracing::warn!(package = name, "extension process lost, asking again: {e}");
                    retried = true;
                }
                other => return other,
            }
        }
    }

    // ── Processes ──

    fn seat(&self, package: &str) -> Arc<Seat> {
        lock(&self.0.seats)
            .entry(package.to_owned())
            .or_insert_with(|| {
                Arc::new(Seat {
                    package: package.to_owned(),
                    queue: Queue::default(),
                    door: Arc::default(),
                    live: Mutex::default(),
                    record: Mutex::default(),
                })
            })
            .clone()
    }
    fn seats(&self) -> Vec<Arc<Seat>> {
        lock(&self.0.seats).values().cloned().collect()
    }
    /// Version 0.2 used the same folders, so its preferences and cookies are found.
    fn home(&self, package: &str) -> PathBuf {
        let name = if [VERIFIER, CONVERTER].contains(&package) {
            package.to_owned()
        } else {
            digest(package.as_bytes())
        };
        self.0.config.homes.join(name)
    }

    /// The worker of a package, started if it is not running.
    async fn live(&self, seat: &Arc<Seat>, purpose: &Purpose, ctl: &Ctl) -> Result<Arc<Live>> {
        ctl.check()?;
        let usable = |live: &Arc<Live>| live.usable(purpose, lock(&self.0.limits).isolation);
        if let Some(live) = seat.live().filter(usable) {
            return Ok(live);
        }
        let door = tokio::select! {
            biased;
            () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            door = seat.door.clone().lock_owned() => door,
        };
        if let Some(live) = seat.live().filter(usable) {
            return Ok(live);
        }
        // Once begun, a start goes on without the one who asked: the next request will be
        // glad of it. Shutdown still cancels it.
        let (pool, seat, purpose) = (self.clone(), seat.clone(), purpose.clone());
        let own = Ctl {
            urgency: ctl.urgency.clone(),
            cancel: self.0.exec.stopping().child_token(),
            timeout: None,
        };
        let work = self.0.exec.spawn(async move {
            let _door = door;
            pool.replace(&seat, purpose, None, &own).await
        });
        tokio::select! {
            biased;
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
            result = work => result.unwrap_or_else(|_| Err(Error::cancelled())),
        }
    }

    async fn replace(
        &self,
        seat: &Arc<Seat>,
        purpose: Purpose,
        reserved: Option<Room>,
        ctl: &Ctl,
    ) -> Result<Arc<Live>> {
        lock(&seat.record).starting = true;
        let _starting = scopeguard(|| lock(&seat.record).starting = false);
        let old = lock(&seat.live).take();
        if let Some(old) = old {
            if old.worker.gone().is_cancelled() {
                self.crashed(seat, &old);
            }
            // Requests already talking to it may finish.
            let start = Instant::now();
            while Arc::strong_count(&old) > 1
                && !old.worker.gone().is_cancelled()
                && !ctl.cancel.is_cancelled()
                && start.elapsed() < Duration::from_secs(10)
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            old.close().await;
        }
        let pause = lock(&seat.record)
            .not_before
            .map(|t| t.saturating_duration_since(Instant::now()))
            .unwrap_or_default();
        ensure!(
            pause < Duration::from_secs(5),
            Worker,
            "the extension keeps ending unexpectedly; trying again in {} s",
            pause.as_secs()
        );
        tokio::time::sleep(pause).await;
        let live = self.start(seat, purpose, reserved, ctl).await;
        match live {
            Ok(live) => {
                let live = Arc::new(live);
                *lock(&seat.live) = Some(live.clone());
                self.0.awake.notify_one();
                self.archive_later();
                Ok(live)
            }
            Err(e) => {
                if e.kind() == ErrorKind::Worker {
                    delay(&mut lock(&seat.record));
                }
                Err(e.context(format!("starting {}", seat.package)))
            }
        }
    }

    async fn start(
        &self,
        seat: &Seat,
        purpose: Purpose,
        reserved: Option<Room>,
        ctl: &Ctl,
    ) -> Result<Live> {
        let artifact = purpose.artifact.as_ref();
        let timer = Metric::WorkerStart.timer();
        let prepared = self.prepared().await?;
        let room = match reserved {
            Some(room) => room,
            None => self.room(ctl).await?,
        };
        let home = self.home(&seat.package);
        let place = home.clone();
        self.0
            .exec
            .disk(ctl, move || Ok(fs::create_dir_all(place)?))
            .await?;
        let lease = Lease::take(&home, &ctl.cancel, START).await?;
        // The folder is ours now. What the last worker left half done is not needed.
        let (place, wanted) = (home.clone(), artifact.map(|a| (a.jar.clone(), a.hash)));
        let jar = self
            .0
            .exec
            .disk(ctl, move || {
                let tmp = place.join("tmp");
                let _ = fs::remove_dir_all(&tmp);
                fs::create_dir_all(tmp)?;
                wanted.map(|(jar, hash)| intact(&jar, hash)).transpose()
            })
            .await?;
        let configured = lock(&self.0.limits).isolation;
        let (worker, isolation) = self.confined(seat, &prepared, &home, &purpose, ctl).await?;
        let mut sources = Vec::new();
        if let Some(a) = artifact {
            let op = Op::Load {
                jar: a.jar.clone(),
                classes: a.classes.clone(),
                package: a.package.to_string(),
            };
            let (answer, _) = worker.call(&op, None, &ctl.cancel, LOAD).await?;
            sources = protocol::parse::<Loaded>(&answer)?.sources;
        }
        tracing::info!(
            package = seat.package,
            process = worker.id(),
            ?isolation,
            ms = timer.elapsed().as_millis() as u64,
            "extension process ready"
        );
        Ok(Live {
            worker,
            purpose,
            configured,
            isolation,
            sources,
            held: Mutex::new(Some((lease, jar))),
            _room: room,
            served: AtomicU64::new(0),
            used: Mutex::new(Instant::now()),
            trimmed: AtomicBool::new(false),
            ending: Mutex::default(),
            asked: Mutex::new(Instant::now()),
            vitals: Mutex::default(),
        })
    }

    /// Start a process with the strongest confinement that works on this computer.
    async fn confined(
        &self,
        seat: &Seat,
        prepared: &Arc<Prepared>,
        home: &Path,
        purpose: &Purpose,
        ctl: &Ctl,
    ) -> Result<(Worker, Isolation)> {
        let heap = lock(&self.0.limits).heap_mib;
        let asked = *lock(&self.0.isolation);
        let most = asked.min(purpose.most);
        let mut last = Error::new(ErrorKind::Worker, "no way to start a process");
        for isolation in os::levels(most) {
            let (pool, ready, place) = (self.0.clone(), prepared.clone(), home.to_owned());
            let package = seat.package.clone();
            let jar = purpose.artifact.as_ref().map(|a| a.jar.clone());
            let started = self
                .0
                .exec
                .disk(ctl, move || {
                    let container = container(&place);
                    if isolation == Isolation::Container {
                        ready.share()?;
                        if let Some(jar) = &jar {
                            os::show(jar, &container)?;
                        }
                    }
                    hand_over_once(&place, &container, isolation)?;
                    let env = ready.environment(&place)?;
                    let memory = u64::from(heap) * MIB + OUTSIDE_HEAP;
                    let readable = ready.places()?.into_iter().map(Path::to_owned);
                    let readable = readable.chain(jar.clone()).collect();
                    let fence = Spawn::fence(isolation, &place, readable, memory);
                    let setup = ready.setup(&place, heap, isolation, fence);
                    Worker::start(&package, &setup, |pipes| {
                        os::spawn(&Spawn {
                            program: &pool.config.program,
                            args: &pool.config.args,
                            env: &env,
                            folder: &place,
                            code: jar.as_deref(),
                            pipes,
                            isolation,
                            container: &container,
                            memory,
                            background: false,
                        })
                    })
                })
                .await;
            let alive = match started {
                Ok(worker) => worker.ping(START).await.map(|_| worker),
                Err(e) => Err(e),
            };
            match alive {
                Ok(worker) => {
                    if isolation < asked && most == asked {
                        *lock(&self.0.isolation) = isolation;
                    }
                    return Ok((worker, isolation));
                }
                // A slow start says nothing about whether the confinement works.
                Err(e) if e.is_cancelled() || e.kind() == ErrorKind::Timeout => return Err(e),
                Err(e) => {
                    tracing::warn!(?isolation, "extension process did not start: {e:#}");
                    last = e.with_kind(ErrorKind::Worker);
                }
            }
        }
        Err(last)
    }

    async fn prepared(&self) -> Result<Arc<Prepared>> {
        let mut prepared = self.0.prepared.lock().await;
        if let Some(ready) = &*prepared {
            return Ok(ready.clone());
        }
        let runtime = lock(&self.0.runtime)
            .clone()
            .or_kind(ErrorKind::Component, "the Java runtime is not installed")?;
        let cache = self.0.config.cache.clone();
        let made = self
            .0
            .exec
            .disk(&Ctl::new(Priority::Visible), move || {
                Prepared::new(&runtime, &cache)
            })
            .await?;
        let made = Arc::new(made);
        *prepared = Some(made.clone());
        *lock(&self.0.ready) = Some(made.clone());
        Ok(made)
    }

    /// Prepare the class archive in the background, the first time a worker was needed.
    fn archive_later(&self) {
        let Some(ready) = lock(&self.0.ready).clone() else {
            return;
        };
        if ready.is_archived() {
            return;
        }
        let Some(before) = ready.archiving.start() else {
            return;
        };
        let pool = self.clone();
        self.0.exec.spawn(async move {
            // The request that started all this comes first.
            tokio::select! {
                () = tokio::time::sleep(Duration::from_secs(2)) => {}
                () = pool.0.exec.stopping().cancelled() => return,
            }
            let config = pool.0.config.clone();
            let start = Instant::now();
            let ctl = Ctl::new(Priority::Background);
            let archive = ready.clone();
            let done = pool
                .0
                .exec
                .disk(&ctl, move || {
                    archive.archive_classes(&config.program, &config.args)
                })
                .await;
            match done {
                Ok(()) => tracing::info!(
                    ms = start.elapsed().as_millis() as u64,
                    "classes of the extension host prepared"
                ),
                Err(e) => {
                    ready.archiving.failed(before);
                    tracing::warn!("extension processes will start slowly: {e:#}");
                }
            }
        });
    }
    /// Wait until the classes are prepared; for the installer and for measurements.
    pub async fn archive_now(&self) -> Result<()> {
        let ready = self.prepared().await?;
        let config = self.0.config.clone();
        self.0
            .exec
            .disk(&Ctl::new(Priority::Background), move || {
                ready.archive_classes(&config.program, &config.args)
            })
            .await
    }

    /// How many processes may be alive.
    fn most(&self) -> usize {
        let fixed = lock(&self.0.limits).workers;
        if fixed > 0 {
            return fixed;
        }
        let taken = *lock(&self.0.alive.taken);
        let (all, free) = os::machine_memory();
        let spare = free.saturating_sub(all / 10) / WEIGHT;
        (taken + usize::try_from(spare).unwrap_or(usize::MAX)).clamp(2, 8)
    }
    fn reserve(&self, most: usize) -> Option<Room> {
        let mut taken = lock(&self.0.alive.taken);
        if *taken >= most {
            return None;
        }
        *taken += 1;
        Some(Room(self.0.alive.clone()))
    }
    async fn room(&self, ctl: &Ctl) -> Result<Room> {
        loop {
            let freed = self.0.alive.freed.notified();
            let idle = self.oldest_idle();
            // Someone who waits in front of the screen does not queue behind downloads.
            let extra = usize::from(idle.is_none() && ctl.priority() <= Priority::Adjacent);
            if let Some(room) = self.reserve(self.most() + extra) {
                return Ok(room);
            }
            if let Some(seat) = idle
                && self.end(&seat, "making room").await
            {
                continue;
            }
            tokio::select! {
                () = freed => {}
                () = tokio::time::sleep(TICK) => {}
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            }
        }
    }
    fn oldest_idle(&self) -> Option<Arc<Seat>> {
        self.seats()
            .into_iter()
            .filter(|s| s.queue.is_idle())
            .filter_map(|s| s.live().map(|l| (l.rested(), s)))
            .max_by_key(|(rested, _)| *rested)
            .map(|(_, s)| s)
    }
    /// End the worker of a package that has nothing to do.
    async fn end(&self, seat: &Seat, why: &str) -> bool {
        let Ok(_door) = seat.door.try_lock() else {
            return false;
        };
        if !seat.queue.is_idle() {
            return false;
        }
        let Some(live) = lock(&seat.live).take() else {
            return false;
        };
        tracing::debug!(package = seat.package, why, "extension process ends");
        live.close().await;
        true
    }

    /// All callers may retry a lost request, but only one counts the crash. A
    /// deliberate retirement must not restart a removed or replaced extension.
    fn crashed(&self, seat: &Seat, live: &Live) -> bool {
        {
            let mut ending = lock(&live.ending);
            match *ending {
                Some(Ending::Retired) => return false,
                Some(Ending::Crashed) => return true,
                None => *ending = Some(Ending::Crashed),
            }
        }
        Counter::WorkerCrash.add(1);
        let code = live.worker.exit_code();
        tracing::warn!(
            package = seat.package,
            ?code,
            "extension process ended by itself"
        );
        let mut record = lock(&seat.record);
        record.restarts += 1;
        // One that worked for a while gets a fresh chance.
        if live.worker.age() > Duration::from_secs(60) {
            record.streak = 0;
        }
        delay(&mut record);
        drop(record);
        // A broken pipe does not prove that the process has stopped writing.
        // In that case keep the lease until close or the last owner drops it.
        if code.is_some() {
            lock(&live.held).take();
        } else {
            live.worker.kill();
        }
        true
    }

    /// Start the workers of packages that will probably be asked soon, as long as there
    /// is room without ending others.
    pub fn warm(&self, at: &Artifact) {
        if self.0.exec.stopping().is_cancelled() || !self.is_available() {
            return;
        }
        let seat = self.seat(at.package.as_str());
        let Ok(door) = seat.door.clone().try_lock_owned() else {
            return;
        };
        if seat.live().is_some() {
            return;
        }
        // Decide the limit before locking the count: automatic sizing reads it too.
        // Reserve now so concurrent warm-ups never have to evict a real worker.
        let Some(room) = self.reserve(self.most()) else {
            return;
        };
        let (pool, purpose) = (self.clone(), at.into());
        self.0.exec.spawn(async move {
            let _door = door;
            let ctl =
                Ctl::new(Priority::Background).cancel_with(pool.0.exec.stopping().child_token());
            if let Err(e) = pool.replace(&seat, purpose, Some(room), &ctl).await {
                tracing::debug!(package = seat.package, "not warmed up: {e}");
            }
        });
    }

    /// End the worker of a package, letting current requests finish for a moment. When
    /// this returns its files are free: before an update, a removal or a backup.
    pub async fn retire(&self, package: &PackageName) {
        self.dismiss(&self.seat(package.as_str())).await;
    }
    async fn dismiss(&self, seat: &Seat) {
        let _door = seat.door.lock().await;
        self.dismiss_locked(seat).await;
    }
    async fn dismiss_locked(&self, seat: &Seat) {
        let live = lock(&seat.live).take();
        if let Some(live) = live {
            let start = Instant::now();
            // At shutdown Quit cancels outstanding requests and flushes preferences.
            while Arc::strong_count(&live) > 1
                && !self.0.exec.stopping().is_cancelled()
                && start.elapsed() < PATIENCE
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            live.close().await;
        }
    }
    async fn retire_all(&self) {
        let mut ending = tokio::task::JoinSet::new();
        for seat in self.seats() {
            let pool = self.clone();
            ending.spawn(async move { pool.dismiss(&seat).await });
        }
        ending.join_all().await;
    }
    /// Remove the preferences and the cookies of a package.
    pub async fn forget(&self, package: &PackageName) -> Result<()> {
        let seat = self.seat(package.as_str());
        let door = seat.door.clone().lock_owned().await;
        self.dismiss_locked(&seat).await;
        let home = self.home(package.as_str());
        if !home.try_exists()? {
            return Ok(());
        }
        // Another window may still be writing preferences here. Keep both locks
        // through removal, even if the caller leaves while the disk job runs.
        let lease = Lease::take(&home, self.0.exec.stopping(), START).await?;
        self.0
            .exec
            .disk(&Ctl::new(Priority::Background), move || {
                let _door = door;
                lease.exclude_waiters()?;
                os::unregister(&container(&home));
                match fs::remove_dir_all(&home) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                    _ => Ok(()),
                }
            })
            .await
    }
    /// Take back what containers left in Windows: an entry and an empty folder for each
    /// package. For removing the application; the next start makes them again.
    pub async fn forget_containers(&self) -> Result<()> {
        self.retire_all().await;
        if !cfg!(windows) {
            return Ok(());
        }
        let homes = self.0.config.homes.clone();
        self.0
            .exec
            .disk(&Ctl::new(Priority::Background), move || {
                for home in fs::read_dir(homes)? {
                    let note = home?.path().join(CONTAINED);
                    if let Ok(container) = fs::read_to_string(&note) {
                        os::unregister(&container);
                        fs::remove_file(note)?;
                    }
                }
                Ok(())
            })
            .await
    }
    /// Where the preferences and cookies of a package are.
    pub fn data_folder(&self, package: &PackageName) -> PathBuf {
        self.home(package.as_str())
    }

    async fn look_after(&self, stop: CancellationToken) {
        loop {
            let any = self.seats().iter().any(|s| s.live().is_some());
            tokio::select! {
                () = stop.cancelled() => break,
                () = self.0.awake.notified(), if !any => {}
                () = tokio::time::sleep(TICK), if any => {}
            }
            for seat in self.seats() {
                self.check(&seat).await;
            }
        }
        // A worker still starting holds its seat. The system ends it together with us.
        if tokio::time::timeout(FAREWELL, self.retire_all())
            .await
            .is_err()
        {
            tracing::debug!("an extension was still starting at the end");
        }
    }
    async fn check(&self, seat: &Arc<Seat>) {
        let Some(live) = seat.live() else { return };
        if live.worker.gone().is_cancelled() {
            self.crashed(seat, &live);
            let mut current = lock(&seat.live);
            if current.as_ref().is_some_and(|c| Arc::ptr_eq(c, &live)) {
                *current = None;
            }
            return;
        }
        let (running, waiting) = seat.queue.load();
        let limits = *lock(&self.0.limits);
        if running + waiting > 0 {
            if lock(&live.asked).elapsed() > HEARTBEAT {
                *lock(&live.asked) = Instant::now();
                self.listen(live);
            }
            return;
        }
        let rested = live.rested();
        let (all, free) = os::machine_memory();
        let why = if live.worker.spoiled() {
            "a class failed to set itself up"
        } else if live.served.load(Ordering::Relaxed) >= SERVICE_LIFE {
            "served long enough"
        } else if live.wanted_elsewhere() && rested > Duration::from_millis(250) {
            "another window needs the extension"
        } else if rested > limits.idle {
            "idle"
        } else if free < all / 16 && rested > Duration::from_secs(20) {
            "memory is short"
        } else if live.trimmed.load(Ordering::Relaxed)
            && live.worker.memory().1 > (u64::from(limits.heap_mib) * MIB + OUTSIDE_HEAP) / 4 * 3
        {
            "grew too large"
        } else {
            if rested > Duration::from_secs(15) && !live.trimmed.swap(true, Ordering::Relaxed) {
                let cancel = CancellationToken::new();
                let _ = live.worker.call(&Op::Trim, None, &cancel, HEARTBEAT).await;
            }
            return;
        };
        drop(live);
        self.end(seat, why).await;
    }
    /// Make sure a busy worker is still there. One that does not say so is ended, and
    /// its requests learn about it.
    fn listen(&self, live: Arc<Live>) {
        self.0.exec.spawn(async move {
            match live.worker.ping(HEARTBEAT * 2).await {
                Ok(vitals) if vitals.stuck < 4 => *lock(&live.vitals) = vitals,
                Ok(vitals) => {
                    tracing::warn!(stuck = vitals.stuck, "extension ignores cancelled requests");
                    live.worker.kill();
                }
                Err(e) if e.kind() == ErrorKind::Timeout => {
                    tracing::warn!("extension process does not answer");
                    live.worker.kill();
                }
                Err(_) => {}
            }
        });
    }

    pub fn status(&self) -> PoolStatus {
        let workers = self
            .seats()
            .iter()
            .filter_map(|seat| {
                let live = seat.live();
                let record = lock(&seat.record);
                let (running, waiting) = seat.queue.load();
                let gone = live
                    .as_ref()
                    .is_some_and(|l| l.worker.gone().is_cancelled());
                let state = match &live {
                    _ if record.starting => WorkerState::Starting,
                    Some(_) if gone => WorkerState::Crashed,
                    Some(_) if running > 0 => WorkerState::Busy,
                    Some(_) => WorkerState::Idle,
                    None if record.streak > 0 => WorkerState::Crashed,
                    None => return None,
                };
                let (working_set, private) =
                    live.as_ref().map(|l| l.worker.memory()).unwrap_or_default();
                Some(WorkerStatus {
                    process: live.as_ref().filter(|_| !gone).map(|l| l.worker.id()),
                    package: seat.package.clone(),
                    state,
                    isolation: live
                        .as_ref()
                        .map_or(*lock(&self.0.isolation), |l| l.isolation),
                    working_set,
                    private,
                    heap: live.as_ref().map_or(0, |l| lock(&l.vitals).used),
                    requests: record.requests,
                    running,
                    waiting,
                    last_ms: record.last_ms,
                    restarts: record.restarts,
                    uptime_seconds: live.as_ref().map_or(0, |l| l.worker.age().as_secs()),
                })
            })
            .collect();
        PoolStatus {
            available: self.is_available(),
            isolation: self.isolation(),
            archived: lock(&self.0.ready)
                .as_ref()
                .is_some_and(|p| p.is_archived()),
            most: self.most(),
            workers,
        }
    }
}

fn delay(record: &mut Record) {
    let wait = Duration::from_millis(200 << record.streak.min(8));
    record.streak += 1;
    record.not_before = Some(Instant::now() + wait);
}

/// A name for the container of a folder. Each package of each profile has its own.
fn container(home: &Path) -> String {
    let path = home.to_string_lossy().to_lowercase();
    format!("Sumiya.Extension.{}", &digest(path.as_bytes())[..32])
}
/// Changing an access list walks through everything below: not at every start.
fn hand_over_once(home: &Path, container: &str, isolation: Isolation) -> Result<()> {
    // Only Windows needs an access list. Elsewhere the worker could leave a link here.
    if !cfg!(windows) {
        return Ok(());
    }
    let note = home.join(match isolation {
        Isolation::Job => return Ok(()),
        Isolation::LowIntegrity => "access.low",
        Isolation::Container => CONTAINED,
    });
    if fs::read(&note).is_ok_and(|n| n == container.as_bytes()) {
        return Ok(());
    }
    os::hand_over(home, container, isolation)?;
    fs::write(note, container)?;
    Ok(())
}

/// Open a file so that nobody can change or delete it, where the system has such a thing.
fn unchangeable(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        const FILE_SHARE_READ: u32 = 1;
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, FILE_SHARE_READ);
    }
    Ok(options.open(path)?)
}
/// A file that has to be the same after somebody was near it.
#[cfg(not(target_os = "android"))]
struct Held {
    _file: File,
    path: PathBuf,
    /// Only where nothing keeps others from changing it.
    hash: Option<ContentHash>,
}
#[cfg(not(target_os = "android"))]
impl Held {
    fn new(path: &Path) -> Result<Self> {
        Ok(Self {
            _file: unchangeable(path)?,
            hash: if cfg!(windows) {
                None
            } else {
                Some(ContentHash::of(&fs::read(path)?))
            },
            path: path.to_owned(),
        })
    }
    fn check(&self) -> Result<()> {
        if let Some(hash) = self.hash {
            let now = ContentHash::of(&fs::read(&self.path)?);
            ensure!(
                now == hash,
                Integrity,
                "a package changed while it was verified"
            );
        }
        Ok(())
    }
}
/// Hold a JAR and check that it is still the one that was installed.
fn intact(jar: &Path, hash: ContentHash) -> Result<File> {
    let file = unchangeable(jar)?;
    let mut bytes = Vec::new();
    (&file).take(JAR_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > JAR_LIMIT || ContentHash::of(&bytes) != hash {
        return Err(
            Error::new(ErrorKind::Integrity, "the installed extension was altered")
                .key("error-extension-altered"),
        );
    }
    Ok(file)
}

struct Guard<F: FnMut()>(F);
impl<F: FnMut()> Drop for Guard<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}
fn scopeguard<F: FnMut()>(f: F) -> Guard<F> {
    Guard(f)
}
