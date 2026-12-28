//! Android. Documents are chosen in a screen of the system, and answer from another program:
//! what Sumiya writes for the person is made in a folder of its own first, then handed over.
use crate::{Route, Ui};
use rune::{App, AppHandle, ColorScheme, FileDialogOptions, Tx};
use std::{
    path::{Path, PathBuf},
    sync::{
        Once,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use sumiya_core::{Context, Ctl, ErrorKind, Priority, Result, Theme};
use sumiya_platform::{
    Launch,
    activity::{self, Pick},
};

pub const HAS_WINDOWS: bool = false;
pub const SHOWS_FOLDERS: bool = false;
pub const KEEPS_VERSIONS: bool = false;

/// Pictures on their way in, and files on their way out.
const INCOMING: &str = "incoming";
const OUTGOING: &str = "outgoing";

fn pick(
    ui: &mut Ui,
    what: Pick<'_>,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    let desk = ui.desk();
    let asked = activity::pick(what, move |chosen| {
        if let Some(path) = chosen.into_iter().next() {
            desk.put(move |ui, tx| then(ui, path, tx));
        }
    });
    if let Err(e) = asked {
        ui.report(&e);
    }
}
/// The kinds of documents a dialog would let through. Programs that keep documents do not know
/// what a comic is, and would hide it: only pictures can be told apart.
fn kinds(options: &FileDialogOptions) -> &'static [&'static str] {
    const PICTURES: [&str; 9] = [
        "jpg", "jpeg", "png", "webp", "gif", "bmp", "avif", "jxl", "heic",
    ];
    let mut wanted = options.filters.iter().flat_map(|(_, endings)| endings);
    let any = wanted.clone().next().is_some();
    if any && wanted.all(|e| PICTURES.contains(&e.as_str())) {
        &["image/*"]
    } else {
        &[]
    }
}
/// A picker may return to a new process. Keep recent exports for it.
fn staging() -> Result<PathBuf> {
    static START: Once = Once::new();
    let cache = activity::cache_folder()?;
    START.call_once(|| {
        for name in [INCOMING, OUTGOING] {
            if let Err(e) = super::clear_stale(&cache.join(name), SystemTime::now())
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("clearing {name}: {e}");
            }
        }
    });
    Ok(cache)
}
/// A new folder of ours that nobody else writes in, below the one the system may empty.
fn room(name: &str) -> Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = staging()?.join(name);
    std::fs::create_dir_all(&root)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder = root.join(format!("{}-{id}", now.as_nanos()));
    std::fs::create_dir(&folder)?;
    Ok(folder)
}
/// Bring a document in, where every library can open it.
fn copy(document: &Path) -> Result<PathBuf> {
    let name = document
        .file_name()
        .or_kind(ErrorKind::Invalid, "a document without a name")?;
    let to = room(INCOMING)?.join(name);
    let (mut from, _) = sumiya_files::open(document)?;
    std::io::copy(&mut from, &mut std::fs::File::create(&to)?)?;
    Ok(to)
}

/// Give back permission to read a document picked for a single use.
pub fn release(path: &Path) -> Result<()> {
    activity::release(path)
}

pub fn ask_file(
    ui: &mut Ui,
    _: &mut Tx,
    options: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    pick(ui, Pick::File(kinds(&options)), then);
}
pub fn ask_copy(
    ui: &mut Ui,
    _: &mut Tx,
    options: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    pick(ui, Pick::File(kinds(&options)), move |ui, document, _| {
        let exec = ui.app.exec().clone();
        let work = async move {
            exec.disk(&Ctl::new(Priority::Visible), move || {
                let result = copy(&document);
                if let Err(e) = release(&document) {
                    tracing::warn!("releasing copied document: {e:#}");
                }
                result
            })
            .await
        };
        ui.act(work, then);
    });
}
pub fn ask_folder(
    ui: &mut Ui,
    _: &mut Tx,
    _: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    pick(ui, Pick::Folder, then);
}
pub fn ask_writable_folder(
    ui: &mut Ui,
    _: &mut Tx,
    _: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    pick(ui, Pick::WritableFolder, then);
}

