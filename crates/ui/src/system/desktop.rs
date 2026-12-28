//! Windows and Linux.
use crate::Ui;
use rune::{App, AppHandle, FileDialogOptions, FileDialogResult, Tx};
use std::path::PathBuf;

/// Windows can stand beside each other and fill the screen, and have a place where they wait.
pub const HAS_WINDOWS: bool = true;
/// There is a program that shows the files in a folder.
pub const SHOWS_FOLDERS: bool = true;
/// The version before an update is kept, to go back to.
pub const KEEPS_VERSIONS: bool = true;

fn answer(
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + 'static,
) -> impl FnOnce(&mut Ui, FileDialogResult, &mut Tx) + 'static {
    move |ui, result, tx| match result {
        Ok(Some(path)) => then(ui, path, tx),
        Ok(None) => {}
        Err(e) => tracing::warn!("dialog: {e:?}"),
    }
}
/// The file picker grants no permissions to give back.
pub fn release(_: &std::path::Path) -> sumiya_core::Result<()> {
    Ok(())
}
/// Ask for a file, to be read through `sumiya-files`.
pub fn ask_file(
    _: &mut Ui,
    tx: &mut Tx,
    options: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    tx.open_file(options, answer(then));
}
/// Ask for a file, to be read as any other on the disk.
pub fn ask_copy(
    ui: &mut Ui,
    tx: &mut Tx,
    options: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    ask_file(ui, tx, options, then);
}
/// Ask for a folder, to be read through `sumiya-files`.
pub fn ask_folder(
    _: &mut Ui,
    tx: &mut Tx,
    options: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    tx.open_folder(options, answer(then));
}
pub fn ask_writable_folder(
    ui: &mut Ui,
    tx: &mut Tx,
    options: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    ask_folder(ui, tx, options, then);
}
/// Ask where a file goes. Whoever writes it says so to [`saved`].
pub fn ask_save(
    _: &mut Ui,
    tx: &mut Tx,
    options: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    tx.save_file(options, answer(then));
}
/// Ask for a folder to write files in. Whoever does says so to [`saved`].
pub fn ask_save_folder(
    ui: &mut Ui,
    tx: &mut Tx,
    options: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    ask_folder(ui, tx, options, then);
}
/// What was asked for is written. `then` hears where it ended up.
pub fn saved(ui: &mut Ui, path: PathBuf, then: impl FnOnce(&mut Ui, PathBuf) + Send + 'static) {
    then(ui, path);
}

pub fn switch_profile(ui: &mut Ui, id: String) {
    let app = ui.app.clone();
    ui.act(async move { app.choose_profile(id).await }, |_, (), tx| {
        tx.relaunch()
    });
}

/// Start the version that was downloaded.
pub fn apply_update(_: &mut Ui, tx: &mut Tx) {
    tx.relaunch();
}

/// The screen does not go dark.
pub fn keep_awake(tx: &mut Tx, on: bool) {
    tx.set_keep_awake(on);
}
/// The colours for what the system draws around the window: nothing here.
pub fn scheme(_: sumiya_core::Theme) -> rune::ColorScheme {
    rune::ColorScheme::System
}
/// The bars of the system are out of the way of a page.
pub fn hide_bars(_: bool) {}
/// Notifications will be shown: whoever has to agree is asked.
pub fn ask_notifications() {}

/// The hooks only this system has.
pub fn window(window: App<Ui>) -> App<Ui> {
    window
}
/// The window is there: hear what comes for it from outside.
pub fn follow(_: AppHandle<Ui>) {}
