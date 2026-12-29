//! The application services shared by the interface and the command line.
#![forbid(unsafe_code)]

mod account;
#[cfg(target_os = "android")]
mod activity;
mod bulk;
mod chapters;
mod conditions;
mod covers;
mod data;
mod enhance;
pub mod feed;
pub mod lists;
mod local;
mod notifications;
pub mod online;
mod palette;
mod pictures;
mod presets;
pub mod reading;
mod report;
mod space;
pub mod statistics;
mod status;
mod tasks;
#[cfg(test)]
mod testing;
pub mod text;
mod trackers;
mod updates;
mod upkeep;
mod version;

pub use bulk::{Change, Undo};
pub use chapters::OpenChapter;
pub use conditions::Conditions;
pub use enhance::{EnhancementPause, Enlarged};
pub use local::FolderScan;
pub use pictures::Backdrop;
pub use report::LogLine;
pub use space::{CacheKind, CacheUse, Compressed, Damaged, Finished, SavedCheck};
pub use status::Status;
pub use sumiya_ai::Language;
pub use sumiya_components::{PartState, PartStatus};
pub use sumiya_database::Health;
pub use sumiya_library::Opened;
pub use sumiya_sync::{
    AutomaticBackup, BackupContents, BackupOptions, Choice, LogEntry, MihonContents, Profile,
    Profiles, Rule, SyncStatus,
};
pub use tasks::{Task, TaskKind};
pub use trackers::Unsent;
pub use version::{RELEASES, Update, swap_pending};

use chapters::{Pages, scopes};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, RwLock},
    time::Duration,
};
use sumiya_cache::{Budgets, DiskCache, MachineMemory};
use sumiya_core::{Ctl, Event, MangaSummary, Paths, Priority, Result, Settings, SourceGateway};
use sumiya_database::Database;
use sumiya_downloads::Downloads;
use sumiya_exec::{Exec, ExecConfig};
use sumiya_library::Library;
use sumiya_reader::Shelf;
use sumiya_sync::{Backups, SyncService};
use sumiya_tracking::{Presence, Tracking};

#[derive(Clone)]
pub struct App(Arc<Inner>);

type SharedSettings = Arc<RwLock<CurrentSettings>>;

struct CurrentSettings {
    now: Arc<Settings>,
    /// Changes for this run alone never go here.
    pending: Option<Arc<Settings>>,
    /// Automatic work sees offline mode whenever the window is gone.
    away: Option<Arc<Settings>>,
    /// Only the download queue can keep using the real settings out of sight.
    foreground: bool,
}

impl CurrentSettings {
    fn services(&self) -> &Arc<Settings> {
        self.away.as_ref().unwrap_or(&self.now)
    }

    fn downloads(&self) -> &Arc<Settings> {
        if self.foreground {
            &self.now
        } else {
            self.services()
        }
    }

    fn set_away(&mut self, away: bool) {
        self.away = away.then(|| {
            let mut quiet = Settings::clone(&self.now);
            quiet.network.offline = true;
            quiet.power.always_save = true;
            Arc::new(quiet)
        });
    }

    fn replace(&mut self, next: Settings) -> Arc<Settings> {
        let before = std::mem::replace(&mut self.now, Arc::new(next));
        if self.away.is_some() {
            self.set_away(true);
        }
        before
    }
}

