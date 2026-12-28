//! Android sends transitions, not states. Keep keys separate from the hat and analog
//! triggers: many controllers report the same control both ways.
use crate::pad::{PadBattery, Raw};
use std::collections::VecDeque;

/// Android KeyEvent numbers, in the order of the saved button map. The last two
/// bits, absent in XInput, stand for the digital triggers until the snapshot.
const KEYS: [(i32, u16); 16] = [
    (96, 0x1000),
    (97, 0x2000),
    (99, 0x4000),
    (100, 0x8000),
    (102, 0x0100),
    (103, 0x0200),
    (108, 0x0010),
    (109, 0x0020),
    (106, 0x0040),
    (107, 0x0080),
    (19, 1),
    (20, 2),
    (21, 4),
    (22, 8),
    (104, 0x0400),
    (105, 0x0800),
];
pub type ControllerMap = [u8; 14];
pub const DEFAULT_MAP: ControllerMap = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13];

#[derive(Default)]
struct Device {
    id: i32,
    keys: u16,
    motion: Raw,
}

/// Android's joystick axes are normalised. Remove only the flat zone reported by
/// this device and stretch the remaining travel, rather than applying Xbox slack too.
fn axis([v, flat]: [f32; 2]) -> f32 {
    if !(0. ..1.).contains(&flat) || v.abs() <= flat || !v.is_finite() {
        return 0.;
    }
    v.signum() * (v.abs().min(1.) - flat) / (1. - flat)
}
fn motion(values: [[f32; 2]; 8]) -> Raw {
    let [x, y, rx, ry, l, r, hx, hy] = values.map(axis);
    let stick = |v: f32| (v * 32767.).round() as i16;
    let trigger = |v: f32| (v * 255.).round() as u8;
    let hat = |v: f32, negative, positive| {
        if v < -0.5 {
            negative
        } else if v > 0.5 {
            positive
        } else {
            0
        }
    };
    Raw {
        left: (stick(x), stick(-y)),
        right: (stick(rx), stick(-ry)),
        triggers: (trigger(l), trigger(r)),
        buttons: hat(hx, 4, 8) | hat(hy, 1, 2),
    }
}
impl Device {
    fn snapshot(&self, mapping: &ControllerMap) -> Raw {
        let mut raw = self.motion;
        let pressed = self.keys | raw.buttons;
        raw.buttons = 0;
        for (i, &to) in mapping.iter().enumerate() {
            if pressed & KEYS[i].1 != 0 {
                raw.buttons |= KEYS[usize::from(to)].1;
            }
        }
        if self.keys & 0x0400 != 0 {
            raw.triggers.0 = 255;
        }
        if self.keys & 0x0800 != 0 {
            raw.triggers.1 = 255;
        }
        raw
    }
}
fn battery(percent: i64) -> PadBattery {
    match percent {
        0..=5 => PadBattery::Empty,
        6..=20 => PadBattery::Low,
        21..=60 => PadBattery::Medium,
        61..=100 => PadBattery::Full,
        _ => PadBattery::Unknown,
    }
}

type Snapshot = [Option<(i32, Raw)>; 4];
struct Hub {
    pads: [Option<Device>; 4],
    mapping: ControllerMap,
    changes: VecDeque<Snapshot>,
    wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}
