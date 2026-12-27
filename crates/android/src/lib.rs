//! Sumiya on Android: what `crates/app` is on a computer. Everything it can do is in
//! `sumiya-services` and `sumiya-ui`, the same as there; the Kotlin half, in `java`, is what
//! `sumiya-platform` asks the framework through.
#![cfg(target_os = "android")]
#![forbid(unsafe_code)]

use std::sync::{Mutex, PoisonError};
use sumiya_core::Result;
use sumiya_diagnostics::{LogConfig, LogGuard, logs};
use sumiya_platform::{Request, activity};
use sumiya_services::App;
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
static OPEN: Mutex<Option<(App, LogGuard)>> = Mutex::new(None);

fn open() -> Result<App> {
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((app, _)) = &*open {
        return Ok(app.clone());
    }
    sumiya_i18n::set_system_languages(activity::languages());
    let paths = sumiya_services::profile(sumiya_services::locate()?)?;
    let log = logs::init(&LogConfig {
        dir: paths.logs(),
        level: "info".to_owned(),
        name: "sumiya",
    })?;
    let app = App::open(paths)?;
    let diagnostics = &app.settings().diagnostics;
    logs::set_level(&diagnostics.level);
    logs::set_keep_days(diagnostics.keep_days);
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        opened_ms = sumiya_platform::uptime().as_millis() as u64,
        "started"
    );
    *open = Some((app.clone(), log));
    Ok(app)
}

/// Runs on the thread of the activity each time a window is made, and returns at once.
fn start() {
    match open() {
        Ok(app) => {
            let first = sumiya_ui::usual_route(&app.settings());
            sumiya_ui::run(
                app,
                Start {
                    first,
                    request: Request::default(),
                    headless: false,
                    last: || {},
                },
            );
        }
        Err(e) => {
            eprintln!("{e:#}");
            sumiya_platform::alert(&format!("{}\n\n{e:#}", sumiya_i18n::error(&e)));
        }
    }
}

rune::android_main!(start);
