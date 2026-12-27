//! Battery, energy saver, idle time.
use crate::os;
use serde::Serialize;
use std::time::Duration;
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

/// Reports changes for as long as it lives. On Android the first call runs on the thread
/// that asked. The callback must not drop the watch itself.
pub struct PowerWatch {
    _watch: os::power::Watch,
}
impl PowerWatch {
    /// `changed` is called right away with the current state, then on every change.
    pub fn new(changed: impl Fn(Power) + Send + Sync + 'static) -> Result<Self> {
        os::power::Watch::new(changed).map(|watch| Self { _watch: watch })
    }
}

/// Time since the last input anywhere in the session. `None` when the system cannot say.
pub fn idle_time() -> Option<Duration> {
    os::power::idle()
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
        assert_eq!(first.on_battery, power().on_battery);
        assert!(first.battery.is_none_or(|b| b <= 100));
        drop(watch);
        #[cfg(windows)]
        assert!(idle_time().is_some());
    }
}
