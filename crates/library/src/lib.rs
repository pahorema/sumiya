//! Titles, chapters, collections, search, history and statistics over the database.
//!
//! [`Library`] is cheap to clone. Its methods block on SQLite, so they run on
//! `Exec::disk`; the exceptions, safe to call from the interface, are
//! [`Library::progress`] and [`Library::track`], which only take note and write later.
//! Commands that announce changes on the bus do so after the write succeeds.
#![forbid(unsafe_code)]

mod chapters;
mod edit;
mod facets;
#[cfg(feature = "fixture")]
pub mod fixture;
mod folders;
mod history;
mod marks;
mod progress;
mod releases;
mod row;
mod rules;
mod search;
mod sessions;
mod shelf;
mod shelves;
mod stats;
mod suggest;
mod titles;
mod update;
mod works;
mod zone;

pub use chapters::{Mark, Resume};
pub use edit::{FieldEdit, MangaField};
pub use facets::{Facet, Facets};
pub use folders::{Import, KnownFile, LocalBook, LocalInfo, Opened, Root, SCAN_BATCH};
pub use history::HistoryDay;
pub use marks::{MarkKey, RemovedMark};
pub use progress::Progress;
pub use releases::{CalendarDay, Prediction, ReleaseDay};
pub use search::{ChapterHit, MatchField, PageHit, SearchHint, SearchResults, TitleHit};
pub use sessions::{Activity, SessionRecord, SessionTracker};
pub use shelf::{Group, group};
pub use stats::{
    ActivityDay, Binge, Completion, Goal, GoalPeriod, GoalProgress, GoalUnit, Milestone,
    MilestoneKind, Share, Span, Statistics, StatsRange, Streaks, TitleTime, Totals, WorkTime,
};
pub use suggest::Suggestion;
pub use titles::DetailsChange;
pub use update::{DueTitle, NewChapters, UpdatePace, UpdateReport, UpdateScope};
pub use works::{DuplicateGroup, DuplicateReason, Migration};
pub use zone::Zone;

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, AtomicI64},
    },
};
use sumiya_core::{ChapterId, Event, MangaId, Paths, Result, Settings, Timestamp};
use sumiya_database::{Connection, Database, Transaction};
use sumiya_exec::{Exec, Subscription};

/// Pause before writing a failed batch again.
const RETRY: std::time::Duration = std::time::Duration::from_secs(2);

/// The library of one profile.
#[derive(Clone)]
pub struct Library(Arc<Inner>);

struct Inner {
    db: Database,
    exec: Exec,
    paths: Paths,
    policy: Mutex<PolicyCache>,
    /// Open title pages, including those in the history of a tab.
    visits: Mutex<BTreeMap<MangaId, Weak<MangaId>>>,
    /// Positions not written yet.
    pending: Mutex<BTreeMap<(u64, ChapterId), progress::Pending>>,
    /// Orders background writes with fresh reads and erasing statistics.
    settling: Mutex<()>,
    /// A write of the pending positions is on its way.
    scheduled: AtomicBool,
    sessions: Mutex<sessions::Sessions>,
    /// The settings are being read again.
    warming: AtomicBool,
    updating: AtomicBool,
    /// Decides the order of titles sorted at random, until the next shuffle.
    seed: AtomicI64,
}

/// The settings that decide what may be remembered.
#[derive(Clone, Copy, Debug)]
struct Policy {
    incognito: bool,
    statistics: bool,
    search_history: bool,
    auto_state: bool,
}
impl From<&Settings> for Policy {
    fn from(s: &Settings) -> Self {
        Self {
            incognito: s.privacy.incognito,
            statistics: s.privacy.statistics,
            search_history: s.privacy.search_history,
            auto_state: s.library.auto_state,
        }
    }
}
struct PolicyCache {
    /// Standalone users follow the database. The application supplies live settings
    /// instead: its settings reach the disk asynchronously.
    events: Option<Subscription>,
    known: Option<Policy>,
    revision: u64,
}

impl PolicyCache {
    fn refresh(&mut self) {
        // A full mailbox folds into `Library`, and may have swallowed `Settings`.
        let stale = |e: &Event| matches!(e, Event::Settings | Event::Library);
        if self
            .events
            .as_ref()
            .is_some_and(|events| events.drain().iter().any(stale))
        {
            self.known = None;
            self.revision += 1;
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Library {
    pub fn new(db: Database, exec: Exec, paths: Paths) -> Self {
        let events = exec.bus().subscribe(None);
        Self(Arc::new(Inner {
            db,
            exec,
            paths,
            policy: Mutex::new(PolicyCache {
                events: Some(events),
                known: None,
                revision: 0,
            }),
            visits: Mutex::default(),
            pending: Mutex::default(),
            settling: Mutex::default(),
            scheduled: AtomicBool::new(false),
            sessions: Mutex::default(),
            warming: AtomicBool::new(false),
            updating: AtomicBool::new(false),
            seed: AtomicI64::new(Timestamp::now().get()),
        }))
    }
    pub fn database(&self) -> &Database {
        &self.0.db
    }
    pub fn exec(&self) -> &Exec {
        &self.0.exec
    }
    pub fn paths(&self) -> &Paths {
        &self.0.paths
    }

    fn policy(&self) -> Policy {
        self.read_policy().0
    }

    fn read_policy(&self) -> (Policy, u64) {
        loop {
            let (known, revision) = self.policy_now();
            if let Some(policy) = known {
                return (policy, revision);
            }
            // Never make a page turn wait for the disk.
            let settings = self.0.db.settings();
            let mut cache = lock(&self.0.policy);
            cache.refresh();
            if cache.revision != revision {
                continue;
            }
            match settings {
                Ok(settings) => return (*cache.known.insert(Policy::from(&settings)), revision),
                Err(e) => {
                    // Not knowing whether it is allowed, remember nothing.
                    tracing::warn!("reading settings: {e:#}");
                    return (
                        Policy {
                            incognito: true,
                            statistics: false,
                            search_history: false,
                            auto_state: false,
                        },
                        revision,
                    );
                }
            }
        }
    }

    /// The same without touching the disk: nothing while the answer is not known.
    fn policy_now(&self) -> (Option<Policy>, u64) {
        let mut cache = lock(&self.0.policy);
        cache.refresh();
        (cache.known, cache.revision)
    }

    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.0.db.read(f)
    }
    /// Read after the positions waiting to be written have been written.
    fn fresh<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        if let Err(e) = self.flush_progress() {
            tracing::warn!("saving positions: {e:#}");
        }
        self.0.db.read(f)
    }
    fn write<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        self.0.db.write(f)
    }
    fn emit(&self, event: Event) {
        self.0.exec.emit(event);
    }
    fn changed(&self, ids: Vec<MangaId>) {
        if !ids.is_empty() {
            self.emit(Event::Manga(ids));
        }
    }
}

#[cfg(test)]
mod testing;
