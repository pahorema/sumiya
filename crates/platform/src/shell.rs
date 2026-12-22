//! What the file manager can know about the application: always for the current user,
//! always on request, always reversible. [`Shell`](crate::Shell) does it.
//!
//! A copy of the application never touches what another copy registered, unless that one
//! is gone.
use std::path::PathBuf;

/// Archives that contain nothing but comics. These get a type name, an icon and covers.
pub const COMIC_TYPES: [&str; 5] = ["cbz", "cbr", "cb7", "cbt", "epub"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Registered {
    No,
    Ours,
    /// By another copy of the application, still on disk.
    Other(PathBuf),
}

/// Pages of the settings of the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    Notifications,
    /// Which program opens which files.
    Programs,
}

/// Words the file manager shows. They are written down once: register again after a change of
/// language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLabels {
    /// Name of a file type; `{}` stands for its extension in capitals.
    pub kind: String,
    /// One line about the application, for the list of programs.
    pub description: String,
}
