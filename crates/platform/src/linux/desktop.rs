//! The folders of the desktop, files in them written whole or not at all, and its settings.
use crate::SettingsPage;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use sumiya_core::{Context, Error, ErrorKind, Result};

fn folder(name: &str, otherwise: &str) -> PathBuf {
    let set = std::env::var_os(name).map(PathBuf::from);
    // The standard asks to ignore relative ones.
    set.filter(|folder| folder.is_absolute())
        .unwrap_or_else(|| {
            let home = std::env::home_dir().unwrap_or_else(|| "/".into());
            home.join(otherwise)
        })
}
/// `~/.local/share`
pub fn data() -> PathBuf {
    folder("XDG_DATA_HOME", ".local/share")
}
/// `~/.config`
pub fn config() -> PathBuf {
    folder("XDG_CONFIG_HOME", ".config")
}

/// Replace a file in one step. It stays private, or readable by all, as asked.
pub fn write(file: &Path, contents: &[u8], mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let parent = file
        .parent()
        .or_kind(ErrorKind::Invalid, "a file without a folder")?;
    fs::create_dir_all(parent)?;
    let mut draft = tempfile::Builder::new()
        .prefix(".sumiya-")
        .permissions(fs::Permissions::from_mode(mode))
        .tempfile_in(parent)?;
    draft.write_all(contents)?;
    draft
        .persist(file)
        .map_err(|e| sumiya_core::Error::from(e.error))?;
    Ok(())
}

/// A `file://` address.
pub fn address(path: &Path) -> String {
    use std::{fmt::Write as _, os::unix::ffi::OsStrExt};
    let mut out = "file://".to_owned();
    for byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(byte) {
            out.push(char::from(*byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// The program with the settings of this desktop, open at a page.
pub fn open_settings(page: SettingsPage) -> Result<()> {
    let names = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let (own, others): (Vec<_>, Vec<_>) = SETTINGS
        .iter()
        .partition(|(desktop, ..)| names.split(':').any(|name| name == *desktop));
    for (_, notifications, programs) in own.into_iter().chain(others) {
        let mut line = match page {
            SettingsPage::Notifications => notifications,
            SettingsPage::Programs => programs,
        }
        .iter();
        let Some(program) = line.next() else { continue };
        let started = Command::new(program)
            .args(line)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = started {
            // Somebody has to notice when it ends.
            std::thread::spawn(move || child.wait());
            return Ok(());
        }
    }
    Err(Error::new(
        ErrorKind::NotFound,
        "no program with the settings of the desktop",
    ))
}
/// Desktop, page of the notifications, page of the programs that open files.
type Pages = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);
const SETTINGS: [Pages; 6] = [
    (
        "KDE",
        &["systemsettings", "kcm_notifications"],
        &["systemsettings", "kcm_filetypes"],
    ),
    (
        "GNOME",
        &["gnome-control-center", "notifications"],
        &["gnome-control-center", "applications"],
    ),
    (
        "X-Cinnamon",
        &["cinnamon-settings", "notifications"],
        &["cinnamon-settings", "default"],
    ),
    ("XFCE", &["xfce4-notifyd-config"], &["xfce4-mime-settings"]),
    (
        "MATE",
        &["mate-notification-properties"],
        &["mate-default-applications-properties"],
    ),
    (
        "LXQt",
        &["lxqt-config-notificationd"],
        &["lxqt-config-file-associations"],
    ),
];
