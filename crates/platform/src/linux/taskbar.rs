//! The signal docks and taskbars listen to: Plasma, the Ubuntu dock, Dash to Dock, Cinnamon.
//! It names the desktop entry, so nothing shows before that is registered.
use super::bus::{self, Bus};
use crate::{APP_ID, Progress};
use rune_dbus::{Connection, Value, VarDict};
use sumiya_core::Result;

pub struct Button(Connection);
impl Button {
    pub fn new() -> Result<Self> {
        // Docks forget what a program said when its connection ends.
        Bus::Session.alone().map(Self)
    }
    pub fn show(&self, progress: Progress) -> Result<()> {
        self.0
            .emit_signal(
                None,
                "/com/sumiya/MangaReader",
                "com.canonical.Unity.LauncherEntry",
                "Update",
                &(format!("application://{APP_ID}.desktop"), said(progress)),
            )
            .map_err(|e| bus::failed(e, "taskbar"))
    }
}
fn said(progress: Progress) -> VarDict {
    let (visible, part, urgent) = match progress {
        Progress::None => (false, 0, false),
        // There is no way to say "working, who knows how long".
        Progress::Busy => (true, 0, false),
        Progress::Running(part) | Progress::Paused(part) => (true, part, false),
        Progress::Failed(part) => (true, part, true),
    };
    VarDict::from([
        ("progress-visible".to_owned(), Value::Bool(visible)),
        (
            "progress".to_owned(),
            Value::F64(f64::from(part.min(1000)) / 1000.),
        ),
        ("urgent".to_owned(), Value::Bool(urgent)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn amounts() {
        assert_eq!(said(Progress::Running(250))["progress"], Value::F64(0.25));
        assert_eq!(said(Progress::Failed(2000))["progress"], Value::F64(1.));
        assert_eq!(said(Progress::Failed(1))["urgent"], Value::Bool(true));
        assert_eq!(said(Progress::None)["progress-visible"], Value::Bool(false));
    }
}
