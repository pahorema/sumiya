//! Battery, energy saver, idle time, efficiency mode.
use crate::sys::{self, Win};
use serde::Serialize;
use std::{
    os::windows::io::{AsHandle, AsRawHandle},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use sumiya_core::Result;
use windows::Win32::Foundation::HANDLE;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Power {
    /// Percent; `None` on a computer without a battery.
    pub battery: Option<u8>,
    pub on_battery: bool,
    pub charging: bool,
    /// The energy saver of Windows is on.
    pub saver: bool,
    /// What Windows expects the battery to last.
    pub seconds_left: Option<u32>,
}

const NO_BATTERY: u8 = 128;
const CHARGING: u8 = 8;
const UNKNOWN: u8 = 255;

/// How things stand now. Nothing known counts as plugged in.
pub fn power() -> Power {
    let Ok(s) = sys::power::status() else {
        return Power::default();
    };
    let battery = s.BatteryFlag != UNKNOWN && s.BatteryFlag & NO_BATTERY == 0;
    Power {
        battery: (battery && s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent),
        on_battery: s.ACLineStatus == 0,
        charging: battery && s.BatteryFlag & CHARGING != 0,
        saver: s.SystemStatusFlag == 1,
        seconds_left: (battery && s.BatteryLifeTime != u32::MAX).then_some(s.BatteryLifeTime),
    }
}

/// Reports changes for as long as it lives. The callback runs on a thread of Windows and
/// must not drop the watch itself.
pub struct PowerWatch {
    saver: Arc<AtomicU32>,
    _watch: sys::power::Watch,
}
impl PowerWatch {
    /// `changed` is called right away with the current state, then on every change.
    pub fn new(changed: impl Fn(Power) + Send + Sync + 'static) -> Result<Self> {
        let saver = Arc::new(AtomicU32::new(0));
        let level = saver.clone();
        let watch = sys::power::Watch::new(Arc::new(move |new| {
            if let Some(new) = new {
                level.store(new, Ordering::Relaxed);
            }
            changed(merged(&level));
        }))
        .note("power notifications")?;
        Ok(Self {
            saver,
            _watch: watch,
        })
    }
    /// Like [`power`], and aware of the energy saver of computers without a battery.
    pub fn current(&self) -> Power {
        merged(&self.saver)
    }
}
fn merged(level: &AtomicU32) -> Power {
    let mut now = power();
    now.saver |= level.load(Ordering::Relaxed) > 0;
    now
}

/// Time since the last input anywhere in the session. `None` when Windows cannot say.
pub fn idle_time() -> Option<Duration> {
    sys::power::idle()
}

/// Mark the calling thread as background work: frugal cores, low clocks. Its priority
/// does not change, so locks it holds do not keep others waiting for long.
pub fn thread_efficiency(on: bool) -> Result<()> {
    sys::power::throttle_thread(on).note("thread efficiency mode")
}
/// The same for a whole process, such as a worker we started.
pub fn process_efficiency(process: &impl AsHandle, on: bool) -> Result<()> {
    let handle = HANDLE(process.as_handle().as_raw_handle());
    sys::power::throttle_process(handle, on).note("process efficiency mode")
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
        // Windows announces every setting right after the registration.
        let first = receive.recv_timeout(Duration::from_secs(5)).unwrap();
        println!("{first:?}, idle {:?}", idle_time());
        assert_eq!(first.on_battery, watch.current().on_battery);
        assert!(first.battery.is_none_or(|b| b <= 100));
        drop(watch);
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
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping -n 3 127.0.0.1 > nul"])
            .spawn()
            .unwrap();
        process_efficiency(&child, true).unwrap();
        process_efficiency(&child, false).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
