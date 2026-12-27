//! The processes extensions run in: a service with no permissions, no network and no files,
//! started once for each. `Workers.kt` does for them what they cannot.
use super::sys::java::{self, Arg};
use std::{
    fs::File,
    io,
    os::fd::AsRawFd,
    path::Path,
    sync::atomic::{AtomicI64, Ordering},
};

/// What a process needs. The pipes are its ends: once started, close them.
#[derive(Clone, Copy, Debug)]
pub struct Start<'a> {
    pub input: &'a File,
    pub output: &'a File,
    /// The package of the extension, if it runs one.
    pub code: Option<&'a Path>,
    /// Where its preferences are kept.
    pub home: &'a Path,
    /// Servers on this device are out of reach.
    pub contained: bool,
}
/// A process. It goes when this does.
#[derive(Debug)]
pub struct Worker(i64);
impl Worker {
    pub fn start(start: Start<'_>) -> io::Result<Self> {
        static NEXT: AtomicI64 = AtomicI64::new(1);
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let (code, home) = (start.code.map(text).unwrap_or_default(), text(start.home));
        let worker = Self(NEXT.fetch_add(1, Ordering::Relaxed));
        java::number(
            "startWorker",
            &[
                Arg::Number(worker.0),
                Arg::Number(start.input.as_raw_fd().into()),
                Arg::Number(start.output.as_raw_fd().into()),
                Arg::Text(&code),
                Arg::Text(&home),
                Arg::Yes(start.contained),
            ],
        )?;
        Ok(worker)
    }
    pub fn number(&self) -> u32 {
        self.0 as u32
    }
    pub fn stop(&self) {
        if let Err(e) = java::number("stopWorker", &[Arg::Number(self.0)]) {
            tracing::debug!("stopping an extension: {e}");
        }
    }
    pub fn is_alive(&self) -> bool {
        java::number("workerAlive", &[Arg::Number(self.0)]).is_ok_and(|alive| alive != 0)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What a package of Android says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: i64,
    pub library: String,
    pub classes: String,
    /// SHA-256 of the only certificate it is signed with, in hexadecimal.
    pub key: String,
}
/// Read a package whose signature holds. The system checks that, and runs none of it.
pub fn inspect(apk: &Path) -> io::Result<Package> {
    let said = java::texts("inspect", &[Arg::Text(&apk.to_string_lossy())])?;
    let [name, version, library, classes, key] = <[String; 5]>::try_from(said)
        .map_err(|_| io::Error::other("an unexpected answer about a package"))?;
    Ok(Package {
        name,
        version: version.parse().map_err(io::Error::other)?,
        library,
        classes,
        key,
    })
}
