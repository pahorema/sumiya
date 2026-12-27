//! Books that come from the disk: dialogs and files dropped on the window.
use crate::{Ui, system};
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
    let answer = |ui: &mut Ui, path, _: &mut Tx| open_path(ui, path);
    if folder {
        system::ask_folder(ui, tx, options("open-folder"), answer);
    } else {
        let options = options("open-file").filter(t("comic-files"), KINDS);
        system::ask_file(ui, tx, options, answer);
    }
}

/// Read a book from the disk. It joins the history, not the library.
pub fn open_path(ui: &mut Ui, path: PathBuf) {
    let app = ui.app.clone();
    #[cfg(target_os = "android")]
    {
        let ctl = sumiya_core::Ctl::new(sumiya_core::Priority::Visible);
        let token = ctl.cancel.clone();
        if let Some(previous) = ui.window_mut().opening_file.replace(token.clone()) {
            previous.cancel();
        }
        ui.work(
            &token.clone(),
            async move { app.open_path_with(path, &ctl).await },
            move |ui, result, _| {
                if !token.is_cancelled() {
                    ui.window_mut().opening_file = None;
                    match result {
                        Ok(opened) => ui.go(crate::Route::Read(opened.into())),
                        Err(e) => ui.report(&e),
                    }
                }
            },
        );
    }
    #[cfg(not(target_os = "android"))]
    ui.act(
        async move { app.open_path(path).await },
        |ui, reading, _| ui.go(crate::Route::Read(reading.into())),
    );
}
pub fn drop(ui: &mut Ui, files: &[PathBuf]) {
    enum Dropped {
        Book(sumiya_services::Opened),
        Folder(sumiya_services::FolderScan),
    }
    ui.window_mut().dropping = false;
    let page = ui.page().key;
    match files {
        [one] => {
            let (app, path) = (ui.app.clone(), one.clone());
            ui.act(
                async move {
                    if app.is_library_folder(&path).await? {
                        app.follow_folder(path).await.map(Dropped::Folder)
                    } else {
                        app.open_path(path).await.map(Dropped::Book)
                    }
                },
                move |ui, opened, _| {
                    let here = ui.page().key == page && !ui.window().overlays.busy();
                    match opened {
                        Dropped::Book(reading) if here => ui.go(crate::Route::Read(reading.into())),
                        Dropped::Book(_) => {}
                        Dropped::Folder(scan) => {
                            imported(ui, scan);
                            if here {
                                ui.go(crate::Route::Library);
                            }
                        }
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
                move |ui, count, _| {
                    ui.overlays().toast(
                        sumiya_core::NoticeLevel::Success,
                        sumiya_i18n::t_args("imported-titles", &[("count", &count.to_string())]),
                    );
                    if ui.page().key == page && !ui.window().overlays.busy() {
                        ui.go(crate::Route::Library);
                    }
                },
            );
        }
    }
}

/// Ask for a folder and make it part of the library.
pub fn follow(ui: &mut Ui, tx: &mut Tx) {
    ui.overlays().close();
    system::ask_folder(ui, tx, options("library-folder-add"), |ui, path, _| {
        let app = ui.app.clone();
        ui.act(
            async move { app.follow_folder(path).await },
            |ui, scan, _| imported(ui, scan),
        );
    });
}

fn imported(ui: &mut Ui, scan: sumiya_services::FolderScan) {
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
}
