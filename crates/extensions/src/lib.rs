//! Repositories, installed extensions, and the sources they offer.
//!
//! [`Extensions`] implements [`SourceGateway`](sumiya_core::SourceGateway): downloads,
//! library updates and search only see that. Everything about installing, choosing and
//! looking after extensions is on the type itself. Methods that are not `async` read or
//! write the database and block: call them through `Exec::disk`.
#![forbid(unsafe_code)]

mod gateway;
mod health;
mod install;
mod repos;
mod sources;
pub mod webview;

pub use ext_repo::http::Http;
pub use install::{Installed, Phase, Previous, Removal};
pub use repos::{Available, CatalogQuery, CatalogSource, ContentWarning, RepoPreview};
pub use sumiya_jvm::WebCookie;
pub use webview::WebTexts;

use ext_repo::Store;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::AtomicBool},
    time::Duration,
};
use sumiya_cache::RamCache;
use sumiya_core::{
    CancellationToken, ContentHash, Context, Ctl, ErrorKind, Event, Field, PackageName, Paths,
    Priority, Result, Settings, SourceDetails, SourceId, SourcePage, Timestamp,
};
use sumiya_database::Database;
use sumiya_exec::{Exec, Flights};
use sumiya_jvm::{Limits, Pool};

/// Answers of sources kept in memory, in bytes.
const ANSWERS: u64 = 12 << 20;
/// Catalogues older than this are asked for again in the background.
const CATALOG_AGE: Duration = Duration::from_secs(12 * 3600);

struct Inner {
    exec: Exec,
    db: Database,
    paths: Paths,
    pool: Pool,
    http: Http,
    /// The download queue can keep asking for pages while all other requests wait.
    downloads: AtomicBool,
    settings: Mutex<Settings>,
    /// Shown to the reader and waiting for their consent, by address.
    previews: Mutex<HashMap<String, Store>>,
    catalog: Mutex<Option<repos::Snapshot>>,
    /// Shared by requests, taken alone while a version replaces another.
    doors: Mutex<HashMap<PackageName, Arc<tokio::sync::RwLock<()>>>>,
    /// One installation at a time: they share the verifier and the disk.
    installing: tokio::sync::Mutex<()>,
    lists: Flights<gateway::Question, Arc<SourcePage>>,
    details: Flights<gateway::Question, Arc<SourceDetails>>,
    covers: Flights<(SourceId, u64, String), Arc<Vec<u8>>>,
    fields: Flights<(SourceId, u64), Arc<Vec<Field>>>,
    answers: RamCache<gateway::Question, gateway::Answer>,
    revisions: Mutex<Revisions>,
    health: health::Health,
    /// Versions whose sources have been compared with the database since the start.
    compared: Mutex<HashSet<ContentHash>>,
    browser: Mutex<Option<(PathBuf, Vec<OsString>)>>,
}

/// An answer that was already on its way when the reader refreshed a source must
/// neither be shared with a new request nor replace the new answer.
#[derive(Default)]
struct Revisions {
    latest: u64,
    all: u64,
    sources: HashMap<SourceId, u64>,
}
impl Revisions {
    fn of(&self, source: SourceId) -> u64 {
        self.sources.get(&source).copied().unwrap_or(self.all)
    }
}

