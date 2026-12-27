//! The launcher, and what other applications can ask of this one. Kinds of files and
//! `sumiya:` links are in the manifest, so they hold from the installation on and cannot be
//! taken back from here.
use super::sys::java::{self, Arg};
use crate::{FileLabels, Launch, Registered, SettingsPage};
use std::path::{Path, PathBuf};
use sumiya_core::{Error, ErrorKind, Result};

/// Launchers show no more than four.
const TASKS: usize = 4;

pub struct Shell;
impl Shell {
    pub fn new(_: impl Into<PathBuf>) -> Self {
        Self
    }
    fn fixed() -> Result<()> {
        Err(Error::new(
            ErrorKind::Unsupported,
            "the manifest of the package decides this",
        ))
    }

    pub fn register_files(&self, _: &FileLabels) -> Result<()> {
        Ok(())
    }
    pub fn unregister_files(&self) -> Result<()> {
        Self::fixed()
    }
    pub fn files(&self) -> Registered {
        Registered::Ours
    }
    /// Folders are given with a permission, never opened from outside.
    pub fn register_folders(&self, _: &str) -> Result<()> {
        Self::fixed()
    }
    pub fn unregister_folders(&self) -> Result<()> {
        Ok(())
    }
    pub fn folders(&self) -> Registered {
        Registered::No
    }
    pub fn register_identity(&self, _: Option<&Path>) -> Result<()> {
        Ok(())
    }
    pub fn unregister_identity(&self) -> Result<()> {
        Self::fixed()
    }
    pub fn identity(&self) -> Registered {
        Registered::Ours
    }
    pub fn register_thumbnails(&self, _: &Path) -> Result<()> {
        Self::fixed()
    }
    pub fn unregister_thumbnails(&self, _: &Path) -> Result<()> {
        Ok(())
    }
    pub fn thumbnails(&self, _: &Path) -> Registered {
        Registered::No
    }
    /// What holding the icon offers.
    pub fn set_tasks(&self, tasks: &[(String, Launch)]) -> Result<()> {
        let said: Vec<String> = tasks
            .iter()
            .filter_map(|(label, launch)| Some([label.replace('\0', ""), launch.link()?]))
            .take(TASKS)
            .flatten()
            .collect();
        java::number("shortcuts", &[Arg::Bytes(said.join("\0").as_bytes())])?;
        Ok(())
    }
}

pub fn open_settings(page: SettingsPage) -> Result<()> {
    let notifications = page == SettingsPage::Notifications;
    java::number("settings", &[Arg::Yes(notifications)])?;
    Ok(())
}
