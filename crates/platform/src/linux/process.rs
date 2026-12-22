pub use super::sys::start::prepare;
use super::{bus::Bus, recent};
use rune_dbus::{Value, VarDict};
use std::{
    io::IsTerminal,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use sumiya_core::Result;

/// Every window says itself which application it belongs to.
pub fn identify(_: &str) -> Result<()> {
    Ok(())
}

pub fn age() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // The name of the program, in brackets, may contain anything.
    let started: u64 = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    let ticks = rustix::param::clock_ticks_per_second();
    let started = Duration::from_nanos(started.checked_mul(1_000_000_000)? / ticks);
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    let now = Duration::new(now.tv_sec.try_into().ok()?, now.tv_nsec.try_into().ok()?);
    now.checked_sub(started)
}

/// The dialog of the desktop, or that of the other one, or a notification. Never nothing:
/// the caller also writes it to the terminal.
pub fn alert(text: &str) {
    let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_uppercase().contains("KDE"));
    let mut dialogs = [
        (
            "zenity",
            vec!["--error", "--no-markup", "--title", "Sumiya", "--text"],
        ),
        ("kdialog", vec!["--title", "Sumiya", "--error"]),
        ("xmessage", vec!["-center"]),
    ];
    if kde {
        dialogs.swap(0, 1);
    }
    for (program, arguments) in dialogs {
        let shown = Command::new(program)
            .args(arguments)
            .arg(text)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        // Closing the box in another way than with its button is not a failure to show it.
        if shown.is_ok_and(|status| matches!(status.code(), Some(0 | 1))) {
            return;
        }
    }
    let hints = VarDict::from([("urgency".to_owned(), Value::U8(2))]);
    let sent = Bus::Session.connect().and_then(|bus| {
        let what = ("Sumiya", 0u32, "dialog-error", "Sumiya", text);
        let (name, replaces, icon, title, body) = what;
        let none: &[&str] = &[];
        bus.call::<_, u32>(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(name, replaces, icon, title, body, none, hints, -1i32),
            super::bus::WAIT,
        )
        .map_err(|e| super::bus::failed(e, "notification"))
    });
    if let Err(e) = sent {
        tracing::warn!("no way to show a message: {e:#}");
    }
}

/// A copy started here without a terminal stands on its own. Without one from the start,
/// as from a menu, there is nothing to leave but the session of whoever started it.
pub fn leave_terminal() -> Result<bool> {
    let held = std::io::stdin().is_terminal()
        || std::io::stdout().is_terminal()
        || std::io::stderr().is_terminal();
    if !held {
        // Refused to the first process of a group, which has no terminal to lose.
        let _ = rustix::process::setsid();
        return Ok(false);
    }
    Command::new(std::env::current_exe()?)
        .args(std::env::args_os().skip(1))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(true)
}

pub fn remember_file(path: &Path, app_id: &str) -> Result<()> {
    recent::add(&recent::list(), path, app_id)
}
pub fn clear_recent(app_id: &str) -> Result<()> {
    recent::clear(&recent::list(), app_id)
}
