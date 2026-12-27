//! A worker on Android: a service with `isolatedProcess`, which has a user of its own and no
//! permissions, network or files. The system starts and confines it; its runtime takes the
//! code of an extension as it is, with no conversion.
use super::{Fence, Isolation, Spawn};
use crate::pool::{Candidate, Verified};
use std::{
    fs::{self, File},
    os::fd::OwnedFd,
    path::Path,
    time::{Duration, Instant},
};
use sumiya_core::{Context, Error, ErrorKind, Result, ensure};
use sumiya_platform::workers::{self, Start, Worker};

/// Versions of the library of Mihon that the classes in the application speak.
const LIBRARIES: [&str; 3] = ["1.4", "1.5", "1.6"];

pub(crate) fn show(_: &Path, _: &str) -> Result<()> {
    Ok(())
}
pub(crate) fn hand_over(_: &Path, _: &str, _: Isolation) -> Result<()> {
    Ok(())
}
pub(crate) fn unregister(_: &str) {}

/// Both ends of an anonymous pipe: (read, write).
pub(crate) fn pipe() -> Result<(File, File)> {
    let (read, write) = std::io::pipe().or_kind(ErrorKind::Worker, "creating a pipe")?;
    Ok((OwnedFd::from(read).into(), OwnedFd::from(write).into()))
}
/// The other side of a worker is Java here, and never starts from this program.
fn elsewhere() -> Error {
    Error::new(ErrorKind::Unsupported, "the system starts workers here")
}
pub(crate) fn adopt(_: usize) -> Result<File> {
    Err(elsewhere())
}
pub(crate) fn raise(_: &Fence) -> Result<()> {
    Err(elsewhere())
}

pub(crate) struct Process {
    pub id: u32,
    worker: Worker,
}
pub(crate) fn spawn(spawn: &Spawn<'_>) -> Result<Process> {
    let [input, output] = spawn.pipes;
    let worker = Worker::start(Start {
        input,
        output,
        code: spawn.code,
        home: spawn.folder,
        contained: spawn.isolation == Isolation::Container,
    })
    .or_kind(ErrorKind::Worker, "starting the extension process")?;
    Ok(Process {
        id: worker.number(),
        worker,
    })
}
impl Process {
    pub fn kill(&self) {
        self.worker.stop();
    }
    /// The system does not say how it ended.
    pub fn wait(&self, limit: Duration) -> Option<u32> {
        let start = Instant::now();
        while self.worker.is_alive() {
            if start.elapsed() >= limit {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Some(0)
    }
    /// Another user's: only the system knows.
    pub fn memory(&self) -> (u64, u64) {
        (0, 0)
    }
}

/// Bytes of memory of this device, and those left.
pub(crate) fn machine_memory() -> (u64, u64) {
    sumiya_platform::system_memory().unwrap_or_default()
}

/// Check that a package is what the repository signed. The system reads it and verifies its
/// signature; this compares what it says with what was asked for.
pub(crate) fn verify(candidate: &Candidate) -> Result<Verified> {
    let refused =
        |why: String| Error::new(ErrorKind::Integrity, why).key("error-extension-signature");
    // The older kind of signature covers the files one by one, not the package.
    if !is_signed_whole(&fs::read(&candidate.apk)?) {
        return Err(refused("the APK needs a v2 or v3 signature".into()));
    }
    let found = workers::inspect(&candidate.apk).map_err(|e| refused(e.to_string()))?;
    if !found.key.eq_ignore_ascii_case(&candidate.key) {
        return Err(refused("the APK is signed with another key".into()));
    }
    if found.name != candidate.package.as_str()
        || found.version != candidate.version
        || !LIBRARIES.contains(&&*found.library)
    {
        return Err(refused(format!(
            "the APK is not what the catalogue says: {} {}, library {}",
            found.name, found.version, found.library
        )));
    }
    ensure!(!found.classes.is_empty(), Load, "no entry point");
    Ok(Verified {
        jar: candidate.apk.clone(),
        classes: found.classes,
        converted: false,
    })
}
/// Whether a block of signatures stands before the directory of the ZIP file.
fn is_signed_whole(apk: &[u8]) -> bool {
    const END: &[u8] = b"PK\x05\x06";
    const MAGIC: &[u8] = b"APK Sig Block 42";
    let tail = apk.len().saturating_sub((64 << 10) + 22);
    let end = apk[tail..].windows(4).rposition(|w| w == END);
    end.and_then(|at| apk.get(tail + at + 16..tail + at + 20))
        .and_then(|offset| {
            let directory = u32::from_le_bytes(offset.try_into().ok()?) as usize;
            apk.get(directory.checked_sub(MAGIC.len())?..directory)
        })
        .is_some_and(|before| before == MAGIC)
}
