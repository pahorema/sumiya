//! The Rune interface.
//!
//! [`state`] is the shared state and navigation, [`shell`] the frame of the window,
//! [`kit`] the controls, [`screens`] the pages, [`reader`] the reader.
#![forbid(unsafe_code)]

mod brand;
mod commands;
mod covers;
mod desktop;
mod files;
mod icons;
mod kit;
mod overlay;
mod palette;
mod reader;
mod screens;
mod shell;
mod state;
mod system;
mod theme;

pub use rune::{release_instance, single_instance};
pub use screens::settings_section;
pub use state::{At, Reading, Route, Ui};

use rune::{AppSpec, Key, KeyEvent, Tx};
use sumiya_core::Settings;
use sumiya_platform::Request;
use sumiya_services::App;

#[cfg(not(any(windows, target_os = "android")))]
const ICON: &[u8] = include_bytes!("../../app/assets/sumiya-256.png");

/// Where to start when nothing else was requested.
pub fn usual_route(settings: &Settings) -> Route {
    if settings.library.start_home {
        Route::Home
    } else {
        Route::Library
    }
}

/// How the application starts.
pub struct Start {
    pub first: Route,
    /// What the command line asks for.
    pub request: Request,
    /// Draw to a file instead of a window; the flags come from the command line.
    pub headless: bool,
    /// Runs once every window has closed. The process ends right after it: with a window
    /// [`run`] never returns. Android ends processes by itself, and there it does.
    pub last: fn(),
}

fn key(ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
    ui.enter(tx.window_key());
    if e.key == Key::Escape && ui.dismiss() {
        return true;
    }
    if ui.window().overlays.busy() {
        return false;
    }
    if ui.with_current(|screen, ui| screen.key(ui, e, tx)) == Some(true) {
        return true;
    }
    // Android's Back.
    if e.key == Key::Escape && theme::is_mobile() && ui.can_go(false) {
        ui.step(false);
        return true;
    }
    if tx.text_focused() && !(e.mods.cmd || e.mods.alt || matches!(e.key, Key::Function(_))) {
        return false;
    }
    commands::dispatch(ui, e, tx)
}
fn poll(ui: &mut Ui, _now: f64, tx: &mut Tx) -> bool {
    ui.poll(tx)
}
fn focus(ui: &mut Ui, on: bool, tx: &mut Tx) {
    ui.enter(tx.window_key());
    ui.window_mut().focused = on;
    if on {
        ui.app.refresh_time_zone();
    }
    ui.with_current(|screen, ui| screen.focus(ui, on));
}

