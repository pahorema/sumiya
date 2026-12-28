//! Sumiya on Android: what `crates/app` is on a computer. Everything it can do is in
//! `sumiya-services` and `sumiya-ui`, the same as there; the Kotlin half, in `java`, is what
//! `sumiya-platform` asks the framework through.
#![cfg(target_os = "android")]
#![forbid(unsafe_code)]

use std::sync::OnceLock;
use sumiya_core::Result;
use sumiya_diagnostics::{LogConfig, LogGuard, logs};
use sumiya_platform::{Launch, Request, activity};
use sumiya_services::{App, Profiles};
use sumiya_ui::Start;

/// The number Android compares: 1.2.3 is 10203. Without a higher one an update is refused.
const _: () = {
    let code = number(env!("CARGO_PKG_VERSION_MAJOR").as_bytes(), 0) * 10_000
        + number(env!("CARGO_PKG_VERSION_MINOR").as_bytes(), 0) * 100
        + number(env!("CARGO_PKG_VERSION_PATCH").as_bytes(), 0);
    let manifest = include_bytes!("../AndroidManifest.xml");
    let name = b"versionCode=\"";
    assert!(
        number(manifest, after(manifest, name)) == code,
        "AndroidManifest.xml has another versionCode"
    );
};
const fn number(text: &[u8], mut at: usize) -> u32 {
    let mut n = 0;
    while at < text.len() && text[at].is_ascii_digit() {
        n = n * 10 + (text[at] - b'0') as u32;
        at += 1;
    }
    n
}
/// Android reads the version from the manifest, everybody else from here.
const _: () = {
    let name = concat!("versionName=\"", env!("CARGO_PKG_VERSION"), "\"");
    after(include_bytes!("../AndroidManifest.xml"), name.as_bytes());
};
/// Where `text` goes on after `part`, which has to be there.
const fn after(text: &[u8], part: &[u8]) -> usize {
    let mut at = 0;
    while at + part.len() <= text.len() {
        let mut same = 0;
        while same < part.len() && text[at + same] == part[same] {
            same += 1;
        }
        if same == part.len() {
            return at + same;
        }
        at += 1;
    }
    panic!("AndroidManifest.xml has another version")
}

/// The services outlive the activity: Android takes the window away and gives another one
/// to the same process, where downloads and scans went on meanwhile.
static OPEN: OnceLock<App> = OnceLock::new();

/// Host serialises these calls on its services worker. A failed upgrade can be tried again.
fn prepare() -> bool {
    if OPEN.get().is_some() {
        return true;
    }
    match open() {
        Ok(app) => {
            let _ = OPEN.set(app);
            true
        }
        Err(e) => {
            eprintln!("{e:#}");
            sumiya_platform::alert(&format!("{}\n\n{e:#}", sumiya_i18n::error(&e)));
            false
        }
    }
}

fn open() -> Result<App> {
    sumiya_i18n::set_system_languages(activity::languages());
    let base = sumiya_services::locate()?;
    let paths = sumiya_services::profile(base.clone())?;
    static LOG: OnceLock<LogGuard> = OnceLock::new();
    if LOG.get().is_none() {
        let _ = LOG.set(logs::init(&LogConfig {
            dir: paths.logs(),
            level: "info".to_owned(),
            name: "sumiya",
        })?);
    }
    let app = match activity::next_profile()? {
        Some(id) => match Profiles::new(base).open_selected(&id, App::open_quietly) {
            Ok(app) => app,
            Err(e) => {
                tracing::warn!("switching profiles: {e:#}");
                let previous = App::open_quietly(paths)?;
                sumiya_platform::alert(&sumiya_i18n::t("profile-switch-failed"));
                previous
            }
        },
        None => App::open_quietly(paths)?,
    };
    Launch::set_profile(app.paths())?;
    if let Err(e) = app
        .database()
        .get("controller")
        .and_then(|buttons| buttons.map_or(Ok(()), activity::set_controller_map))
    {
        tracing::warn!("controller buttons: {e:#}");
    }
    activity::on_switch(close);
    app.start();
    let diagnostics = &app.settings().diagnostics;
    logs::set_level(&diagnostics.level);
    logs::set_keep_days(diagnostics.keep_days);
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        opened_ms = sumiya_platform::uptime().as_millis() as u64,
        "started"
    );
    Ok(app)
}

/// On Host's services worker, after any earlier notification actions and before
/// the handover window is allowed to start another process.
fn close() -> bool {
    let Some(app) = OPEN.get() else { return false };
    let saved = app.library().flush_progress();
    let stopped = app.shutdown();
    let downloads = activity::end_downloads();
    let clear = sumiya_platform::Toaster::new(sumiya_platform::APP_ID)
        .and_then(|toaster| toaster.remove_all());
    let shortcuts = sumiya_platform::clear_recent();
    let card = app.leave_card();
    let mut clean = stopped && card;
    for result in [saved, downloads, clear, shortcuts] {
        if let Err(e) = result {
            tracing::error!("closing profile: {e:#}");
            clean = false;
        }
    }
    clean
}

/// Runs on the thread of the activity each time a window is made, and returns at once.
fn start() {
    // A link may have opened another activity during shutdown. Its splash is
    // the handover text; nobody may use the old pools again.
    match activity::switching() {
        Ok(false) => {}
        Ok(true) => return,
        Err(e) => return sumiya_platform::alert(&e.to_string()),
    }
    // Rune installs the window in a thread-local host. Never wait here for a migration.
    let Some(app) = OPEN.get() else {
        if let Err(e) = activity::wait_for_services() {
            sumiya_platform::alert(&e.to_string());
        }
        return;
    };
    let first = sumiya_ui::usual_route(&app.settings());
    sumiya_ui::run(
        app.clone(),
        Start {
            first,
            request: Request::default(),
            headless: false,
            last: || {},
        },
    );
}

/// A receiver keeps the process alive until the write has finished, even on a cold start.
fn act(link: &str) -> bool {
    let Some(app) = OPEN.get() else {
        return false;
    };
    if !Launch::belongs_here(link) {
        activity::profile_mismatch(&sumiya_i18n::t("profile-other"));
        return false;
    }
    let result = match Launch::from_link(link) {
        Some(Launch::Save(ids)) => app.exec().block_on(app.download_from_notice(ids)),
        Some(Launch::MarkRead(ids)) => app.exec().block_on(app.mark_read(ids, true)),
        _ => return false,
    };
    result
        .inspect_err(|e| tracing::warn!("notification: {e:#}"))
        .is_ok()
}

sumiya_platform::android_services!(prepare, start, act);
rune::android_main!(start);
