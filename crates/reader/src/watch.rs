//! Noticing that something changed in the reader's folders.
use crate::{
    book::{is_archive_name, is_junk_path},
    image::is_page_name,
    source::lock,
};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use sumiya_core::{Error, ErrorKind, Result};

/// What changed since the last time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderChange {
    /// Files and folders created, changed, moved or removed.
    pub paths: Vec<PathBuf>,
    /// The system lost track: only a scan of everything tells what happened.
    pub lost_track: bool,
}

#[derive(Default)]
struct State {
    paths: BTreeSet<PathBuf>,
    lost_track: bool,
    first: Option<Instant>,
    last: Option<Instant>,
    closed: bool,
}
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

/// Beyond this many paths a scan is quicker than following each one.
const MANY: usize = 2000;

/// Watches as long as it lives.
pub struct FolderWatch {
    // Dropped before the thread is asked to end, so nothing more arrives.
    watcher: Option<RecommendedWatcher>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    unwatched: Vec<(PathBuf, Error)>,
}
impl FolderWatch {
    /// Folders that cannot be watched, because they do not answer now or because their
    /// file system says nothing: only a scan finds what changes there.
    pub fn unwatched(&self) -> &[(PathBuf, Error)] {
        &self.unwatched
    }
}
impl Drop for FolderWatch {
    fn drop(&mut self) {
        self.watcher = None;
        lock(&self.shared.state).closed = true;
        self.shared.changed.notify_all();
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != std::thread::current().id()
        {
            let _ = thread.join();
        }
    }
}

fn interesting(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if is_junk_path(&name) {
        return false;
    }
    // Something without a known extension may be a folder, or may have been one.
    path.extension().is_none()
        || is_archive_name(&name)
        || is_page_name(&name)
        || name.eq_ignore_ascii_case("ComicInfo.xml")
        || path.metadata().ok().is_none_or(|meta| meta.is_dir())
}

/// Watch folders with everything inside them. `changed` is called on a thread of its own
/// once things have been `quiet` for that long, so a file being copied is reported when
/// it is complete; under continuous changes, at least every ten times as long.
pub fn watch(
    roots: &[PathBuf],
    quiet: Duration,
    changed: impl Fn(FolderChange) + Send + 'static,
) -> Result<FolderWatch> {
    let shared = Arc::new(Shared::default());
    let sink = shared.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        let mut state = lock(&sink.state);
        match event {
            Ok(event) => {
                if event.need_rescan() {
                    state.lost_track = true;
                } else if matches!(event.kind, EventKind::Access(_)) {
                    return;
                } else {
                    let before = state.paths.len();
                    let paths = event.paths.into_iter().filter(|p| interesting(p));
                    state.paths.extend(paths);
                    if state.paths.is_empty() && before == 0 && !state.lost_track {
                        return;
                    }
                    if state.paths.len() > MANY {
                        state.paths.clear();
                        state.lost_track = true;
                    }
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "watching a folder failed");
                state.lost_track = true;
            }
        }
        let now = Instant::now();
        state.first.get_or_insert(now);
        state.last = Some(now);
        drop(state);
        sink.changed.notify_all();
    })
    .map_err(watch_error)?;

    let mut unwatched = Vec::new();
    for root in roots {
        if let Err(e) = watcher.watch(root, RecursiveMode::Recursive) {
            unwatched.push((root.clone(), watch_error(e)));
        }
    }
    let waiting = shared.clone();
    let thread = std::thread::Builder::new()
        .name("folder-watch".to_owned())
        .spawn(move || {
            while let Some(change) = settle(&waiting, quiet) {
                changed(change);
            }
        })?;
    Ok(FolderWatch {
        watcher: Some(watcher),
        shared,
        thread: Some(thread),
        unwatched,
    })
}

/// Wait for changes, and then for quiet. Nothing once the watch is over.
fn settle(shared: &Shared, quiet: Duration) -> Option<FolderChange> {
    let mut state = lock(&shared.state);
    loop {
        if state.closed {
            return None;
        }
        let Some((first, last)) = state.first.zip(state.last) else {
            state = shared
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        let due = (last + quiet).min(first + quiet * 10);
        let now = Instant::now();
        if now >= due {
            state.first = None;
            state.last = None;
            return Some(FolderChange {
                paths: std::mem::take(&mut state.paths).into_iter().collect(),
                lost_track: std::mem::take(&mut state.lost_track),
            });
        }
        state = shared
            .changed
            .wait_timeout(state, due - now)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}

fn watch_error(e: notify::Error) -> Error {
    let kind = match e.kind {
        notify::ErrorKind::PathNotFound => ErrorKind::NotFound,
        _ => ErrorKind::Storage,
    };
    Error::from_cause(kind, e).key("error-library-watch")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn reports_settled_changes_and_stops() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("Serie")).unwrap();
        std::fs::create_dir(root.join("Dr. Stone")).unwrap();
        let (send, receive) = mpsc::channel();
        let gone = root.join("manca");
        let watch = watch(
            &[root.clone(), gone.clone()],
            Duration::from_millis(150),
            move |change| {
                let _ = send.send(change);
            },
        )
        .unwrap();
        assert_eq!(watch.unwatched().len(), 1);
        assert_eq!(watch.unwatched()[0].0, gone);

        std::fs::write(root.join("Serie/nota.txt"), b"x").unwrap();
        std::fs::write(root.join("Serie/v01.cbz"), b"uno").unwrap();
        std::fs::write(root.join("Serie/v01.cbz"), b"uno due").unwrap();
        let change = receive.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(
            change.paths.contains(&root.join("Serie/v01.cbz")),
            "{change:?}"
        );
        assert!(!change.paths.iter().any(|p| p.ends_with("nota.txt")));

        std::fs::rename(root.join("Serie/v01.cbz"), root.join("v01.cbz")).unwrap();
        let change = receive.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(change.paths.contains(&root.join("v01.cbz")), "{change:?}");
        let away = tempfile::tempdir().unwrap();
        std::fs::rename(root.join("Dr. Stone"), away.path().join("Dr. Stone")).unwrap();
        let change = receive.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(change.paths.contains(&root.join("Dr. Stone")), "{change:?}");
        drop(watch);
        assert!(receive.recv_timeout(Duration::from_secs(5)).is_err());
    }
}