fn outgoing(
    ui: &mut Ui,
    name: Option<String>,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    let exec = ui.app.exec().clone();
    let work = async move {
        exec.disk(&Ctl::new(Priority::Visible), move || {
            let folder = room(OUTGOING)?;
            Ok(match name {
                Some(name) => folder.join(name),
                None => folder,
            })
        })
        .await
    };
    ui.act(work, then);
}
pub fn ask_save(
    ui: &mut Ui,
    _: &mut Tx,
    options: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    let name = options.file_name.unwrap_or_else(|| "Sumiya".to_owned());
    // It becomes the name of a file here before it is one there.
    outgoing(ui, Some(name.replace(['/', '\0'], "_")), then);
}
pub fn ask_save_folder(
    ui: &mut Ui,
    _: &mut Tx,
    _: FileDialogOptions,
    then: impl FnOnce(&mut Ui, PathBuf, &mut Tx) + Send + 'static,
) {
    outgoing(ui, None, then);
}
fn discard(ui: &Ui, path: PathBuf) {
    let exec = ui.app.exec().clone();
    ui.act(
        async move {
            exec.disk(&Ctl::new(Priority::Background), move || {
                super::remove_export(&activity::cache_folder()?.join(OUTGOING), &path)?;
                Ok(())
            })
            .await
        },
        |_, (), _| {},
    );
}
pub fn saved(ui: &mut Ui, path: PathBuf, then: impl FnOnce(&mut Ui, PathBuf) + Send + 'static) {
    let desk = ui.desk();
    let staged = path.clone();
    let asked = activity::deliver(&path, move |places| {
        desk.put(move |ui, _| {
            discard(ui, staged);
            if let Some(place) = places.into_iter().next() {
                then(ui, place);
            }
        });
    });
    if let Err(e) = asked {
        discard(ui, path);
        ui.report(&e);
    }
}

/// The handover window waits for shutdown without holding up either UI thread.
pub fn switch_profile(ui: &mut Ui, id: String) {
    if let Err(e) = activity::switch_profile(
        &id,
        &sumiya_i18n::t("profile-switching"),
        &sumiya_i18n::t("profile-switch-refused"),
    ) {
        ui.report(&e);
    } else {
        ui.put_away();
    }
}

/// The system asks whether to install it, and starts nothing by itself.
pub fn apply_update(ui: &mut Ui, _: &mut Tx) {
    let app = ui.app.clone();
    ui.act(async move { app.install_update().await }, |_, (), _| {});
}

pub fn keep_awake(_: &mut Tx, on: bool) {
    activity::keep_awake(on);
}
/// The bars over the window have to be read on its colours.
pub fn scheme(theme: Theme) -> ColorScheme {
    match theme {
        Theme::System => ColorScheme::System,
        Theme::Light => ColorScheme::Light,
        Theme::Custom if !crate::theme::p().dark => ColorScheme::Light,
        _ => ColorScheme::Dark,
    }
}
pub fn hide_bars(on: bool) {
    activity::set_immersive(on);
}
pub fn ask_notifications() {
    activity::ask_notifications();
}

/// Where to go back to when Android ended the process while nobody looked.
fn place(ui: &Ui) -> Vec<u8> {
    let launch = match ui.route() {
        Route::Read(reading) => Launch::Chapter(reading.chapter),
        Route::Manga(id) => Launch::Manga(*id),
        Route::Library => Launch::Library,
        Route::Settings(section) => Launch::Settings(section.map(str::to_owned)),
        _ => return Vec::new(),
    };
    launch
        .link()
        .map(|link| Launch::qualify(&link).into_bytes())
        .unwrap_or_default()
}
fn go_back_to(ui: &mut Ui, place: &[u8]) {
    let launch = std::str::from_utf8(place).ok().and_then(Launch::from_link);
    match launch {
        Some(Launch::Chapter(chapter)) => ui.go(Route::Read(crate::Reading {
            chapter,
            at: crate::At::Resume,
        })),
        Some(Launch::Manga(id)) => ui.go(Route::Manga(id)),
        Some(Launch::Library) => ui.go(Route::Library),
        Some(Launch::Settings(section)) => {
            ui.go(Route::Settings(None));
            if let Some(name) = section
                && let Some(part) = crate::screens::sections().find(|&s| s == name)
            {
                ui.go(Route::Settings(Some(part)));
            }
        }
        _ => {}
    }
}

pub fn window(window: App<Ui>) -> App<Ui> {
    window
        .saved_state(place, go_back_to)
        .on_open_url(|ui: &mut Ui, link, tx| {
            if let Some(launch) = Launch::from_link(link) {
                ui.launch(launch, tx, false);
            } else if Launch::for_another_profile(link) {
                ui.overlays().toast(
                    sumiya_core::NoticeLevel::Info,
                    sumiya_i18n::t("profile-other"),
                );
            }
        })
        .on_visibility(|ui: &mut Ui, shown, _| {
            if shown {
                if let Some(reader) = ui.screen::<crate::reader::Reader>() {
                    reader.resume_pages();
                }
            } else {
                ui.put_away();
            }
        })
        .on_memory_warning(|ui: &mut Ui, _| {
            ui.spare_memory();
            false
        })
}
/// Documents other programs send are opened as they come.
pub fn follow(window: AppHandle<Ui>) {
    window.update(|ui, _| {
        let exec = ui.app.exec().clone();
        ui.act(
            async move {
                exec.disk(&Ctl::new(Priority::Background), || staging().map(drop))
                    .await
            },
            |_, (), _| {},
        );
    });
    activity::arrivals(move |documents| {
        if let Some(first) = documents.into_iter().next() {
            window.update(move |ui, tx| ui.launch(Launch::Open(first), tx, false));
        }
    });
}
