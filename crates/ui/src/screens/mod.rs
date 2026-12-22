//! One module per page. [`open`] is the only place that knows them all.
use crate::{
    Route, Ui,
    state::{PageKey, Screen},
};
use sumiya_core::CancellationToken;

mod blank;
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
    if let Route::Read(reading) = route {
        return Box::new(crate::reader::open(ui, reading.clone(), ctx));
    }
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
        _ => Box::new(blank::Blank(route.clone())),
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
/// What has to follow a change of the settings outside of them.
pub fn settings_applied(ui: &Ui, before: &sumiya_core::Settings) {
    settings::applied(ui, before);
}
/// The part with this name, if there is one.
pub fn settings_section(name: &str) -> Option<&'static str> {
    SETTINGS.iter().copied().find(|s| *s == name)
}