impl Hub {
    const fn new() -> Self {
        Self {
            pads: [const { None }; 4],
            mapping: DEFAULT_MAP,
            changes: VecDeque::new(),
            wake: None,
        }
    }
    fn device(&mut self, id: i32) -> Option<&mut Device> {
        let index = self
            .pads
            .iter()
            .position(|p| p.as_ref().is_some_and(|p| p.id == id))
            .or_else(|| self.pads.iter().position(Option::is_none))?;
        Some(self.pads[index].get_or_insert_with(|| Device {
            id,
            ..Device::default()
        }))
    }
    fn connected(&mut self, id: i32, on: bool) {
        if on {
            self.device(id);
        } else if let Some(slot) = self
            .pads
            .iter_mut()
            .find(|p| p.as_ref().is_some_and(|p| p.id == id))
        {
            *slot = None;
        }
        self.send();
    }
    fn release(&mut self) {
        for slot in &mut self.pads {
            if let Some(pad) = slot {
                if pad.id < 0 {
                    *slot = None;
                } else {
                    pad.keys = 0;
                    pad.motion = Raw::default();
                }
            }
        }
        self.changes.clear();
        self.send();
    }
    fn key(&mut self, id: i32, code: i32, down: bool) -> bool {
        let Some(&(_, bit)) = KEYS.iter().find(|(k, _)| *k == code) else {
            return false;
        };
        if self.wake.is_none() {
            return false;
        }
        let pad = if down {
            self.device(id)
        } else {
            self.pads.iter_mut().flatten().find(|p| p.id == id)
        };
        let Some(pad) = pad else { return false };
        let before = pad.keys;
        if down {
            pad.keys |= bit;
        } else {
            pad.keys &= !bit;
        }
        if id < 0 && pad.keys == 0 {
            // Android's virtual keyboard can inject gamepad keys without a
            // physical device or a removal callback. Never poll it for power.
            self.connected(id, false);
        } else if before != pad.keys {
            self.send();
        }
        true
    }
    fn moved(&mut self, id: i32, raw: Raw) -> bool {
        if self.wake.is_none() {
            return false;
        }
        let Some(pad) = self.device(id) else {
            return false;
        };
        if pad.motion != raw {
            pad.motion = raw;
            self.send();
        }
        true
    }
    fn send(&mut self) {
        let Some(wake) = &self.wake else { return };
        // Even if a device floods the activity the last state, including rest, wins.
        if self.changes.len() == 64 {
            self.changes.pop_front();
        }
        self.changes.push_back(
            self.pads
                .each_ref()
                .map(|p| p.as_ref().map(|p| (p.id, p.snapshot(&self.mapping)))),
        );
        wake();
    }
}

#[cfg(target_os = "android")]
pub use delivery::*;
#[cfg(target_os = "android")]
mod delivery {
    use super::*;
    use crate::{
        os::sys::java::{self, Arg},
        pad::Source,
    };
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use sumiya_core::{Result, ensure};

    fn hub() -> MutexGuard<'static, Hub> {
        static HUB: Mutex<Hub> = Mutex::new(Hub::new());
        HUB.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(crate) fn connection(id: i32, on: bool) {
        hub().connected(id, on);
    }
    pub(crate) fn release() {
        hub().release();
    }
    pub(crate) fn key(id: i32, code: i32, down: bool) -> bool {
        hub().key(id, code, down)
    }
    pub(crate) fn moved(id: i32, axes: [[f32; 2]; 8]) -> bool {
        hub().moved(id, motion(axes))
    }

    pub fn controller_map() -> ControllerMap {
        hub().mapping
    }
    pub fn set_controller_map(mapping: ControllerMap) -> Result<()> {
        ensure!(
            mapping.iter().all(|&b| usize::from(b) < mapping.len()),
            Invalid,
            "unknown controller button"
        );
        hub().mapping = mapping;
        Ok(())
    }

