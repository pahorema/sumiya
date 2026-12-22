//! Chapters on disk: one persistent queue, pages for the reader, storage, CBZ export.
//!
//! The database holds the queue, so it survives crashes and is shared by every window
//! and process. Pages travel one at a time and are kept as soon as they are whole;
//! an interrupted chapter goes on from where it stopped.
#![forbid(unsafe_code)]

mod auto;
mod check;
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
pub use storage::{ChapterHealth, MoveReport, SourceSpace, SpaceUsage, Step, TitleSpace};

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
    asked: Mutex<Option<Hold>>,
    hold: Mutex<Option<Hold>>,
    forced: AtomicBool,
    wake: Notify,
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
            forced: AtomicBool::new(false),
            wake: Notify::new(),
        }))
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
