//! The one program: the window, the command line, or one of the hidden workers.
#![forbid(unsafe_code)]

use std::{
    process::ExitCode,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Instant,
};
use sumiya_core::{ChapterId, CollectionId, Error, MangaId, Result, Settings, SourceId};
use sumiya_diagnostics::{LogConfig, LogGuard, logs};
use sumiya_platform::{APP_ID, Request};
use sumiya_services::App;
use sumiya_ui::{At, Reading, Route, Start};

/// Flags of Rune's own tooling: they draw a screen to a file and exit.
const HEADLESS: [&str; 5] = ["--snap", "--tree", "--script", "--video", "--trace"];

/// Workers that nobody looks at.
const HIDDEN: [&str; 3] = ["--jvm", "--webview", "--thumbnail"];

fn main() -> ExitCode {
    sumiya_platform::prepare();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let result = match args.first().map(String::as_str) {
        // A file manager asks for the cover of a comic. On Windows a library does this.
        #[cfg(not(windows))]
        Some("--thumbnail") => {
            sumiya_thumbnails::thumbnail(&std::env::args_os().skip(2).collect::<Vec<_>>())
        }
        // Hidden: the application starts itself again to keep extensions apart.
        Some("--jvm") => sumiya_services::jvm_worker(),
        // The window of a manual check of a site. Elsewhere it is a program of its own.
        #[cfg(windows)]
        Some("--webview") => sumiya_webview::run(),
        Some(command) if sumiya_cli::is_command(command) => return sumiya_cli::run(&args),
        _ => window(&args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            tell(&e);
            ExitCode::FAILURE
        }
    }
}

/// Without a window yet, the only way to say that something went wrong.
fn tell(e: &Error) {
    let hidden =
        std::env::args().any(|a| HIDDEN.contains(&a.as_str()) || HEADLESS.contains(&a.as_str()));
    if !hidden {
        sumiya_platform::alert(&format!("{}\n\n{e:#}", sumiya_i18n::error(e)));
    }
}

fn window(args: &[String]) -> Result<()> {
    let headless = args.iter().any(|a| HEADLESS.contains(&a.as_str()));
    // Do not open an unattended window when a build without Rune's tools is
    // accidentally used for a screenshot or a scripted benchmark.
    sumiya_core::ensure!(
        !headless || cfg!(feature = "headless"),
        Unsupported,
        "Rune tooling is not enabled; build sumiya with --features headless"
    );
    // Tests, measures and `cargo run` read what the window says.
    let watched =
        headless || cfg!(debug_assertions) || std::env::var_os("MANGA_MEASURE_UI").is_some();
    if !watched && sumiya_platform::leave_terminal()? {
        return Ok(());
    }
    let root = sumiya_services::locate()?;
    // Asked before an update moves the file away: on Linux the answer follows it.
    let program = std::env::current_exe()?;
    if !headless {
        if let Err(e) = sumiya_platform::identify() {
            eprintln!("{e:#}");
        }
        // One process for each profile. A portable copy runs beside the installed one.
        let mut folder = root.to_string_lossy().into_owned();
        if cfg!(windows) {
            folder = folder.to_lowercase();
        }
        let profile = sumiya_core::digest(folder.as_bytes());
        if !sumiya_ui::single_instance(&format!("{APP_ID}.{}", &profile[..12])) {
            return Ok(());
        }
    }
    if !headless && let Some(applied) = sumiya_services::swap_pending()? {
        // The files are the new ones now, but this process still runs from the old.
        eprintln!("{} → {}", applied.from, applied.to);
        std::process::Command::new(program).args(args).spawn()?;
        return Ok(());
    }
    let paths = sumiya_services::profile(root)?;
    let log = logs::init(&LogConfig {
        dir: paths.logs(),
        level: "info".to_owned(),
        name: "sumiya",
    })?;
    let app = App::open(paths)?;
    let settings = app.settings();
    logs::set_level(&settings.diagnostics.level);
    logs::set_keep_days(settings.diagnostics.keep_days);
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        opened_ms = sumiya_platform::uptime().as_millis() as u64,
        "started"
    );
    *open() = Some((app.clone(), log));
    sumiya_ui::run(
        app,
        Start {
            first: first_route(&settings),
            request: if headless {
                Request::default()
            } else {
                Request::current()
            },
            headless,
            last: leave,
        },
    );
    // Only without a window. With one the process ended right after `leave`.
    leave();
    Ok(())
}

/// What has to be closed in order, kept here because closing happens in a plain function.
fn open() -> MutexGuard<'static, Option<(App, LogGuard)>> {
    static OPEN: Mutex<Option<(App, LogGuard)>> = Mutex::new(None);
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}
/// The last thing the process does. The windows are gone already.
fn leave() {
    let Some((app, log)) = open().take() else {
        return;
    };
    let start = Instant::now();
    if !app.shutdown() {
        tracing::warn!("some work had to be cut short");
    }
    let saved = start.elapsed().as_millis() as u64;
    // Nothing of the profile is in use any more: Sumiya can be opened again, even while
    // this process waits for the graphics driver.
    sumiya_ui::release_instance();
    if !app.leave_card() {
        tracing::warn!("the graphics card was still busy");
    }
    let ms = start.elapsed().as_millis() as u64;
    tracing::info!(saved, ms, "stopped");
    drop(log);
}

/// `MANGA_SCREEN` chooses the first screen: tests, screenshots and measures use it.
fn first_route(settings: &Settings) -> Route {
    let wanted = std::env::var("MANGA_SCREEN").unwrap_or_default();
    let (name, value) = wanted.split_once('/').unwrap_or((&wanted, ""));
    let id = value.parse::<i64>().unwrap_or(0);
    match name {
        "home" => Route::Home,
        "library" => Route::Library,
        "manga" => Route::Manga(MangaId(id)),
        "read" => Route::Read(Reading {
            chapter: ChapterId(id),
            at: At::Resume,
        }),
        "history" => Route::History,
        "updates" => Route::Updates,
        "discover" => Route::Discover,
        "search" => Route::Search(value.to_owned()),
        "sources" => Route::Sources,
        "source" => Route::Source(SourceId(id)),
        "extensions" => Route::Extensions,
        "downloads" => Route::Downloads,
        "statistics" => Route::Statistics,
        "collections" => Route::Collections,
        "collection" => Route::Collection(CollectionId(id)),
        "marks" => Route::Marks,
        "settings" => Route::Settings(sumiya_ui::settings_section(value)),
        _ => sumiya_ui::usual_route(settings),
    }
}
