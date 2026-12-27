//! The battery and the energy saver, as `Host` hears of them.
use super::{
    activity::{self, Listener, Signal},
    sys::java,
};
use crate::Power;
use std::{sync::Arc, time::Duration};
use sumiya_core::Result;

/// Percent or -1, on battery, charging, saver, seconds left or -1.
pub fn power() -> Power {
    let said = java::texts("power", &[]).unwrap_or_default();
    let [battery, on_battery, charging, saver, left] = said.as_slice() else {
        return Power::default();
    };
    Power {
        battery: battery.parse().ok(),
        on_battery: on_battery == "1",
        charging: charging == "1",
        saver: saver == "1",
        seconds_left: left.parse().ok(),
    }
}

pub struct Watch {
    _listener: Listener,
}
impl Watch {
    pub fn new(changed: impl Fn(Power) + Send + Sync + 'static) -> Result<Self> {
        let changed = Arc::new(changed);
        let hear = changed.clone();
        let listener = activity::listen(move |signal| {
            if signal == Signal::Power {
                hear(power());
            }
        });
        changed(power());
        Ok(Self {
            _listener: listener,
        })
    }
}

/// Since the last touch in this application: no other is seen.
pub fn idle() -> Option<Duration> {
    let since = java::number("idle", &[]).ok()?;
    u64::try_from(since).ok().map(Duration::from_millis)
}
