//! This process and how the system sees it.
use crate::os;
use std::{path::Path, time::Duration};
use sumiya_core::Result;

/// How the system groups windows, notifications and recent files; on Linux also the name of
/// the desktop entry. The same as version 0.2.
pub const APP_ID: &str = "Sumiya.MangaReader";

/// The first thing the program does, before it has a second thread.
pub fn prepare() {
    #[cfg(target_os = "linux")]
    os::process::prepare();
}

/// Take the identity of the application. Call it before the first window opens.
pub fn identify() -> Result<()> {
    os::process::identify(APP_ID)
}

/// Time since the system created this process, loading included.
pub fn uptime() -> Duration {
    os::process::age().unwrap_or_default()
}

/// Tell the reader why the application cannot start. Returns once they closed the box.
pub fn alert(text: &str) {
    os::process::alert(text);
}

/// The window has no use for the terminal it was started from: that one should be free again
/// at once, and closing it should close nothing else. True when a copy without a terminal
/// has taken over and this one should end.
pub fn leave_terminal() -> Result<bool> {
    os::process::leave_terminal()
}

/// Add a file to the recent ones the system keeps for the application. Not in incognito.
pub fn remember_file(path: &Path) -> Result<()> {
    os::process::remember_file(path, APP_ID)
}
/// Forget all of them.
pub fn clear_recent() -> Result<()> {
    os::process::clear_recent(APP_ID)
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
