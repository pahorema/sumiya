//! Titles, chapters, collections, search, history and statistics over the database.
//!
//! [`Library`] is cheap to clone. Its methods block on SQLite, so they run on
//! `Exec::disk`; the exceptions, safe to call from the interface, are
//! [`Library::progress`] and [`Library::track`], which only take note and write later.
//! Every command announces what it changed on the bus once the change is on disk.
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
pub use progress::Progress;
pub use releases::{CalendarDay, Prediction, ReleaseDay};
pub use rules::check_rule;
pub use search::{ChapterHit, MatchField, PageHit, SearchHint, SearchResults, TitleHit};
pub use sessions::{Activity, SessionRecord, SessionTracker};
pub use shelf::{Group, group};
pub use stats::{
    ActivityDay, Binge, Completion, Goal, GoalPeriod, GoalProgress, GoalUnit, Milestone,
    MilestoneKind, Share, Sitting, Span, Statistics, StatsRange, Streaks, TitleTime, Totals,
    WorkTime, YearReview,
};
pub use suggest::Suggestion;
pub use titles::DetailsChange;
pub use update::{DueTitle, NewChapters, UpdatePace, UpdateReport, UpdateScope};
pub use works::{DuplicateGroup, DuplicateReason, Migration};
pub use zone::Zone;

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicI64},
    },
};
use sumiya_core::{ChapterId, Event, MangaId, Paths, Result, Settings, Timestamp};
use sumiya_database::{Connection, Database, Transaction};
use sumiya_exec::{Exec, Subscription};

/// The library of one profile.
#[derive(Clone)]
pub struct Library(Arc<Inner>);

struct Inner {
    db: Database,
    exec: Exec,
    paths: Paths,
    policy: Mutex<PolicyCache>,
    /// Positions not written yet.
    pending: Mutex<HashMap<ChapterId, progress::Pending>>,
    /// Held while positions are being written, so nobody reads just before they land.
    settling: Mutex<()>,
    /// A write of the pending positions is on its way.
    scheduled: AtomicBool,
    tracker: Mutex<SessionTracker>,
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
    events: Subscription,
    known: Option<Policy>,
}

impl PolicyCache {
    fn refresh(&mut self) {
        // A full mailbox folds into `Library`, and may have swallowed `Settings`.
        let stale = |e: &Event| matches!(e, Event::Settings | Event::Library);
        if self.events.drain().iter().any(stale) {
            self.known = None;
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
                events,
                known: None,
            }),
            pending: Mutex::default(),
            settling: Mutex::default(),
            scheduled: AtomicBool::new(false),
            tracker: Mutex::default(),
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

    /// Settings are read again after anyone announces that they changed.
    fn policy(&self) -> Policy {
        let mut cache = lock(&self.0.policy);
        cache.refresh();
        if let Some(policy) = cache.known {
            return policy;
        }
        match self.0.db.settings() {
            Ok(settings) => *cache.known.insert(Policy::from(&settings)),
            Err(e) => {
                // Not knowing whether it is allowed, remember nothing.
                tracing::warn!("reading settings: {e:#}");
                Policy {
                    incognito: true,
                    statistics: false,
                    search_history: false,
                    auto_state: false,
                }
            }
        }
    }

    /// The same without touching the disk: nothing while the answer is not known.
    fn policy_now(&self) -> Option<Policy> {
        let mut cache = self.0.policy.try_lock().ok()?;
        cache.refresh();
        cache.known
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
