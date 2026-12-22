//! The folder of a package belongs to one process at a time.
//!
//! AndroidCompat keeps preferences and cookies in memory and writes whole files, so two
//! workers on one folder would undo each other's changes. The lock is a file, `worker.lock`, as in
//! version 0.2. Whoever waits for it also holds a shared lock on `worker.want`, and the
//! owner gives way once its worker is idle. Windows drops both when a process ends.
use std::{
    fs::{File, OpenOptions, TryLockError},
    path::Path,
    time::Duration,
};
use sumiya_core::{CancellationToken, Error, ErrorKind, Result};
use tokio::time::Instant;

pub(crate) struct Lease {
    _lock: File,
    want: File,
}

fn open(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?)
}
fn taken(result: std::result::Result<(), TryLockError>) -> Result<bool> {
    match result {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

impl Lease {
    pub async fn take(home: &Path, cancel: &CancellationToken, limit: Duration) -> Result<Self> {
        let lock = open(&home.join("worker.lock"))?;
        let want = open(&home.join("worker.want"))?;
        if !taken(lock.try_lock())? {
            return Ok(Self { _lock: lock, want });
        }
        let mut announced = false;
        let end = Instant::now() + limit;
        loop {
            // Several may wait. The owner takes this lock for an instant to look at it, so
            // the first attempt can fail.
            announced = announced || want.try_lock_shared().is_ok();
            tokio::select! {
                () = cancel.cancelled() => return Err(Error::cancelled()),
                () = tokio::time::sleep(Duration::from_millis(40)) => {}
            }
            if !taken(lock.try_lock())? {
                let _ = want.unlock();
                return Ok(Self { _lock: lock, want });
            }
            if Instant::now() >= end {
                return Err(
                    Error::new(ErrorKind::Busy, "another window is using this extension")
                        .key("error-extension-busy"),
                );
            }
        }
    }
    /// Whether another process waits for this folder.
    pub fn wanted(&self) -> bool {
        match self.want.try_lock() {
            Ok(()) => {
                let _ = self.want.unlock();
                false
            }
            Err(TryLockError::WouldBlock) => true,
            Err(TryLockError::Error(_)) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_owner_learns_that_someone_waits() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_owned();
        let cancel = CancellationToken::new();
        let limit = Duration::from_secs(10);
        let first = Lease::take(&home, &cancel, limit).await.unwrap();
        assert!(!first.wanted());
        let second = tokio::spawn({
            let (home, cancel) = (home.clone(), cancel.clone());
            async move { Lease::take(&home, &cancel, limit).await }
        });
        while !first.wanted() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!second.is_finished());
        drop(first);
        let second = second.await.unwrap().unwrap();
        assert!(!second.wanted());
        let e = Lease::take(&home, &cancel, Duration::from_millis(60)).await;
        assert_eq!(e.err().unwrap().kind(), ErrorKind::Busy);
        cancel.cancel();
        let e = Lease::take(&home, &cancel, limit).await;
        assert!(e.err().unwrap().is_cancelled());
    }
}
