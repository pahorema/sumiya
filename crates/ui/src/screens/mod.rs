//! One module per page. [`open`] is the only place that knows them all.
use crate::{
    Route, Ui,
    state::{PageKey, Screen},
};
use sumiya_core::CancellationToken;

mod collections;
mod discover;
mod downloads;
mod extensions;
mod feed;
mod history;
mod home;
mod library;
mod marks;
mod online;
mod search;
mod settings;
mod source;
mod sources;
mod statistics;
mod title;
mod updates;

/// What every screen needs to load its data and to find itself again.
#[derive(Clone)]
pub struct Ctx {
    pub page: PageKey,
    pub scope: CancellationToken,
}

pub fn open(
    ui: &mut Ui,
    route: &Route,
    page: PageKey,
    scope: &CancellationToken,
) -> Box<dyn Screen> {
    let ctx = Ctx {
        page,
        scope: scope.clone(),
    };
    match route {
        Route::Updates => Box::new(updates::UpdatesScreen::new(ui, ctx)),
        Route::History => Box::new(history::HistoryScreen::new(ui, ctx)),
        Route::Downloads => Box::new(downloads::DownloadsScreen::new(ui, ctx)),
        Route::Statistics => Box::new(statistics::StatisticsScreen::new(ui, ctx)),
        Route::Settings(part) => Box::new(settings::SettingsScreen::new(ui, ctx, *part)),
        Route::Home => Box::new(home::HomeScreen::new(ui, ctx)),
        Route::Library => Box::new(library::LibraryScreen::new(ui, ctx, None)),
        Route::Collection(id) => Box::new(library::LibraryScreen::new(ui, ctx, Some(*id))),
        Route::Manga(id) => Box::new(title::TitleScreen::new(ui, ctx, *id)),
        Route::Collections => Box::new(collections::CollectionsScreen::new(ui, ctx)),
        Route::Marks => Box::new(marks::MarksScreen::new(ui, ctx)),
        Route::Discover => Box::new(discover::DiscoverScreen::new(ui, ctx)),
        Route::Search(text) => Box::new(search::SearchScreen::new(ui, ctx, text)),
        Route::Sources => Box::new(sources::SourcesScreen::new(ui, ctx)),
        Route::Source(id) => Box::new(source::SourceScreen::new(ui, ctx, *id)),
        Route::Extensions => Box::new(extensions::ExtensionsScreen::new(ui, ctx)),
        Route::Read(reading) => Box::new(crate::reader::open(ui, reading.clone(), ctx)),
    }
}

/// The parts of the settings, in the order they are listed. Also the end of their names in
/// the localisation files, after `settings-`.
pub const SETTINGS: &[&str] = &[
    "general",
    "appearance",
    "home",
    "library",
    "reader",
    "upscaling",
    "ai",
    "downloads",
    "updates",
    "network",
    "cache",
    "notifications",
    "privacy",
    "power",
    "windows",
    "tracking",
    "backup",
    "profiles",
    "shortcuts",
    "components",
    "diagnostics",
    "about",
];
/// The parts about windows, keys and programs to install.
const FOR_DESKTOPS: [&str; 6] = [
    "upscaling",
    "ai",
    "windows",
    "profiles",
    "shortcuts",
    "components",
];
/// The parts that mean something here.
pub fn sections() -> impl DoubleEndedIterator<Item = &'static str> + Clone {
    let mobile = crate::theme::is_mobile();
    SETTINGS
        .iter()
        .copied()
        .filter(move |s| !mobile || !FOR_DESKTOPS.contains(s))
}
/// What has to follow a change of the settings outside of them.
pub fn settings_applied(ui: &Ui, before: &sumiya_core::Settings) {
    settings::applied(ui, before);
}
/// The part with this name, if there is one.
pub fn settings_section(name: &str) -> Option<&'static str> {
    SETTINGS.iter().copied().find(|s| *s == name)
}

#[cfg(test)]
mod testing {
    use super::*;
    use rune::Runtime;
    use std::time::{Duration, Instant};
    use sumiya_core::MangaId;
    use sumiya_services::App;

    pub fn book(app: &App, title: &str) -> MangaId {
        let library = app.library();
        let id = library
            .open_book(&sumiya_library::LocalBook {
                path: app.paths().root().join(format!("{title}.cbz")),
                title: title.into(),
                ..Default::default()
            })
            .unwrap()
            .manga;
        library.set_favorite(&[id], true).unwrap();
        id
    }

    pub fn until(window: &mut Runtime<Ui>, what: &str, holds: impl Fn(&mut Runtime<Ui>) -> bool) {
        let start = Instant::now();
        loop {
            window.frame(1. / 60.);
            if holds(window) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "never: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