struct Inner {
    exec: Exec,
    db: Database,
    paths: Paths,
    settings: SharedSettings,
    /// The reader plans on the window thread. Never enumerate adapters or displays there.
    memory: Mutex<MachineMemory>,
    /// The last settings read or written, in the same turn as the disk access.
    saving: Mutex<Arc<Settings>>,
    preferences: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    library: Library,
    downloads: Downloads,
    tracking: Tracking,
    tracker_events: std::sync::OnceLock<sumiya_exec::Subscription>,
    presence: Presence,
    readers: Mutex<account::Readers>,
    gateway: Arc<dyn SourceGateway>,
    online: online::Online,
    /// Empty until discovery; `None` inside means there is no usable card.
    gpu: std::sync::OnceLock<Option<enhance::Gpu>>,
    #[cfg(any(target_os = "android", test))]
    discovery: enhance::Discovery,
    text: Arc<text::TextState>,
    backups: Backups,
    sync: SyncService,
    profiles: Profiles,
    updates: version::Updates,
    pages: Pages,
    covers: DiskCache,
    /// Pages made better on the graphics card.
    results: DiskCache,
    status: Mutex<Status>,
    notifications: std::sync::OnceLock<notifications::Following>,
    /// The list of followed folders changed.
    folders: tokio::sync::Notify,
    scanning: local::Turn,
    conditions: Mutex<conditions::Machine>,
    /// Settings or conditions changed: jobs that wait look again.
    changed: tokio::sync::Notify,
    /// Stops the library update that is running.
    updating: Mutex<Option<sumiya_core::CancellationToken>>,
    tasks: tasks::Tasks,
}

/// What a worker process does: the application starts itself again with `--jvm` first.
pub fn jvm_worker() -> Result<()> {
    sumiya_jvm::worker_main()
}

/// Decode a picture with the default options.
pub fn decode_picture(bytes: &[u8]) -> Result<sumiya_core::Picture> {
    sumiya_reader::decode(bytes, &sumiya_reader::DecodeOptions::default())
}

/// The files of the profile in use below a folder of data.
pub fn profile(base: PathBuf) -> Result<Paths> {
    // What somebody reads, and the cookies of their sites, are for them alone. On Windows
    // the folder of the account already is.
    #[cfg(unix)]
    if !base.exists() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&base)?;
    }
    let profiles = Profiles::new(&base);
    profiles.paths(&profiles.current()?)
}
/// The program with a window, beside whichever one is running: what the system has to start
/// for a file or a link. Never the path of the running file itself, which on Linux follows a
/// file that an update has put aside.
pub fn program() -> Result<PathBuf> {
    let name = format!("sumiya{}", std::env::consts::EXE_SUFFIX);
    Ok(std::env::current_exe()?.with_file_name(name))
}
/// Where the profile is. `MANGA_DATA` wins, then a `portable.flag` beside the
/// executable, then the folder of the account.
pub fn locate() -> Result<PathBuf> {
    if let Some(chosen) = std::env::var_os("MANGA_DATA") {
        return Ok(std::path::absolute(chosen)?);
    }
    #[cfg(target_os = "android")]
    return sumiya_platform::activity::files_folder();
    #[cfg(not(target_os = "android"))]
    on_disk()
}
#[cfg(not(target_os = "android"))]
fn on_disk() -> Result<PathBuf> {
    use sumiya_core::{Context, ErrorKind};
    let flag = std::env::current_exe()?.with_file_name("portable.flag");
    if flag.is_file() {
        return Ok(flag.with_file_name("data"));
    }
    if cfg!(windows) {
        let local =
            std::env::var_os("LOCALAPPDATA").or_kind(ErrorKind::NotFound, "LOCALAPPDATA")?;
        return Ok(PathBuf::from(local).join("MangaReader"));
    }
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let data = match data.filter(|folder| folder.is_absolute()) {
        Some(data) => data,
        None => std::env::home_dir()
            .or_kind(ErrorKind::NotFound, "HOME")?
            .join(".local/share"),
    };
    Ok(data.join("sumiya"))
}

fn machine_memory() -> MachineMemory {
    if cfg!(target_os = "android") {
        // The card shares RAM. Asking for adapters now would race the first surface.
        let (ram_total, ram_free) = sumiya_platform::system_memory().unwrap_or_default();
        MachineMemory {
            ram_total,
            ram_free,
            ..Default::default()
        }
    } else {
        sumiya_platform::memory().unwrap_or_default()
    }
}

fn read(settings: &SharedSettings) -> Arc<Settings> {
    settings
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .services()
        .clone()
}

