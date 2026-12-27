use super::sys::{self, Win};
use std::{os::windows::process::CommandExt, path::Path, process::Stdio, time::Duration};
use sumiya_core::Result;

/// The process gets no console, not even a hidden one.
const DETACHED_PROCESS: u32 = 8;

pub fn identify(app_id: &str) -> Result<()> {
    sys::process::identify(app_id).note("application identity")
}
pub fn refresh_time_zone() {}
pub fn age() -> Option<Duration> {
    sys::process::age().ok()
}
pub fn alert(text: &str) {
    sys::process::alert(text);
}

/// The executable is a console program, so that a shell waits for its commands; the manifest
/// keeps Windows from opening a console when it is started in any other way.
pub fn leave_terminal() -> Result<bool> {
    match sys::process::on_console() {
        0 => Ok(false),
        // A console made for this process alone, as Windows did before 24H2.
        1 => {
            sys::process::leave_console();
            Ok(false)
        }
        _ => {
            sys::process::keep_pipes();
            std::process::Command::new(std::env::current_exe()?)
                .args(std::env::args_os().skip(1))
                .creation_flags(DETACHED_PROCESS)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            Ok(true)
        }
    }
}

pub fn remember_file(path: &Path, app_id: &str) -> Result<()> {
    sys::shell::add_recent(path, app_id).note("recent files")
}
pub fn clear_recent(app_id: &str) -> Result<()> {
    sys::shell::clear_recent(app_id).note("recent files")
}
