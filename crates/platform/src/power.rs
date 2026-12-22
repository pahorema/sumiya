//! Battery, energy saver, idle time, efficiency mode.
use crate::os;
use serde::Serialize;
use std::{process::Child, time::Duration};
use sumiya_core::Result;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Power {
    /// Percent; `None` on a computer without a battery.
    pub battery: Option<u8>,
    pub on_battery: bool,
    pub charging: bool,
    /// The energy saver of the system is on.
    pub saver: bool,
    /// What the system expects the battery to last.
    pub seconds_left: Option<u32>,
}

/// How things stand now. Nothing known counts as plugged in.
pub fn power() -> Power {
    os::power::power()
}

/// Reports changes for as long as it lives. The callback runs on a thread of its own and
/// must not drop the watch itself.
pub struct PowerWatch(os::power::Watch);
impl PowerWatch {
    /// `changed` is called right away with the current state, then on every change.
    pub fn new(changed: impl Fn(Power) + Send + Sync + 'static) -> Result<Self> {
        os::power::Watch::new(changed).map(Self)
    }
    /// Like [`power`], and aware of the energy saver of computers without a battery.
    pub fn current(&self) -> Power {
        self.0.current()
    }
}

/// Time since the last input anywhere in the session. `None` when the system cannot say.
pub fn idle_time() -> Option<Duration> {
    os::power::idle()
}

/// Mark the calling thread as background work: frugal cores, low clocks. Its priority
/// does not change, so locks it holds do not keep others waiting for long.
pub fn thread_efficiency(on: bool) -> Result<()> {
    os::power::throttle_thread(on)
}
/// The same for a whole process, such as a worker we started.
pub fn process_efficiency(process: &Child, on: bool) -> Result<()> {
    os::power::throttle_process(process, on)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn power_is_reported_at_once() {
        let (send, receive) = mpsc::channel();
        let watch = PowerWatch::new(move |p| {
            let _ = send.send(p);
        })
        .unwrap();
        // The state is announced right after the registration.
        let first = receive.recv_timeout(Duration::from_secs(5)).unwrap();
        println!("{first:?}, idle {:?}", idle_time());
        assert_eq!(first.on_battery, watch.current().on_battery);
        assert!(first.battery.is_none_or(|b| b <= 100));
        drop(watch);
        #[cfg(windows)]
        assert!(idle_time().is_some());
    }
    #[test]
    fn efficiency_mode_comes_and_goes() {
        std::thread::spawn(|| {
            thread_efficiency(true).unwrap();
            thread_efficiency(false).unwrap();
        })
        .join()
        .unwrap();
        let (program, arguments): (_, &[&str]) = if cfg!(windows) {
            ("cmd", &["/c", "ping -n 3 127.0.0.1 > nul"])
        } else {
            ("sleep", &["3"])
        };
        let mut child = std::process::Command::new(program)
            .args(arguments)
            .spawn()
            .unwrap();
        process_efficiency(&child, true).unwrap();
        process_efficiency(&child, false).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
