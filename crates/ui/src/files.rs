//! Books that come from the disk: dialogs and files dropped on the window.
use crate::Ui;
use rune::{FileDialogOptions, Tx};
use std::path::PathBuf;
use sumiya_i18n::t;

const KINDS: &[&str] = &[
    "cbz", "zip", "cbr", "rar", "cb7", "7z", "cbt", "tar", "epub", "jpg", "jpeg", "png", "webp",
    "gif", "bmp", "jxl", "avif", "heic", "heif", "tif", "tiff", "jpe", "jfif", "apng",
];

/// Options of a system dialog with a title.
pub fn options(title: &str) -> FileDialogOptions {
    FileDialogOptions {
        title: t(title).into_owned(),
        ..FileDialogOptions::new()
    }
}

pub fn open(ui: &mut Ui, tx: &mut Tx, folder: bool) {
    ui.overlays().close();
    let answer = |ui: &mut Ui, result: rune::FileDialogResult, _: &mut Tx| match result {
        Ok(Some(path)) => open_path(ui, path),
        Ok(None) => {}
        Err(e) => {
            tracing::warn!("file dialog: {e:?}");
        }
    };
    if folder {
        tx.open_folder(options("open-folder"), answer);
    } else {
        tx.open_file(options("open-file").filter(t("comic-files"), KINDS), answer);
    }
}

/// Read a book from the disk. It joins the history, not the library.
pub fn open_path(ui: &mut Ui, path: PathBuf) {
    let app = ui.app.clone();
    ui.act(
        async move { app.open_path(path).await },
        |ui, reading, _| ui.go(crate::Route::Read(reading.into())),
    );
}
pub fn drop(ui: &mut Ui, files: &[PathBuf]) {
    ui.window_mut().dropping = false;
    match files {
        [one] => {
            let (app, path) = (ui.app.clone(), one.clone());
            ui.act(
                async move {
                    if app.is_library_folder(&path).await? {
                        Ok((None, app.follow_folder(path).await?.added))
                    } else {
                        Ok((Some(app.open_path(path).await?), 0))
                    }
                },
                |ui, (opened, added), _| match opened {
                    Some(reading) => ui.go(crate::Route::Read(reading.into())),
                    None => {
                        let text =
                            sumiya_i18n::t_args("imported-books", &[("count", &added.to_string())]);
                        ui.overlays().toast(sumiya_core::NoticeLevel::Success, text);
                        ui.go(crate::Route::Library);
                    }
                },
            );
        }
        [] => {}
        many => {
            let app = ui.app.clone();
            let many = many.to_vec();
            ui.act(
                async move { app.import_paths(many).await },
                |ui, count, _| {
                    ui.overlays().toast(
                        sumiya_core::NoticeLevel::Success,
                        sumiya_i18n::t_args("imported-titles", &[("count", &count.to_string())]),
                    );
                    ui.go(crate::Route::Library);
                },
            );
        }
    }
}

/// Ask for a folder and make it part of the library.
pub fn follow(ui: &mut Ui, tx: &mut Tx) {
    ui.overlays().close();
    tx.open_folder(
        options("library-folder-add"),
        |ui: &mut Ui, result, _| match result {
            Ok(Some(path)) => {
                let app = ui.app.clone();
                ui.act(
                    async move { app.follow_folder(path).await },
                    |ui, scan, _| {
                        let count = scan.added.to_string();
                        ui.overlays().toast(
                            sumiya_core::NoticeLevel::Success,
                            sumiya_i18n::t_args("imported-books", &[("count", &count)]),
                        );
                        if !scan.failed.is_empty() {
                            let count = scan.failed.len().to_string();
                            ui.overlays().toast(
                                sumiya_core::NoticeLevel::Warning,
                                sumiya_i18n::t_args("imported-books-failed", &[("count", &count)]),
                            );
                        }
                    },
                );
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("folder dialog: {e:?}"),
        },
    );
}
