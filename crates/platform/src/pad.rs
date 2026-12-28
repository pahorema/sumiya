//! Game controllers.
//!
//! One thread asks the controllers for their state, because Windows has no other way, but
//! only while a window of ours is active and a controller is there. Otherwise it sleeps
//! until the system says a device came or went.
use crate::os;
#[cfg(all(test, not(target_os = "android")))]
#[path = "android/pad.rs"]
mod android;
use std::{
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::JoinHandle,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PadButton {
    Up,
    Down,
    Left,
    Right,
    Start,
    Back,
    LeftStick,
    RightStick,
    LeftShoulder,
    RightShoulder,
    A,
    B,
    X,
    Y,
}
impl PadButton {
    /// The bits Windows uses, and what the names of other systems become.
    const BITS: [(Self, u16); 14] = [
        (Self::Up, 0x0001),
        (Self::Down, 0x0002),
        (Self::Left, 0x0004),
        (Self::Right, 0x0008),
        (Self::Start, 0x0010),
        (Self::Back, 0x0020),
        (Self::LeftStick, 0x0040),
        (Self::RightStick, 0x0080),
        (Self::LeftShoulder, 0x0100),
        (Self::RightShoulder, 0x0200),
        (Self::A, 0x1000),
        (Self::B, 0x2000),
        (Self::X, 0x4000),
        (Self::Y, 0x8000),
    ];
    /// Holding a direction repeats it, like a key.
    const fn repeats(self) -> bool {
        matches!(self, Self::Up | Self::Down | Self::Left | Self::Right)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PadBattery {
    #[default]
    Unknown,
    Wired,
    Empty,
    Low,
    Medium,
    Full,
}

/// Sticks and triggers with the slack around their rest position taken away.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sticks {
    /// -1 to 1; right and up are positive.
    pub left: (f32, f32),
    pub right: (f32, f32),
    /// 0 to 1, left and right.
    pub triggers: (f32, f32),
}
impl Sticks {
    pub fn at_rest(&self) -> bool {
        *self == Self::default()
    }
    fn far_from(&self, other: &Self) -> bool {
        let pairs = [
            (self.left, other.left),
            (self.right, other.right),
            (self.triggers, other.triggers),
        ];
        pairs
            .iter()
            .any(|(a, b)| (a.0 - b.0).abs() > 0.01 || (a.1 - b.1).abs() > 0.01)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PadEvent {
    Connected(PadBattery),
    Disconnected,
    Battery(PadBattery),
    /// `repeat` is set while a direction is held.
    Pressed {
        button: PadButton,
        repeat: bool,
    },
    Released(PadButton),
    /// New positions. They hold until the next event, so scrolling goes on at this speed
    /// by itself; a return to rest is always reported.
    Moved(Sticks),
}

/// What Windows reports, untouched, and what other systems are translated into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Raw {
    pub buttons: u16,
    pub triggers: (u8, u8),
    pub left: (i16, i16),
    pub right: (i16, i16),
}

/// Slack of the two sticks and of the triggers, as Microsoft recommends.
const LEFT_SLACK: f32 = 7849.;
const RIGHT_SLACK: f32 = 8689.;
const TRIGGER_SLACK: f32 = 30.;
const REPEAT_AFTER: Duration = Duration::from_millis(420);
const REPEAT_EVERY: Duration = Duration::from_millis(110);

/// Removes the slack as a circle, so that diagonals are not slower, and stretches what
/// is left over the whole range, so that movement starts gently.
fn stick((x, y): (i16, i16), slack: f32) -> (f32, f32) {
    const FULL: f32 = 32767.;
    let (x, y) = (f32::from(x).max(-FULL), f32::from(y).max(-FULL));
    let length = x.hypot(y);
    if length <= slack {
        return (0., 0.);
    }
    let scale = ((length - slack) / (FULL - slack)).min(1.) / length;
    (x * scale, y * scale)
}
fn trigger(value: u8) -> f32 {
    ((f32::from(value) - TRIGGER_SLACK) / (255. - TRIGGER_SLACK)).max(0.)
}

/// Turns states into events. Knows nothing of threads or systems.
#[derive(Default)]
struct Tracker {
    /// An event source can already have removed the device's own dead zone.
    calibrated: bool,
    buttons: u16,
    sticks: Sticks,
    /// When each held direction repeats next.
    repeat: [Option<Instant>; 4],
}
impl Tracker {
    fn update(&mut self, raw: Raw, now: Instant, out: &mut impl FnMut(PadEvent)) {
        for (i, (button, bit)) in PadButton::BITS.into_iter().enumerate() {
            let (was, is) = (self.buttons & bit != 0, raw.buttons & bit != 0);
            if is && !was {
                out(PadEvent::Pressed {
                    button,
                    repeat: false,
                });
                if button.repeats() {
                    self.repeat[i] = Some(now + REPEAT_AFTER);
                }
            } else if was && !is {
                out(PadEvent::Released(button));
                if button.repeats() {
                    self.repeat[i] = None;
                }
            } else if is
                && button.repeats()
                && let Some(due) = self.repeat[i]
                && now >= due
            {
                out(PadEvent::Pressed {
                    button,
                    repeat: true,
                });
                self.repeat[i] = Some(now + REPEAT_EVERY);
            }
        }
        self.buttons = raw.buttons;
        let sticks = if self.calibrated {
            Sticks {
                left: stick(raw.left, 0.),
                right: stick(raw.right, 0.),
                triggers: (
                    f32::from(raw.triggers.0) / 255.,
                    f32::from(raw.triggers.1) / 255.,
                ),
            }
        } else {
            Sticks {
                left: stick(raw.left, LEFT_SLACK),
                right: stick(raw.right, RIGHT_SLACK),
                triggers: (trigger(raw.triggers.0), trigger(raw.triggers.1)),
            }
        };
        if sticks.far_from(&self.sticks) || (sticks.at_rest() && !self.sticks.at_rest()) {
            self.sticks = sticks;
            out(PadEvent::Moved(sticks));
        }
    }
    /// Let go of everything: the window is no longer active or the controller is gone.
    fn release(&mut self, now: Instant, out: &mut impl FnMut(PadEvent)) {
        self.update(Raw::default(), now, out);
    }
    fn busy(&self) -> bool {
        self.buttons != 0 || !self.sticks.at_rest()
    }
}

struct State {
    active: bool,
    release: bool,
    stop: bool,
    /// How many more times to look for controllers in empty places. Asking about an empty
    /// place is slow, and a new controller needs a moment before it answers.
    probes: u8,
}
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    #[cfg(test)]
    polls: std::sync::atomic::AtomicU32,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.wake.notify_all();
    }
}

#[cfg(any(not(target_os = "android"), test))]
const PROBES: u8 = 5;
const PROBE_EVERY: Duration = Duration::from_millis(400);
/// While something is held, and while nothing is.
const POLL_BUSY: Duration = Duration::from_millis(8);
const POLL_CALM: Duration = Duration::from_millis(16);
const BATTERY_EVERY: Duration = Duration::from_secs(60);

/// Reads the state of a place, and its battery.
pub(crate) trait Source: Send + 'static {
    /// The activity delivers changes, including a press and release between two reads.
    const PUSHED: bool = false;
    /// Take one snapshot, returning whether another is already waiting.
    fn advance(&mut self) -> bool {
        false
    }
    fn read(&self, slot: u32) -> Option<Raw>;
    /// Virtual input streams have no battery and do not announce a connection.
    fn physical(&self, _: u32) -> bool {
        true
    }
    fn battery(&self, slot: u32) -> PadBattery;
}