/// Runs until the last window closes, and then ends the process: see [`Start::last`].
pub fn run(app: App, start: Start) {
    let budget = app.budgets().textures;
    #[cfg(all(unix, not(target_os = "android")))]
    let exec = app.exec().clone();
    sumiya_renderer::Textures::set_budget(budget);
    let Start {
        first,
        request,
        headless,
        last,
    } = start;
    if !headless && system::HAS_WINDOWS {
        rune::fast_exit(last);
    }
    // The one Explorer shows, from the resources of the executable.
    #[cfg(windows)]
    rune::set_app_icon_resource(1);
    // The desktop entry has the same one; it need not be registered.
    #[cfg(not(any(windows, target_os = "android")))]
    {
        rune::set_app_id(sumiya_platform::APP_ID);
        if let Err(e) = rune::set_app_icon(ICON) {
            tracing::warn!("{e}");
        }
    }
    // Windows waits for the graphics card before it shows a window that lets the desktop
    // through. Any other is painted at once, and handed to the card when that is ready.
    let clear = shell::is_clear(&app.settings().appearance);
    shell::CLEAR.set(clear);
    let window = AppSpec::without_init("Sumiya", (1360., 880.), shell::view);
    let window = AppSpec {
        on_key: Some(key),
        setup: Some(|ui: &mut Ui, wake| ui.setup(wake)),
        poll: Some(poll),
        min_size: Some((720., 520.)),
        ..window
    };
    let window = window
        .with_init(move || Ui::new(app, first, headless))
        .window_key(state::MAIN)
        .titlebar(crate::theme::titlebar())
        .tab_visits_controls(true)
        .window_options(rune::WindowOptions::default().transparent(clear))
        .prewarm_shaders(sumiya_renderer::prewarm())
        .turn_scope_with_key(|ui: &mut Ui, key| ui.enter(key), |_, _| {})
        .on_focus(focus)
        .on_clock_change(reader::clock_changed)
        // A second start hands over its command line and leaves.
        .on_open_args(|ui: &mut Ui, start, tx| {
            ui.requested(Request::parse(start.args(), start.cwd()), tx);
        })
        .on_close(|ui: &mut Ui, tx| ui.closed(tx))
        .on_quit(|ui: &mut Ui, _| ui.quitting())
        .on_frame_encoded(|frame| {
            if frame.outcome() == rune::FrameOutcome::Drawn
                && let (Some(update), Some(encode)) = (frame.update_ms(), frame.encode_ms())
            {
                let ms = (update + encode).max(0.);
                sumiya_diagnostics::Metric::Frame
                    .record(std::time::Duration::from_secs_f64(ms / 1000.));
                // Longer than the screen shows one image.
                if frame.refresh_hz().is_some_and(|hz| ms > 1000. / hz) {
                    sumiya_diagnostics::Counter::FrameLate.add(1);
                }
            }
        });
    let closing = window.handle();
    let window = window
        .on_frame_drawn(move |window| {
            if let Some(pressed) = window.state.turned.take() {
                sumiya_diagnostics::Metric::PageTurn.record(pressed.elapsed());
            }
            let loaded = window.state.drawn();
            #[cfg(target_os = "android")]
            window.state.app.first_picture();
            if loaded && std::env::var("MANGA_MEASURE_UI").is_ok_and(|v| v == "start") {
                println!("start,{}", sumiya_platform::uptime().as_millis());
                closing.quit();
            }
        })
        .keep_running()
        .release_gpu_when_closed();
    let window = if clear {
        window.window_backdrop(shell::MATERIAL)
    } else {
        window
    };
    let window = system::window(window);
    let window = if headless {
        window
    } else {
        reader::measure::attach(window)
    };
    #[cfg(all(unix, not(target_os = "android")))]
    if !headless {
        let handle = window.handle();
        exec.spawn(async move {
            match sumiya_exec::Exec::told_to_end().await {
                Ok(()) => handle.quit(),
                Err(e) => tracing::warn!("signals: {e:#}"),
            }
        });
    }
    if !headless {
        let handle = window.handle();
        system::follow(handle.clone());
        handle.clone().update(move |ui, tx| {
            ui.desktop.handle = Some(handle);
            ui.opened();
            ui.app.confirm_version();
            for launch in request.launches {
                ui.launch(launch, tx, false);
            }
        });
    }
    window.run();
}

/// The language belongs to the whole process: tests that read texts take turns.
#[cfg(test)]
pub(crate) fn speak(tag: &str) -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    sumiya_i18n::set_language(tag);
    turn
}

#[cfg(test)]
pub(crate) fn test_window(first: Route, test: impl FnOnce(&mut rune::Runtime<Ui>)) {
    let _turn = speak("en");
    let dir = tempfile::tempdir().unwrap();
    let app = App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
    app.change_settings(|s| {
        s.language = "en".into();
        s.appearance.motion = sumiya_core::Motion::Reduced;
    });
    let mut window = rune::Runtime::new(
        Ui::new(app.clone(), first, true),
        shell::view,
        (1440., 960.),
        rune::Env::new(true, 1.),
    );
    window.poll = Some(poll);
    test(&mut window);
    app.shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_can_be_the_first_page() {
        let mut settings = Settings::default();
        settings.library.start_home = false;
        assert_eq!(usual_route(&settings), Route::Library);
        settings.library.start_home = true;
        assert_eq!(usual_route(&settings), Route::Home);
    }
}
