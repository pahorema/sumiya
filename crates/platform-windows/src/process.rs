//! This process and how Windows sees it.
use crate::sys::{self, Win};
use std::{os::windows::process::CommandExt, path::Path, process::Stdio, time::Duration};
use sumiya_core::Result;

/// How Windows groups windows, notifications and the jump list. The same as version 0.2.
pub const APP_ID: &str = "Sumiya.MangaReader";

/// The process gets no console, not even a hidden one.
const DETACHED_PROCESS: u32 = 8;

/// Take the identity of the application. Call it before the first window opens.
pub fn identify() -> Result<()> {
    sys::process::identify(APP_ID).note("application identity")
}

/// Time since Windows created this process, loading included.
pub fn uptime() -> Duration {
    sys::process::age().unwrap_or_default()
}

/// Tell the reader why the application cannot start. Returns once they closed the box.
pub fn alert(text: &str) {
    sys::process::alert(text);
}

/// The executable is a console program, so that a shell waits for its commands; the manifest
/// keeps Windows from opening a console when it is started in any other way. The window has
/// no use for one: a terminal should be free again at once, and closing it should close
/// nothing else. True when a copy without a console has taken over and this one should end.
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

/// Add a file to the recent ones Windows keeps for the application. Not in incognito.
pub fn remember_file(path: &Path) -> Result<()> {
    sys::shell::add_recent(path, APP_ID).note("recent files")
}
/// Forget all of them.
pub fn clear_recent() -> Result<()> {
    sys::shell::clear_recent(APP_ID).note("recent files")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uptime_grows() {
        let first = uptime();
        assert!(first > Duration::ZERO && first < Duration::from_secs(3600));
        std::thread::sleep(Duration::from_millis(20));
        assert!(uptime() >= first + Duration::from_millis(15));
    }
}