/// Listens to every controller for as long as it lives. Starts inactive.
pub struct Pads {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    _devices: Option<os::pad::Devices>,
}
impl Pads {
    /// `sink` runs on the controller thread.
    pub fn new(sink: impl FnMut(PadEvent) + Send + 'static) -> sumiya_core::Result<Self> {
        Self::with(
            |shared| {
                #[cfg(target_os = "android")]
                {
                    let wake = Arc::new(move || shared.change(|s| s.probes = 1));
                    (
                        os::pad::Places::new(wake.clone()),
                        Some(os::pad::Devices::watch(wake)),
                    )
                }
                #[cfg(not(target_os = "android"))]
                {
                    let devices = os::pad::Devices::watch(Arc::new(move || {
                        shared.change(|s| s.probes = PROBES);
                    }));
                    if devices.is_none() {
                        tracing::warn!("controllers plugged in later will not be noticed");
                    }
                    (os::pad::Places::new(), devices)
                }
            },
            sink,
        )
    }
    fn with<S: Source>(
        make: impl FnOnce(Arc<Shared>) -> (S, Option<os::pad::Devices>),
        sink: impl FnMut(PadEvent) + Send + 'static,
    ) -> sumiya_core::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                active: false,
                release: false,
                stop: false,
                probes: 1,
            }),
            wake: Condvar::new(),
            #[cfg(test)]
            polls: std::sync::atomic::AtomicU32::new(0),
        });
        let (mut source, devices) = make(shared.clone());
        let mine = shared.clone();
        let thread = std::thread::Builder::new()
            .name("controller".into())
            .spawn(move || run(&mine, &mut source, sink))?;
        Ok(Self {
            shared,
            thread: Some(thread),
            _devices: devices,
        })
    }
    /// Call it when the window gains or loses the keyboard focus, or when the reader turns
    /// controllers on or off. Buttons still held are released first.
    pub fn set_active(&self, active: bool) {
        #[cfg(target_os = "android")]
        if let Some(devices) = &self._devices {
            devices.set_active(active);
        }
        self.shared.change(|s| {
            s.release |= !active;
            s.active = active;
        });
    }
}
impl Drop for Pads {
    fn drop(&mut self) {
        self.shared.change(|s| s.stop = true);
        // Android owns the devices. Its listener detaches on this thread; never
        // wait for a battery query to finish before showing the next page.
        if !cfg!(target_os = "android")
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

struct Slot {
    tracker: Tracker,
    battery: Option<PadBattery>,
    asked: Instant,
}

/// The reader has a single camera. Releasing one controller must not clear the
/// other one's stick or trigger while it is still held.
fn motion(slots: &[Option<Slot>]) -> Sticks {
    let mut result = Sticks::default();
    let stronger = |v: f32, w: f32| if v.abs() >= w.abs() { v } else { w };
    for slot in slots.iter().flatten() {
        let s = slot.tracker.sticks;
        for (pair, other) in [
            (&mut result.left, s.left),
            (&mut result.right, s.right),
            (&mut result.triggers, s.triggers),
        ] {
            pair.0 = stronger(pair.0, other.0);
            pair.1 = stronger(pair.1, other.1);
        }
    }
    result
}

fn run<S: Source>(shared: &Shared, source: &mut S, mut sink: impl FnMut(PadEvent)) {
    let mut slots: [Option<Slot>; 4] = [const { None }; 4];
    loop {
        let mut state = shared.lock();
        if std::mem::take(&mut state.release) && !state.stop {
            drop(state);
            let now = Instant::now();
            for slot in slots.iter_mut().flatten() {
                slot.tracker.release(now, &mut sink);
            }
            state = shared.lock();
        }
        while !state.stop
            && !(state.active && (state.probes > 0 || slots.iter().any(Option::is_some)))
        {
            state = shared
                .wake
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if state.stop {
            return;
        }
        let probing = S::PUSHED || state.probes > 0;
        // With a controller connected this loop turns every few milliseconds; probing
        // empty places that often would cost more than reading the full ones.
        state.probes = state.probes.saturating_sub(1);
        drop(state);

        let more = source.advance();
        let mut moved = false;
        let mut emit = |event| match event {
            PadEvent::Moved(_) if S::PUSHED => moved = true,
            PadEvent::Disconnected if S::PUSHED => {
                moved = true;
                sink(event);
            }
            _ => sink(event),
        };
        for (place, slot) in (0u32..).zip(&mut slots) {
            if slot.is_none() && !probing {
                continue;
            }
            #[cfg(test)]
            shared
                .polls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let now = Instant::now();
            match (source.read(place), slot.as_mut()) {
                (Some(raw), Some(known)) => {
                    known.tracker.update(raw, now, &mut emit);
                    if let Some(before) = known.battery
                        && now.duration_since(known.asked) >= BATTERY_EVERY
                    {
                        known.asked = now;
                        let battery = source.battery(place);
                        if battery != before {
                            known.battery = Some(battery);
                            emit(PadEvent::Battery(battery));
                        }
                    }
                }
                (Some(raw), None) => {
                    let battery = source.physical(place).then(|| source.battery(place));
                    if let Some(level) = battery {
                        emit(PadEvent::Connected(level));
                    }
                    let mut tracker = Tracker {
                        calibrated: S::PUSHED,
                        ..Tracker::default()
                    };
                    tracker.update(raw, now, &mut emit);
                    *slot = Some(Slot {
                        tracker,
                        battery,
                        asked: now,
                    });
                }
                (None, Some(known)) => {
                    known.tracker.release(now, &mut emit);
                    if known.battery.is_some() {
                        emit(PadEvent::Disconnected);
                    }
                    *slot = None;
                }
                (None, None) => {}
            }
        }
        if S::PUSHED {
            if moved {
                sink(PadEvent::Moved(motion(&slots)));
            }
            let mut state = shared.lock();
            if more {
                state.probes = 1;
            }
            // No timer at all without a device. Otherwise only repeats and battery checks.
            if let Some(due) = slots
                .iter()
                .flatten()
                .flat_map(|s| {
                    s.tracker
                        .repeat
                        .iter()
                        .flatten()
                        .copied()
                        .chain(s.battery.map(|_| s.asked + BATTERY_EVERY))
                })
                .min()
            {
                let wait = due.saturating_duration_since(Instant::now());
                drop(
                    shared
                        .wake
                        .wait_timeout_while(state, wait, |s| {
                            s.active && !s.stop && !s.release && s.probes == 0
                        })
                        .unwrap_or_else(PoisonError::into_inner),
                );
            } else {
                drop(
                    shared
                        .wake
                        .wait_while(state, |s| {
                            s.active && !s.stop && !s.release && s.probes == 0
                        })
                        .unwrap_or_else(PoisonError::into_inner),
                );
            }
        } else if slots.iter().any(Option::is_some) {
            let busy = slots.iter().flatten().any(|s| s.tracker.busy());
            std::thread::sleep(if busy { POLL_BUSY } else { POLL_CALM });
        } else {
            let state = shared.lock();
            if state.active && !state.stop && state.probes > 0 {
                drop(
                    shared
                        .wake
                        .wait_timeout(state, PROBE_EVERY)
                        .unwrap_or_else(PoisonError::into_inner),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::sync::{atomic::Ordering, mpsc};

    fn press(button: PadButton) -> PadEvent {
        PadEvent::Pressed {
            button,
            repeat: false,
        }
    }
    fn collect(t: &mut Tracker, raw: Raw, now: Instant) -> Vec<PadEvent> {
        let mut out = Vec::new();
        t.update(raw, now, &mut |e| out.push(e));
        out
    }

    #[test]
    fn edges_repeats_and_rest() {
        let (mut t, start) = (Tracker::default(), Instant::now());
        let right = Raw {
            buttons: 0x0008 | 0x1000,
            ..Raw::default()
        };
        assert_eq!(
            collect(&mut t, right, start),
            [press(PadButton::Right), press(PadButton::A)]
        );
        assert!(collect(&mut t, right, start + Duration::from_millis(400)).is_empty());
        let again = PadEvent::Pressed {
            button: PadButton::Right,
            repeat: true,
        };
        // Only the direction repeats.
        assert_eq!(collect(&mut t, right, start + REPEAT_AFTER), [again]);
        assert!(collect(&mut t, right, start + REPEAT_AFTER + POLL_BUSY).is_empty());
        assert_eq!(
            collect(&mut t, right, start + REPEAT_AFTER + REPEAT_EVERY),
            [again]
        );
        let mut out = Vec::new();
        t.release(start, &mut |e| out.push(e));
        assert_eq!(
            out,
            [
                PadEvent::Released(PadButton::Right),
                PadEvent::Released(PadButton::A)
            ]
        );
        assert!(!t.busy());
    }
    #[test]
    fn removing_one_controller_keeps_the_other_moving() {
        let held = |left, triggers| {
            Some(Slot {
                tracker: Tracker {
                    sticks: Sticks {
                        left,
                        triggers,
                        ..Sticks::default()
                    },
                    ..Tracker::default()
                },
                battery: Some(PadBattery::Unknown),
                asked: Instant::now(),
            })
        };
        let mut pads = [held((0.3, 0.), (0., 0.75)), held((-0.8, 0.4), (0.25, 0.))];
        assert_eq!(motion(&pads).left, (-0.8, 0.4));
        assert_eq!(motion(&pads).triggers, (0.25, 0.75));
        pads[1] = None;
        assert_eq!(motion(&pads).left, (0.3, 0.));
        assert_eq!(motion(&pads).triggers, (0., 0.75));
        pads[0] = None;
        assert!(motion(&pads).at_rest());
    }
    #[test]
    fn sticks_report_changes_and_the_return_to_rest() {
        let (mut t, now) = (Tracker::default(), Instant::now());
        let at = |x, y| Raw {
            left: (x, y),
            ..Raw::default()
        };
        assert!(collect(&mut t, at(5000, -5000), now).is_empty());
        let PadEvent::Moved(s) = collect(&mut t, at(32767, 0), now)[0] else {
            panic!()
        };
        assert_eq!(s.left, (1., 0.));
        assert!(collect(&mut t, at(32700, 0), now).is_empty());
        assert_eq!(
            collect(&mut t, at(100, 0), now),
            [PadEvent::Moved(Sticks::default())]
        );
        assert_eq!((trigger(30), trigger(255)), (0., 1.));
    }

    /// One controller that is there while the flag says so, with the right button held.
    struct Fake(Arc<std::sync::atomic::AtomicBool>);
    impl Source for Fake {
        fn read(&self, slot: u32) -> Option<Raw> {
            (slot == 0 && self.0.load(Ordering::SeqCst)).then_some(Raw {
                buttons: 0x1000,
                ..Raw::default()
            })
        }
        fn battery(&self, _: u32) -> PadBattery {
            PadBattery::Low
        }
    }
    #[test]
    fn asks_only_when_it_can_matter() {
        let there = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (send, receive) = mpsc::channel();
        let pads = Pads::with(
            |_| (Fake(there.clone()), None),
            move |e| {
                let _ = send.send(e);
            },
        )
        .unwrap();
        let polls = || pads.shared.polls.load(Ordering::Relaxed);
        let wait = Duration::from_secs(5);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(polls(), 0, "inactive");
        pads.set_active(true);
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(polls(), 4, "one look at the four places, then rest");

        // The system says a device arrived.
        there.store(true, Ordering::SeqCst);
        pads.shared.change(|s| s.probes = PROBES);
        assert_eq!(
            receive.recv_timeout(wait).unwrap(),
            PadEvent::Connected(PadBattery::Low)
        );
        assert_eq!(receive.recv_timeout(wait).unwrap(), press(PadButton::A));
        pads.set_active(false);
        assert_eq!(
            receive.recv_timeout(wait).unwrap(),
            PadEvent::Released(PadButton::A)
        );
        std::thread::sleep(Duration::from_millis(40));
        let before = polls();
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(polls(), before, "inactive again");
        pads.set_active(true);
        assert_eq!(receive.recv_timeout(wait).unwrap(), press(PadButton::A));
        there.store(false, Ordering::SeqCst);
        assert_eq!(
            receive.recv_timeout(wait).unwrap(),
            PadEvent::Released(PadButton::A)
        );
        assert_eq!(receive.recv_timeout(wait).unwrap(), PadEvent::Disconnected);
    }
    #[test]
    fn one_wake_delivers_the_whole_gesture_and_unplug_releases_the_hat() {
        struct Stream(usize);
        impl Source for Stream {
            const PUSHED: bool = true;
            fn advance(&mut self) -> bool {
                self.0 += 1;
                self.0 < 3
            }
            fn read(&self, slot: u32) -> Option<Raw> {
                (slot == 0 && self.0 < 3).then_some(Raw {
                    buttons: if self.0 == 1 { 0x1008 } else { 8 },
                    left: (4096, 0),
                    ..Raw::default()
                })
            }
            fn battery(&self, _: u32) -> PadBattery {
                PadBattery::Low
            }
        }
        let (send, receive) = mpsc::channel();
        let pads = Pads::with(
            |_| (Stream(0), None),
            move |e| {
                let _ = send.send(e);
            },
        )
        .unwrap();
        pads.set_active(true);
        let next = || receive.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(next(), PadEvent::Connected(PadBattery::Low));
        assert_eq!(next(), press(PadButton::Right));
        assert_eq!(next(), press(PadButton::A));
        // Already outside the controller's own flat zone, but inside Xbox slack.
        assert!(matches!(next(), PadEvent::Moved(sticks) if sticks.left.0 > 0.1));
        assert_eq!(next(), PadEvent::Released(PadButton::A));
        assert_eq!(next(), PadEvent::Released(PadButton::Right));
        assert_eq!(next(), PadEvent::Disconnected);
        assert_eq!(next(), PadEvent::Moved(Sticks::default()));
    }
    #[test]
    fn real_controllers_can_be_listened_to() {
        let pads = Pads::new(|e| println!("{e:?}")).unwrap();
        assert!(pads._devices.is_some());
        pads.set_active(true);
        std::thread::sleep(Duration::from_millis(200));
    }
    proptest! {
        #[test]
        fn sticks_stay_in_the_circle(x: i16, y: i16) {
            let (a, b) = stick((x, y), LEFT_SLACK);
            prop_assert!(a.hypot(b) <= 1.0001);
            prop_assert!(a == 0. || a.signum() == f32::from(x).signum());
        }
    }
}