impl App {
    /// Everything, with the work that goes on in the background.
    pub fn open(paths: Paths) -> Result<Self> {
        let app = Self::open_quietly(paths)?;
        app.start();
        Ok(app)
    }
    /// Start background services once the profile has been accepted.
    pub fn start(&self) {
        self.watch_status();
        self.watch_conditions();
        self.watch_folders();
        self.follow_reading();
        self.follow_changes();
        self.follow_sync();
        #[cfg(target_os = "android")]
        self.follow_activity();
        self.follow_downloads();
        self.tracking().start();
        self.start_enhancement();
        self.downloads().start();
        self.start_upkeep();
        self.start_online();
        self.text().start();
        self.sync().start();
    }
    /// Only what is asked for happens. For the command line.
    pub fn open_quietly(paths: Paths) -> Result<Self> {
        let db = Database::open(&paths.database())?;
        let settings = Arc::new(db.settings()?);
        sumiya_i18n::set_language(&settings.language);
        let memory = machine_memory();
        let budgets = Budgets::new(&settings.cache, memory);
        let settings = Arc::new(RwLock::new(CurrentSettings {
            now: settings,
            pending: None,
            away: None,
            foreground: false,
        }));
        let exec = Exec::new(ExecConfig::default())?;
        let library = Library::new(db.clone(), exec.clone(), paths.clone());
        library.apply_settings(&read(&settings));
        let source = settings.clone();
        let current: Arc<dyn Fn() -> Arc<Settings> + Send + Sync> = Arc::new(move || read(&source));
        let anilist = Arc::new(Mutex::new(None));
        let online = online::Online::open(&exec, &db, &paths, &library, &current, &anilist)?;
        let gateway = online.gateway();
        let chosen = read(&settings)
            .cache
            .folder
            .as_ref()
            .map(|f| f.join("Sumiya"));
        let results = DiskCache::new(
            db.clone(),
            "results",
            chosen.unwrap_or_else(|| paths.upscaled()),
            "png",
            budgets.results,
        )
        .recognize(|key| {
            key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
        let locate = {
            let components = online.components().clone();
            Arc::new(move |id: &str| components.location(id))
        };
        let ai = sumiya_ai::Ai::new(
            exec.clone(),
            db.clone(),
            &paths,
            None,
            current.clone(),
            locate,
        );
        let app = Self(Arc::new(Inner {
            library,
            gpu: std::sync::OnceLock::new(),
            #[cfg(any(target_os = "android", test))]
            discovery: enhance::Discovery::default(),
            results,
            text: Arc::new(text::TextState::new(ai)),
            backups: Backups::new(
                exec.clone(),
                db.clone(),
                paths.clone(),
                current.clone(),
                sumiya_platform::installation(),
            ),
            sync: SyncService::new(
                exec.clone(),
                db.clone(),
                Arc::new(sumiya_platform::Vault),
                current.clone(),
            ),
            profiles: Profiles::new(paths.base()),
            updates: version::Updates::default(),
            downloads: Downloads::new(exec.clone(), db.clone(), paths.clone(), gateway.clone(), {
                let source = settings.clone();
                Arc::new(move || {
                    source
                        .read()
                        .unwrap_or_else(PoisonError::into_inner)
                        .downloads()
                        .clone()
                })
            }),
            tracking: Tracking::new(
                exec.clone(),
                db.clone(),
                Arc::new(sumiya_platform::Vault),
                current.clone(),
                anilist,
            )?,
            tracker_events: std::sync::OnceLock::new(),
            presence: Presence::start(&exec, current),
            readers: Mutex::default(),
            gateway,
            online,
            pages: Pages::new(Shelf::new(Some(db.clone()), 6)),
            covers: DiskCache::new(db.clone(), "covers", paths.covers(), "img", budgets.covers),
            status: Mutex::default(),
            notifications: std::sync::OnceLock::new(),
            folders: tokio::sync::Notify::new(),
            scanning: local::Turn::default(),
            conditions: Mutex::default(),
            changed: tokio::sync::Notify::new(),
            updating: Mutex::default(),
            tasks: tasks::Tasks::default(),
            exec,
            db,
            paths,
            saving: Mutex::new(read(&settings)),
            preferences: Mutex::default(),
            settings,
            memory: Mutex::new(memory),
        }));
        if !cfg!(target_os = "android") {
            app.discover_gpu();
        }
        Ok(app)
    }

    pub fn exec(&self) -> &Exec {
        &self.0.exec
    }
    pub fn database(&self) -> &Database {
        &self.0.db
    }
    pub fn paths(&self) -> &Paths {
        &self.0.paths
    }
    pub fn library(&self) -> &Library {
        &self.0.library
    }
    pub fn downloads(&self) -> &Downloads {
        &self.0.downloads
    }
    pub(crate) fn tasks_now(&self) -> &tasks::Tasks {
        &self.0.tasks
    }
    pub fn gateway(&self) -> &Arc<dyn SourceGateway> {
        &self.0.gateway
    }

    /// Ask the library something, on a thread that may wait for the disk.
    pub async fn query<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Library) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.query_with(&Ctl::new(Priority::Visible), f).await
    }
    pub async fn query_with<T: Send + 'static>(
        &self,
        ctl: &Ctl,
        f: impl FnOnce(&Library) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let library = self.0.library.clone();
        self.0.exec.disk(ctl, move || f(&library)).await
    }

    pub fn settings(&self) -> Arc<Settings> {
        self.0
            .settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .now
            .clone()
    }

    fn configure_extensions(&self) {
        let settings = self
            .0
            .settings
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        self.extensions().configure_downloads(
            settings.services(),
            settings.away.is_some() && !settings.downloads().network.offline,
        );
    }
    /// Change the settings. They apply at once and are saved in the background.
    pub fn change_settings(&self, edit: impl FnOnce(&mut Settings)) {
        let changed = self.apply_settings(true, |current| {
            let mut next = Settings::clone(current);
            edit(&mut next);
            Some(next.checked())
        });
        if changed.is_some() {
            self.schedule_settings_save();
        }
    }

    fn schedule_settings_save(&self) {
        let app = self.clone();
        let exec = self.exec().clone();
        self.exec().vital(async move {
            let saved = exec
                .disk(&Ctl::new(Priority::Visible), move || {
                    let mut saved = app.0.saving.lock().unwrap_or_else(PoisonError::into_inner);
                    app.save_settings(&mut saved)
                })
                .await;
            if let Err(e) = saved {
                tracing::error!("saving settings: {e:#}");
            }
        });
    }

    fn apply_settings(
        &self,
        save: bool,
        change: impl FnOnce(&Arc<Settings>) -> Option<Settings>,
    ) -> Option<Arc<Settings>> {
        let (before, after) = {
            let mut guard = self
                .0
                .settings
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            let next = change(&guard.now)?;
            if next == *guard.now {
                return None;
            }
            if next.language != guard.now.language {
                sumiya_i18n::set_language(&next.language);
            }
            self.library().apply_settings(&next);
            let before = guard.replace(next);
            if save {
                guard.pending = Some(guard.now.clone());
            }
            (before, guard.now.clone())
        };
        if before.cache != after.cache {
            let limits = self.budgets();
            self.0.covers.set_limit(limits.covers);
            self.0.results.set_limit(limits.results);
        }
        self.configure_extensions();
        self.folders_follow(&before, &after);
        self.upkeep_follows(&before, &after);
        self.conditions_changed();
        self.exec().emit(Event::Settings);
        Some(after)
    }

    fn pending_settings(&self) -> Option<Arc<Settings>> {
        self.0
            .settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .pending
            .clone()
    }

    fn save_settings(&self, saved: &mut Arc<Settings>) -> Result<()> {
        let Some(current) = self.pending_settings() else {
            return Ok(());
        };
        let before = serde_json::to_value(&**saved)?;
        let mut next = serde_json::to_value(&*current)?;
        let mut received = None;
        self.database()
            .change_setting("settings", |row: &mut serde_json::Value| {
                // Sync writes one section at a time. Keep any that arrived while
                // this edit waited, unless the reader changed them here.
                if *row != before
                    && let Some(remote) = row.as_object_mut()
                    && let Some(local) = next.as_object_mut()
                {
                    for (key, value) in local {
                        if before[key] == *value
                            && let Some(incoming) = remote.remove(key)
                        {
                            *value = incoming;
                        }
                    }
                    received = Some(Settings::from_saved(&next));
                }
                *row = next;
                true
            })?;
        *saved = current;
        {
            let mut state = self
                .0
                .settings
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            if state
                .pending
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(p, saved))
            {
                state.pending = None;
            }
        }
        if let Some(fresh) = received {
            self.receive_settings(saved, fresh);
        }
        Ok(())
    }
    /// Change the settings for this run only.
    pub fn change_settings_here(&self, edit: impl FnOnce(&mut Settings)) {
        let mut guard = self
            .0
            .settings
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let mut next = Settings::clone(&guard.now);
        edit(&mut next);
        let next = next.checked();
        self.library().apply_settings(&next);
        guard.replace(next);
    }

    /// The settings in the database changed under us: a backup, or another computer.
    pub(crate) async fn reload_settings(&self) -> Result<()> {
        let app = self.clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                let mut saved = app.0.saving.lock().unwrap_or_else(PoisonError::into_inner);
                app.save_settings(&mut saved)?;
                app.receive_settings(&mut saved, app.database().settings()?);
                Ok(())
            })
            .await
    }

    fn receive_settings(&self, saved: &mut Arc<Settings>, fresh: Settings) {
        // If a local edit is pending, its save will pick up the incoming sections.
        if **saved != fresh
            && let Some(after) = self.apply_settings(false, |current| {
                Arc::ptr_eq(current, saved).then_some(fresh)
            })
        {
            *saved = after;
        }
    }

    /// Room for each cache, from the settings and from this machine.
    pub fn budgets(&self) -> Budgets {
        let memory = *self.0.memory.lock().unwrap_or_else(PoisonError::into_inner);
        Budgets::new(&self.settings().cache, memory)
    }
    fn update_ram(&self, total: u64, free: u64) {
        let settings = self.settings();
        let mut memory = self.0.memory.lock().unwrap_or_else(PoisonError::into_inner);
        let before = Budgets::new(&settings.cache, *memory);
        let recovered = cfg!(target_os = "android") && free > memory.ram_free;
        (memory.ram_total, memory.ram_free) = (total, free);
        let after = Budgets::new(&settings.cache, *memory);
        drop(memory);
        if recovered || after.ram != before.ram {
            self.exec().emit(Event::Memory);
        }
    }
    /// The system is short of memory. Half of what is left now is all the pages may count on:
    /// the regular look at the machine gives the rest back when things are better.
    #[cfg(target_os = "android")]
    pub fn spare_memory(&self) {
        self.spare_graphics_memory();
        let app = self.clone();
        self.exec().spawn(async move {
            let ctl = Ctl::new(Priority::Visible);
            let db = app.database().clone();
            let seen = app
                .exec()
                .disk(&ctl, move || {
                    db.release_readers();
                    sumiya_platform::system_memory()
                })
                .await;
            if let Ok((total, free)) = seen {
                app.update_ram(total, free / 2);
            }
        });
    }
    /// Titles for the palette: what was read last, or what matches the text.
    pub async fn quick_titles(&self, text: String, limit: usize) -> Result<Vec<MangaSummary>> {
        self.query(move |library| {
            if text.is_empty() {
                let recent = library.continue_reading(limit)?;
                return Ok(recent.into_iter().map(|(title, _)| title).collect());
            }
            let found = library.search(&text, limit)?;
            Ok(found.titles.into_iter().map(|hit| hit.title).collect())
        })
        .await
    }
    /// Close everything in order. Returns whether nothing had to be cut short.
    pub fn shutdown(&self) -> bool {
        if self.pending_settings().is_some() {
            self.schedule_settings_save();
        }
        self.library().end_session();
        if let Err(e) = self.library().flush_progress() {
            tracing::error!("saving the last position: {e:#}");
        }
        self.clear_on_exit();
        self.0.exec.shutdown(Duration::from_secs(8))
    }
    /// After [`shutdown`](Self::shutdown): the graphics card is let go of. Compiling a
    /// network takes half a minute at worst, and the result is worth keeping.
    pub fn leave_card(&self) -> bool {
        self.gpu()
            .is_none_or(|g| g.engine.close(Duration::from_secs(40)))
    }
}
