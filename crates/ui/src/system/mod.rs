//! What the interface asks of the system it runs on. A desktop answers through Rune: windows
//! beside each other, dialogs that give paths. Android has one window, documents instead of
//! files, and an activity that comes and goes. Each has a file with the same names in it.
#[cfg(target_os = "android")]
mod android;
#[cfg(not(target_os = "android"))]
mod desktop;

#[cfg(target_os = "android")]
pub use android::*;
#[cfg(not(target_os = "android"))]
pub use desktop::*;

use crate::Ui;
use sumiya_core::NoticeLevel;
use sumiya_i18n::t;

/// Say that something was written, and offer to show it where there is a program for that.
pub fn written(ui: &mut Ui, text: String, path: std::path::PathBuf) {
    if !SHOWS_FOLDERS {
        return ui.overlays().toast(NoticeLevel::Success, text);
    }
    ui.overlays().toast_with(
        NoticeLevel::Success,
        text,
        t("show-in-folder"),
        move |_, tx| {
            let shown = if path.is_dir() {
                tx.open_path(&path)
            } else {
                tx.reveal_path(&path)
            };
            if let Err(e) = shown {
                tracing::warn!("showing {}: {e:?}", path.display());
            }
        },
    );
}

/// A document provider receives either the folder of one export or a file inside it.
#[cfg(any(target_os = "android", test))]
fn remove_export(root: &std::path::Path, sent: &std::path::Path) -> std::io::Result<()> {
    use std::{io::ErrorKind, path::Component};

    let Some(Component::Normal(folder)) = sent
        .strip_prefix(root)
        .ok()
        .and_then(|path| path.components().next())
    else {
        return Err(ErrorKind::InvalidInput.into());
    };
    match std::fs::remove_dir_all(root.join(folder)) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finishing_one_export_leaves_another_in_progress() {
        let cache = tempfile::tempdir().unwrap();
        let root = cache.path();
        let one = root.join("one");
        let two = root.join("two");
        fs::create_dir(&one).unwrap();
        fs::create_dir(&two).unwrap();
        let file = one.join("card.png");
        fs::write(&file, b"card").unwrap();
        fs::write(two.join("pages"), b"chapter").unwrap();
        remove_export(root, &file).unwrap();
        assert!(!one.exists());
        assert_eq!(fs::read(two.join("pages")).unwrap(), b"chapter");
        remove_export(root, &two).unwrap();
        assert!(!two.exists());
    }
}
