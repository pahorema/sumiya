//! A permission can belong to a draft or an upload before it belongs to a row.
use crate::{DOCUMENTS, documents};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Condvar, LazyLock, Mutex, PoisonError},
};

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);
static AVAILABLE: Condvar = Condvar::new();

#[derive(Default)]
struct State {
    revision: u64,
    trees: HashMap<PathBuf, Use>,
}
#[derive(Default)]
struct Use {
    users: usize,
    releasing: bool,
    check: Option<Box<dyn FnOnce() + Send>>,
}

/// The chosen root, even for a chapter several directories below it.
pub fn tree(path: &Path) -> Option<&Path> {
    documents(path)?;
    let depth = path
        .strip_prefix(DOCUMENTS)
        .ok()?
        .components()
        .count()
        .checked_sub(2)?;
    path.ancestors().nth(depth)
}

/// Hold through the database commit, not only until the provider returns.
#[must_use]
pub struct Grant(PathBuf);

/// Acquire on a worker: a previous release of this same grant may be finishing.
pub fn hold(path: &Path) -> Option<Grant> {
    let id = tree(path)?.parent()?;
    let state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut state = AVAILABLE
        .wait_while(state, |s| s.trees.get(id).is_some_and(|t| t.releasing))
        .unwrap_or_else(PoisonError::into_inner);
    state.trees.entry(id.to_owned()).or_default().users += 1;
    Some(Grant(id.to_owned()))
}

impl Drop for Grant {
    fn drop(&mut self) {
        let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = state.trees.get_mut(&self.0).expect("held grant");
        entry.users -= 1;
        if entry.users == 0 {
            let check = entry.check.take();
            state.trees.remove(&self.0);
            state.revision = state.revision.wrapping_add(1);
            drop(state);
            if let Some(check) = check {
                check();
            }
        }
    }
}

/// Take before reading the databases. If a move committed during that read, check
/// its new rows before releasing anything, even if its guard has already gone.
pub struct Sweep(u64);
impl Sweep {
    pub fn begin() -> Self {
        Self(
            STATE
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .revision,
        )
    }
    pub fn release(
        &self,
        path: &Path,
        keep_read: bool,
        again: impl FnOnce() + Send + 'static,
    ) -> io::Result<()> {
        let provider = documents(path).ok_or(io::ErrorKind::InvalidInput)?;
        let id = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = state.trees.get_mut(id) {
            if !entry.releasing {
                entry.check = Some(Box::new(again));
            }
            return Ok(());
        }
        if state.revision != self.0 {
            drop(state);
            again();
            return Ok(());
        }
        state.trees.entry(id.to_owned()).or_default().releasing = true;
        drop(state);
        struct Releasing<'a>(&'a Path);
        impl Drop for Releasing<'_> {
            fn drop(&mut self) {
                STATE
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .trees
                    .remove(self.0);
                AVAILABLE.notify_all();
            }
        }
        let _release = Releasing(id);
        provider.release(path, keep_read)
    }
}
