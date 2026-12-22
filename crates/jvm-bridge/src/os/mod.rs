//! Starting, confining and watching a worker process. All the unsafe code of the host side
//! is in this folder.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::*;
#[cfg(windows)]
pub(crate) use windows::*;

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    path::{Path, PathBuf},
};

/// How a worker is kept from the rest of the computer. Every level also limits its memory,
/// lets it start no other process, keeps it from the clipboard and the windows of others,
/// and ends it together with the application. On Windows a job does that, on Linux limits
/// and a filter of system calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Isolation {
    /// Those limits alone. The worker can read and write what the user can.
    Job,
    /// Writes only in its own folder, no privileges. Still reads the user's files.
    LowIntegrity,
    /// Sees its own folder and the runtime, nothing else of the user. No connections to
    /// this computer itself. An AppContainer on Windows; Landlock and a guard at every
    /// connection on Linux.
    Container,
}

/// What a worker shuts itself in with, before it loads anything of others. On Windows the
/// process is made inside its confinement, and this stays empty.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Fence {
    pub level: Option<Isolation>,
    /// The process to end with.
    pub parent: u32,
    /// Files and folders to read besides those of the system.
    pub readable: Vec<PathBuf>,
    /// Folders to write in.
    pub writable: Vec<PathBuf>,
    pub memory: u64,
}

#[cfg_attr(target_os = "linux", allow(dead_code, reason = "the fence has them"))]
pub(crate) struct Spawn<'a> {
    pub program: &'a Path,
    pub args: &'a [OsString],
    pub env: &'a BTreeMap<OsString, OsString>,
    pub folder: &'a Path,
    /// The worker's ends of the pipes. Their numbers become the last two arguments.
    pub pipes: [&'a File; 2],
    pub isolation: Isolation,
    pub container: &'a str,
    pub memory: u64,
    /// Leave the processor to everyone else.
    pub background: bool,
}
impl Spawn<'_> {
    /// What the worker has to be told about its confinement.
    pub fn fence(
        isolation: Isolation,
        folder: &Path,
        readable: Vec<PathBuf>,
        memory: u64,
    ) -> Fence {
        if cfg!(windows) {
            return Fence::default();
        }
        Fence {
            level: Some(isolation),
            parent: std::process::id(),
            readable,
            writable: vec![folder.to_owned()],
            memory,
        }
    }
}
