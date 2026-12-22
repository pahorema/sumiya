use super::sys::{self, Win};
use crate::Power;
use std::{
    os::windows::io::AsRawHandle,
    process::Child,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use sumiya_core::Result;
use windows::Win32::Foundation::HANDLE;

const NO_BATTERY: u8 = 128;
const CHARGING: u8 = 8;
const UNKNOWN: u8 = 255;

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

pub struct Watch {
    saver: Arc<AtomicU32>,
    _watch: sys::power::Watch,
}
impl Watch {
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
    pub fn current(&self) -> Power {
        merged(&self.saver)
    }
}
fn merged(level: &AtomicU32) -> Power {
    let mut now = power();
    now.saver |= level.load(Ordering::Relaxed) > 0;
    now
}

pub fn idle() -> Option<Duration> {
    sys::power::idle()
}
pub fn throttle_thread(on: bool) -> Result<()> {
    sys::power::throttle_thread(on).note("thread efficiency mode")
}
pub fn throttle_process(process: &Child, on: bool) -> Result<()> {
    let handle = HANDLE(process.as_raw_handle());
    sys::power::throttle_process(handle, on).note("process efficiency mode")
}
