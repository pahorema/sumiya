//! The bar on the taskbar button. Rune shows badges and an endless bar; how far a download
//! has come needs this.
use crate::os;
use std::sync::{
    Mutex, PoisonError,
    mpsc::{Sender, channel},
};

/// Amounts are thousandths. [`Taskbar`] shows them on the button of the application.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Progress {
    #[default]
    None,
    /// Working, with no known end.
    Busy,
    Running(u16),
    Paused(u16),
    Failed(u16),
}
impl Progress {
    pub fn running(done: u64, total: u64) -> Self {
        if total == 0 {
            return Self::Busy;
        }
        let part = u128::from(done.min(total)) * 1000 / u128::from(total);
        Self::Running(part as u16)
    }
}

#[derive(Default)]
struct State {
    shown: Progress,
    worker: Option<Sender<Progress>>,
}

/// Cheap until something is shown: only then a thread starts, asleep between changes.
#[derive(Default)]
pub struct Taskbar(Mutex<State>);
impl Taskbar {
    /// Returns at once. Equal values cost nothing, so it can follow every event.
    pub fn set(&self, progress: Progress) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.shown == progress {
            return;
        }
        state.shown = progress;
        let worker = state.worker.get_or_insert_with(|| {
            let (send, receive) = channel();
            let run = move || {
                let button = match os::taskbar::Button::new() {
                    Ok(button) => button,
                    Err(e) => return tracing::warn!("taskbar: {e}"),
                };
                while let Ok(mut next) = receive.recv() {
                    // Only the newest matters.
                    while let Ok(newer) = receive.try_recv() {
                        next = newer;
                    }
                    if let Err(e) = button.show(next) {
                        tracing::debug!("taskbar: {e}");
                    }
                }
            };
            if let Err(e) = std::thread::Builder::new()
                .name("taskbar".into())
                .spawn(run)
            {
                tracing::warn!("taskbar: {e}");
            }
            send
        });
        let _ = worker.send(progress);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parts_of_a_whole() {
        assert_eq!(Progress::running(0, 0), Progress::Busy);
        assert_eq!(Progress::running(1, 3), Progress::Running(333));
        assert_eq!(Progress::running(9, 3), Progress::Running(1000));
        assert_eq!(
            Progress::running(u64::MAX / 2, u64::MAX),
            Progress::Running(499)
        );
    }
    #[test]
    fn works_without_a_window() {
        let bar = Taskbar::default();
        bar.set(Progress::None);
        assert!(bar.0.lock().unwrap().worker.is_none());
        bar.set(Progress::Running(500));
        bar.set(Progress::None);
    }
}
