//! The folder of a package belongs to one process at a time.
//!
//! AndroidCompat keeps preferences and cookies in memory and writes whole files, so two
//! workers on one folder would undo each other's changes. The lock is a file, `worker.lock`, as in
//! version 0.2. Whoever waits for it also holds a shared lock on `worker.want`, and the
//! owner gives way once its worker is idle. The system drops both when a process ends.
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
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // The worker can replace a lock in its folder with a link.
        options.custom_flags(libc::O_NOFOLLOW);
    }
    Ok(options.open(path)?)
}
fn taken(result: std::result::Result<(), TryLockError>) -> Result<bool> {
    match result {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

fn busy() -> Error {
    Error::new(ErrorKind::Busy, "another window is using this extension")
        .key("error-extension-busy")
}

impl Lease {
    pub async fn take(home: &Path, cancel: &CancellationToken, limit: Duration) -> Result<Self> {
        if cancel.is_cancelled() {
            return Err(Error::cancelled());
        }
        let end = Instant::now() + limit;
        let wait = async || {
            if Instant::now() >= end {
                return Err(busy());
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(Error::cancelled()),
                () = tokio::time::sleep(Duration::from_millis(40)) => Ok(()),
            }
        };
        // Announce before opening worker.lock: nobody may remove the folder while
        // we hold an open handle to a lock we have yet to acquire.
        let want = loop {
            let want = open(&home.join("worker.want"))?;
            if !taken(want.try_lock_shared())? {
                break want;
            }
            wait().await?;
        };
        let lock = open(&home.join("worker.lock"))?;
        while taken(lock.try_lock())? {
            wait().await?;
        }
        want.unlock()?;
        Ok(Self { _lock: lock, want })
    }
    /// For removal only. Keep other windows from opening the lock we are about to
    /// delete, or refuse if one has already opened it.
    pub fn exclude_waiters(&self) -> Result<()> {
        if taken(self.want.try_lock())? {
            return Err(busy());
        }
        Ok(())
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

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_link_cannot_make_another_file_the_worker_lock() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other");
        std::fs::write(&other, "private").unwrap();
        for name in ["worker.want", "worker.lock"] {
            let path = dir.path().join(name);
            std::os::unix::fs::symlink(&other, &path).unwrap();
            let lease = Lease::take(
                dir.path(),
                &CancellationToken::new(),
                Duration::from_secs(1),
            )
            .await;
            assert!(lease.is_err());
            std::fs::remove_file(path).unwrap();
        }
    }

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
        assert_eq!(first.exclude_waiters().unwrap_err().kind(), ErrorKind::Busy);
        drop(first);
        let second = second.await.unwrap().unwrap();
        assert!(!second.wanted());
        let e = Lease::take(&home, &cancel, Duration::from_millis(60)).await;
        assert_eq!(e.err().unwrap().kind(), ErrorKind::Busy);
        cancel.cancel();
        let e = Lease::take(&home, &cancel, limit).await;
        assert!(e.err().unwrap().is_cancelled());
        drop(second);
        let e = Lease::take(&home, &cancel, limit).await;
        assert!(e.err().unwrap().is_cancelled());
    }
}