/// Cheap to clone.
#[derive(Clone)]
pub struct Extensions(Arc<Inner>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Extensions {
    /// Blocking: reads the settings.
    pub fn new(
        exec: &Exec,
        db: &Database,
        paths: &Paths,
        pool: &Pool,
        http: &Http,
    ) -> Result<Self> {
        let settings = db.settings()?;
        let this = Self(Arc::new(Inner {
            exec: exec.clone(),
            db: db.clone(),
            paths: paths.clone(),
            pool: pool.clone(),
            http: http.clone(),
            downloads: AtomicBool::default(),
            settings: Mutex::default(),
            previews: Mutex::default(),
            catalog: Mutex::default(),
            doors: Mutex::default(),
            installing: tokio::sync::Mutex::default(),
            lists: exec.flights(),
            details: exec.flights(),
            covers: exec.flights(),
            fields: exec.flights(),
            answers: RamCache::new(ANSWERS),
            revisions: Mutex::default(),
            health: health::Health::default(),
            compared: Mutex::default(),
            browser: Mutex::default(),
        }));
        this.configure(&settings);
        this.adopt_catalogs()?;
        Ok(this)
    }

    /// Follow a change of the settings, here and in the pool and the client.
    pub fn configure(&self, settings: &Settings) {
        self.configure_downloads(settings, false);
    }

    /// `downloads` permits just the queue through an otherwise offline gateway.
    pub fn configure_downloads(&self, settings: &Settings, downloads: bool) {
        use std::sync::atomic::Ordering;
        if downloads {
            self.0.downloads.store(true, Ordering::Release);
        }
        self.0.http.configure(&settings.network);
        if !downloads {
            self.0.downloads.store(false, Ordering::Release);
        }
        self.0.pool.configure(Limits::from(&settings.network));
        *lock(&self.0.settings) = settings.clone();
    }
    pub fn pool(&self) -> &Pool {
        &self.0.pool
    }
    pub fn http(&self) -> &Http {
        &self.0.http
    }
    /// The program that shows the window of a manual check, in place of the usual one: see
    /// [`webview`].
    pub fn browser(&self, program: PathBuf, args: Vec<OsString>) {
        *lock(&self.0.browser) = Some((program, args));
    }

    /// Work that goes on for as long as the application runs: looking for new versions,
    /// installing them if the reader wants that, and having the source used last ready.
    pub fn start(&self) {
        let this = self.clone();
        self.0.exec.service("extensions", move |stop| async move {
            this.look_after(stop).await;
        });
    }
    async fn look_after(&self, stop: CancellationToken) {
        let mut ctl = Ctl::new(Priority::Background);
        ctl.cancel = stop.clone();
        let mut wait = Duration::from_secs(4);
        let mut first = true;
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(wait) => {}
            }
            wait = Duration::from_secs(1800);
            if first {
                first = false;
                wait = Duration::from_secs(60);
                self.warm_likely().await;
                continue;
            }
            let settings = lock(&self.0.settings).clone();
            if !settings.updates.extensions || settings.network.offline {
                continue;
            }
            if let Err(e) = self.update_automatically(&ctl).await
                && !e.is_cancelled()
            {
                tracing::warn!("extensions were not updated: {e:#}");
            }
        }
    }
    /// Start the extension read from most recently, if that was in the last few days.
    async fn warm_likely(&self) {
        let power = lock(&self.0.settings).power.clone();
        if power.always_save || !self.0.pool.is_available() {
            return;
        }
        let this = self.clone();
        let ctl = Ctl::new(Priority::Background);
        let likely = self.0.exec.disk(&ctl, move || this.last_used()).await;
        if let Ok(Some(at)) = likely {
            self.0.pool.warm(&at);
        }
    }

    async fn disk<T: Send + 'static>(
        &self,
        ctl: &Ctl,
        f: impl FnOnce(&Self) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let this = self.clone();
        self.0.exec.disk(ctl, move || f(&this)).await
    }
    fn door(&self, package: &PackageName) -> Arc<tokio::sync::RwLock<()>> {
        lock(&self.0.doors)
            .entry(package.clone())
            .or_default()
            .clone()
    }
    fn changed(&self) {
        self.0.exec.emit(Event::Extensions);
    }
    /// Forget what sources answered in the last minutes: the reader asks for news.
    pub fn forget_answers(&self, source: Option<SourceId>) {
        let mut revisions = lock(&self.0.revisions);
        revisions.latest += 1;
        let revision = revisions.latest;
        if let Some(source) = source {
            revisions.sources.insert(source, revision);
            self.0.answers.retain(|q, _| q.source != source);
        } else {
            revisions.all = revision;
            revisions.sources.clear();
            self.0.answers.clear();
        }
    }
}

fn old(at: Option<Timestamp>, age: Duration) -> bool {
    at.is_none_or(|t| Timestamp::now().since(t) > age.as_secs() as i64)
}
fn missing_source() -> sumiya_core::Error {
    sumiya_core::Error::new(ErrorKind::NotFound, "the source is not installed")
        .key("error-source-missing")
}
/// The name of a value in the settings table that belongs to one package.
fn note(kind: &str, package: &PackageName) -> String {
    format!("extension/{kind}/{package}")
}
fn number<T: TryFrom<i64>>(value: i64) -> Result<T>
where
    T::Error: std::error::Error + Send + Sync + 'static,
{
    T::try_from(value).or_kind(ErrorKind::Corrupt, "number out of range")
}

#[cfg(test)]
fn with_profile(test: impl FnOnce(&Extensions)) {
    use sumiya_exec::ExecConfig;
    use sumiya_jvm::PoolConfig;

    let dir = tempfile::tempdir().unwrap();
    let exec = Exec::new(ExecConfig {
        async_threads: 1,
        cpu_threads: 1,
        disk_threads: 1,
    })
    .unwrap();
    let paths = Paths::single(dir.path());
    std::fs::create_dir_all(paths.extensions()).unwrap();
    let db = Database::open(&paths.database()).unwrap();
    let config = PoolConfig {
        program: "none".into(),
        args: Vec::new(),
        homes: paths.jvm(),
        cache: paths.cache(),
        limits: Limits::default(),
    };
    let pool = Pool::new(&exec, None, config);
    let http = Http::new(&exec, &db).unwrap();
    let x = Extensions::new(&exec, &db, &paths, &pool, &http).unwrap();
    test(&x);
    assert!(exec.shutdown(Duration::from_secs(5)));
}
