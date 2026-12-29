//! Chapters on disk: one persistent queue, pages for the reader, storage, CBZ export.
//!
//! The database holds the queue, so it survives crashes and is shared by every window
//! and process. Pages travel one at a time and are kept as soon as they are whole;
//! an interrupted chapter goes on from where it stopped.
#![forbid(unsafe_code)]

mod auto;
mod check;
mod compress;
mod export;
mod fetch;
mod names;
mod progress;
mod queue;
mod scheduler;
mod storage;

pub use export::{Export, ExportReport, PageSupplier};
pub use fetch::{Lease, PageData};
pub use names::{NameParts, clean_component, expand};
pub use progress::{Hold, QueueProgress, Totals};
pub use queue::{Control, Pick, Place, Target};
pub use scheduler::PageProcessor;
pub use storage::{
    ChapterHealth, MoveReport, SourceSpace, SpaceUsage, Step, TitleSpace, Unavailable,
};

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::AtomicBool},
    time::Instant,
};
use sumiya_core::{
    CancellationToken, ChapterId, ContentHash, Ctl, PageId, Paths, Result, Settings, SourceGateway,
};
use sumiya_database::Database;
use sumiya_exec::{Exec, Flights};
use sumiya_reader::Shelf;
use tokio::sync::Notify;

/// Gives the settings in force right now.
pub type SettingsSource = Arc<dyn Fn() -> Arc<Settings> + Send + Sync>;

#[derive(Default)]
struct Pauses {
    reason: Option<Hold>,
    /// Shared page requests can also have a reader waiting for them.
    away: CancellationToken,
    /// Without a window only requests belonging to the queue may stay in flight.
    readers: CancellationToken,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Policy {
    #[default]
    Unchecked,
    Checked(Option<Hold>),
}

pub(crate) struct Inner {
    exec: Exec,
    db: Database,
    paths: Paths,
    gateway: Arc<dyn SourceGateway>,
    settings: SettingsSource,
    /// Chapters kept as CBZ or folders, open and ready for the next page.
    shelf: Shelf,
    flights: Flights<(ChapterId, u32), ()>,
    traffic: Mutex<fetch::TrafficMap>,
    /// Pages that arrived cut short, to recognise those published like that.
    suspects: Mutex<HashMap<PageId, ContentHash>>,
    live: Mutex<progress::Live>,
    bucket: Mutex<progress::Bucket>,
    jobs: Mutex<HashMap<ChapterId, CancellationToken>>,
    processor: Mutex<Option<Arc<dyn PageProcessor>>>,
    /// What the caller asked for, and what is in force.
    asked: Mutex<Pauses>,
    hold: Mutex<Policy>,
    /// Some providers answer queries even while uploads fail.
    blocked: Mutex<Option<(std::path::PathBuf, Instant)>>,
    forced: AtomicBool,
    started: AtomicBool,
    wake: Notify,
    retired: Notify,
}

/// Cheap to clone; every clone is the same service.
#[derive(Clone)]
pub struct Downloads(pub(crate) Arc<Inner>);

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Downloads {
    /// Nothing is downloaded until [`Downloads::start`]; reading pages works at once.
    pub fn new(
        exec: Exec,
        db: Database,
        paths: Paths,
        gateway: Arc<dyn SourceGateway>,
        settings: SettingsSource,
    ) -> Self {
        Self(Arc::new(Inner {
            flights: exec.flights(),
            exec,
            db,
            paths,
            gateway,
            settings,
            shelf: Shelf::new(None, 4),
            traffic: Mutex::default(),
            suspects: Mutex::default(),
            live: Mutex::default(),
            bucket: Mutex::new(progress::Bucket::new(Instant::now())),
            jobs: Mutex::default(),
            processor: Mutex::default(),
            asked: Mutex::default(),
            hold: Mutex::default(),
            blocked: Mutex::default(),
            forced: AtomicBool::new(false),
            started: AtomicBool::new(false),
            wake: Notify::new(),
            retired: Notify::new(),
        }))
    }

    /// A chapter left a destination which is no longer selected. The last one there
    /// may have been keeping the permission alive.
    pub async fn retired_folder(&self) {
        self.0.retired.notified().await;
    }

    pub(crate) async fn disk<T: Send + 'static>(
        &self,
        ctl: &Ctl,
        f: impl FnOnce(&Inner) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let inner = self.0.clone();
        self.0.exec.disk(ctl, move || f(&inner)).await
    }
}

#[cfg(test)]
struct TestProfile {
    downloads: Downloads,
    _dir: tempfile::TempDir,
}

#[cfg(test)]
impl TestProfile {
    /// An online chapter with one page already in the profile, no network available.
    fn new(outside: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::single(dir.path().join("profile"));
        let db = Database::open(&paths.database()).unwrap();
        db.write(|tx| {
            tx.execute_batch(
                "INSERT INTO manga(id,package,source,url,title) VALUES(1,'a',41,'a','A');
                 INSERT INTO chapter(id,manga,url,title,position,pages) VALUES(1,1,'b','B',0,1);",
            )?;
            Ok(())
        })
        .unwrap();
        let chapter = ChapterId(1);
        std::fs::create_dir_all(paths.chapter(chapter)).unwrap();
        image::RgbImage::new(16, 16)
            .save_with_format(paths.page(chapter, 0), image::ImageFormat::Png)
            .unwrap();
        let mut settings = Settings::default();
        settings.downloads.workers = 1;
        if outside {
            settings.downloads.folder = Some(dir.path().join("books"));
            settings.downloads.as_cbz = true;
            settings.downloads.name_pattern = "{chapter}".into();
        }
        let settings = Arc::new(settings);
        let exec = Exec::new(sumiya_exec::ExecConfig {
            async_threads: 2,
            cpu_threads: 1,
            disk_threads: 2,
        })
        .unwrap();
        let downloads = Downloads::new(
            exec,
            db,
            paths,
            Arc::new(sumiya_core::NoSources),
            Arc::new(move || settings.clone()),
        );
        fetch::account(&downloads.0, chapter).unwrap();
        Self {
            downloads,
            _dir: dir,
        }
    }
}

#[cfg(test)]
impl Drop for TestProfile {
    fn drop(&mut self) {
        self.downloads
            .0
            .exec
            .shutdown(std::time::Duration::from_secs(5));
    }
}