    /// Only the visible reader owns the input stream. Readers in history keep
    /// their thread asleep, never stealing a press from the current one.
    pub struct Devices(Arc<dyn Fn() + Send + Sync>);
    impl Devices {
        pub fn watch(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
            Self(wake)
        }
        pub fn set_active(&self, active: bool) {
            let mut h = hub();
            if active {
                h.wake = Some(self.0.clone());
                h.release();
            } else if h.wake.as_ref().is_some_and(|w| Arc::ptr_eq(w, &self.0)) {
                h.wake = None;
                h.release();
            }
        }
    }
    impl Drop for Devices {
        fn drop(&mut self) {
            self.set_active(false);
        }
    }
    pub struct Places {
        current: Snapshot,
        listener: Arc<dyn Fn() + Send + Sync>,
    }
    impl Places {
        pub fn new(listener: Arc<dyn Fn() + Send + Sync>) -> Self {
            Self {
                current: [None; 4],
                listener,
            }
        }
    }
    impl Source for Places {
        const PUSHED: bool = true;
        fn advance(&mut self) -> bool {
            let mut h = hub();
            if !h
                .wake
                .as_ref()
                .is_some_and(|w| Arc::ptr_eq(w, &self.listener))
            {
                self.current = [None; 4];
                return false;
            }
            if let Some(next) = h.changes.pop_front() {
                self.current = next;
            }
            !h.changes.is_empty()
        }
        fn read(&self, slot: u32) -> Option<Raw> {
            self.current[slot as usize].map(|(_, raw)| raw)
        }
        fn physical(&self, slot: u32) -> bool {
            self.current[slot as usize].is_some_and(|(id, _)| id >= 0)
        }
        fn battery(&self, slot: u32) -> PadBattery {
            let Some((id, _)) = self.current[slot as usize] else {
                return PadBattery::Unknown;
            };
            battery(java::number("controllerBattery", &[Arg::Number(i64::from(id))]).unwrap_or(-1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pad::{PadButton, PadEvent, Tracker};
    use std::time::Instant;

    #[test]
    fn a_quick_tap_is_not_lost_and_unrelated_keys_pass_through() {
        let mut hub = Hub::new();
        assert!(!hub.key(2, 96, true));
        hub.wake = Some(std::sync::Arc::new(|| {}));
        for code in [4, 24, 25, 29, 66] {
            assert!(!hub.key(2, code, true));
        }
        hub.mapping.swap(0, 1);
        assert!(hub.key(2, 96, true));
        assert!(hub.key(2, 96, true));
        assert!(hub.key(2, 96, false));
        let mut tracker = Tracker::default();
        let mut events = Vec::new();
        for sample in hub.changes {
            tracker.update(sample[0].unwrap().1, Instant::now(), &mut |e| {
                events.push(e)
            });
        }
        assert_eq!(
            events,
            [
                PadEvent::Pressed {
                    button: PadButton::B,
                    repeat: false
                },
                PadEvent::Released(PadButton::B)
            ]
        );
    }
    #[test]
    fn a_virtual_or_late_key_release_does_not_leave_a_device_to_poll() {
        let mut hub = Hub::new();
        hub.wake = Some(std::sync::Arc::new(|| {}));
        assert!(hub.key(-1, 96, true));
        assert!(hub.key(-1, 96, false));
        assert!(!hub.key(12, 97, false));
        assert!(hub.pads.iter().all(Option::is_none));
        assert!(hub.changes.back().unwrap().iter().all(Option::is_none));
    }
    #[test]
    fn calibrated_motion_and_digital_keys_coexist_until_both_let_go() {
        let mut hub = Hub::new();
        hub.wake = Some(std::sync::Arc::new(|| {}));
        hub.connected(4, true);
        hub.key(4, 19, true);
        hub.key(7, 105, true);
        let state = |h: &Hub, i: usize| h.changes.back().unwrap()[i].unwrap().1;
        let mut axes = [[0.; 2]; 8];
        axes[0] = [0.2, 0.2];
        axes[1] = [-0.6, 0.2];
        axes[2] = [-1., 0.1];
        axes[3] = [1., 0.];
        axes[4] = [0.55, 0.1];
        axes[6] = [1., 0.];
        axes[7] = [-1., 0.];
        hub.moved(4, motion(axes));
        assert_eq!(
            state(&hub, 0),
            Raw {
                left: (0, 16384),
                right: (-32767, -32767),
                triggers: (128, 0),
                buttons: 9
            }
        );
        assert_eq!(state(&hub, 1).triggers, (0, 255));
        hub.key(4, 19, false);
        assert_eq!(state(&hub, 0).buttons, 9);
        hub.connected(4, false);
        assert!(hub.changes.back().unwrap()[0].is_none());
        assert_eq!(state(&hub, 1).triggers, (0, 255));
        hub.release();
        assert_eq!(state(&hub, 1), Raw::default());
        assert_eq!(
            (battery(-1), battery(12), battery(90)),
            (PadBattery::Unknown, PadBattery::Low, PadBattery::Full)
        );
    }
}
