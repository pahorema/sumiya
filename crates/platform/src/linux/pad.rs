//! Controllers as the kernel offers them, in `/dev/input`. The desktop lets whoever sits at
//! the screen read them, and nobody read a keyboard this way.
//!
//! Windows calls X the left button and Y the upper one, as on a controller for Xbox. The
//! kernel has two numbers for the two, called both after the letter and after the place, and
//! the letters are the wrong way round: its drivers follow one or the other.
use super::{
    bus::readable,
    sys::input::{self, Axis, Bits},
};
use crate::pad::{PadBattery, Raw, Source};
use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, eventfd, poll},
    fd::OwnedFd,
    fs::inotify,
    io::Errno,
};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    thread::JoinHandle,
    time::Duration,
};

const DEVICES: &str = "/dev/input";

// `linux/input-event-codes.h`.
const KEYS: u32 = 1;
const AXES: u32 = 3;
const SOUTH: u16 = 0x130;
const EAST: u16 = 0x131;
/// The letter X on controllers for Xbox, the upper button on the others.
const X_OR_NORTH: u16 = 0x133;
/// The letter Y, or the left button.
const Y_OR_WEST: u16 = 0x134;
const LEFT_TRIGGER: u16 = 0x138;
const RIGHT_TRIGGER: u16 = 0x139;
/// Buttons with one meaning, and the bit Windows has for each.
const PLAIN: [(u16, u16); 12] = [
    (SOUTH, 0x1000),
    (EAST, 0x2000),
    (0x136, 0x0100),
    (0x137, 0x0200),
    (0x13a, 0x0020),
    (0x13b, 0x0010),
    (0x13d, 0x0040),
    (0x13e, 0x0080),
    (0x220, 0x0001),
    (0x221, 0x0002),
    (0x222, 0x0004),
    (0x223, 0x0008),
];
const AXIS_X: u16 = 0;
const AXIS_Y: u16 = 1;
const AXIS_Z: u16 = 2;
const AXIS_RX: u16 = 3;
const AXIS_RY: u16 = 4;
const AXIS_RZ: u16 = 5;
const AXIS_GAS: u16 = 9;
const AXIS_BRAKE: u16 = 10;
const AXIS_HAT_X: u16 = 16;
const AXIS_HAT_Y: u16 = 17;

/// Where things are on one controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    letters: bool,
    right: Option<(u16, u16)>,
    triggers: Option<(u16, u16)>,
    hat: bool,
}
impl Layout {
    /// `None` for what is not a controller.
    fn of(keys: &Bits, axes: &Bits, letters: bool) -> Option<Self> {
        let both = |a, b| (axes.has(a) && axes.has(b)).then_some((a, b));
        if !keys.has(SOUTH) || both(AXIS_X, AXIS_Y).is_none() {
            return None;
        }
        let turned = both(AXIS_RX, AXIS_RY);
        Some(Self {
            letters,
            // Without the two axes made for it, the right stick is on those that
            // otherwise belong to the triggers.
            right: turned.or(both(AXIS_Z, AXIS_RZ)),
            triggers: if turned.is_some() {
                both(AXIS_Z, AXIS_RZ)
            } else {
                both(AXIS_BRAKE, AXIS_GAS)
            },
            hat: both(AXIS_HAT_X, AXIS_HAT_Y).is_some(),
        })
    }
    /// What Windows would say.
    fn raw(&self, held: &Bits, axis: impl Fn(u16) -> Axis) -> Raw {
        let mut buttons = PLAIN
            .iter()
            .filter(|(key, _)| held.has(*key))
            .fold(0, |all, (_, bit)| all | bit);
        let (x, y) = if self.letters {
            (X_OR_NORTH, Y_OR_WEST)
        } else {
            (Y_OR_WEST, X_OR_NORTH)
        };
        for (key, bit) in [(x, 0x4000), (y, 0x8000)] {
            if held.has(key) {
                buttons |= bit;
            }
        }
        if self.hat {
            for (at, less, more) in [(AXIS_HAT_X, 0x0004, 0x0008), (AXIS_HAT_Y, 0x0001, 0x0002)] {
                match axis(at).value.signum() {
                    -1 => buttons |= less,
                    1 => buttons |= more,
                    _ => {}
                }
            }
        }
        let stick = |(x, y): (u16, u16)| (whole(axis(x), false), whole(axis(y), true));
        let trigger = |at: Option<u16>, key| match at {
            Some(at) => pressed(axis(at)),
            None if held.has(key) => u8::MAX,
            None => 0,
        };
        Raw {
            buttons,
            triggers: (
                trigger(self.triggers.map(|t| t.0), LEFT_TRIGGER),
                trigger(self.triggers.map(|t| t.1), RIGHT_TRIGGER),
            ),
            left: stick((AXIS_X, AXIS_Y)),
            right: self.right.map_or((0, 0), stick),
        }
    }
}
/// The part of its range an axis is at.
fn part(axis: Axis) -> f64 {
    let range = f64::from(axis.highest) - f64::from(axis.lowest);
    if range <= 0. {
        return 0.5;
    }
    ((f64::from(axis.value) - f64::from(axis.lowest)) / range).clamp(0., 1.)
}
/// A stick over the whole range of Windows, where up is positive.
fn whole(axis: Axis, turned: bool) -> i16 {
    let at = part(axis) * 2. - 1.;
    // Exactly in the middle there is often no number: the nearest one is still rest.
    (if turned { -at } else { at } * f64::from(i16::MAX)).round() as i16
}
fn pressed(axis: Axis) -> u8 {
    (part(axis) * 255.).round() as u8
}

struct Device {
    path: PathBuf,
    file: File,
    layout: Layout,
    last: Raw,
}
impl Device {
    fn open(path: &Path) -> Option<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
            .open(path)
            .ok()?;
        let keys = input::has(&file, KEYS).ok()?;
        let axes = input::has(&file, AXES).ok()?;
        let layout = Layout::of(&keys, &axes, has_letters(&about(path)))?;
        let mut device = Self {
            path: path.to_owned(),
            file,
            layout,
            last: Raw::default(),
        };
        device.last = device.look()?;
        Some(device)
    }
    fn look(&self) -> Option<Raw> {
        let held = input::held(&self.file).ok()?;
        let axis = |at| input::axis(&self.file, at).unwrap_or_default();
        Some(self.layout.raw(&held, axis))
    }
    /// The state now, or nothing once it is unplugged. What it did meanwhile is thrown
    /// away unread; it only says whether there is a reason to look.
    fn read(&mut self) -> Option<Raw> {
        let mut moved = false;
        let mut events = [0u8; 24 * 64];
        loop {
            match (&self.file).read(&mut events) {
                Ok(0) => return None,
                Ok(_) => moved = true,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
        if moved {
            self.last = self.look()?;
        }
        Some(self.last)
    }
}

/// What the kernel says about the device behind `/dev/input/event7`.
fn about(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default();
    Path::new("/sys/class/input").join(name).join("device")
}
/// Whether the driver follows the letters. Only those for the controllers of Sony and
/// Nintendo, which have other signs or the same letters elsewhere, follow the place.
fn has_letters(about: &Path) -> bool {
    const PLACES: [&str; 3] = ["playstation", "sony", "nintendo"];
    const VENDORS: [&str; 2] = ["054c", "057e"];
    let driver = fs::read_link(about.join("device/driver")).unwrap_or_default();
    match driver.file_name() {
        Some(driver) => !PLACES.iter().any(|name| driver == *name),
        // Made by another program, as a copy of a real one.
        None => {
            let vendor = fs::read_to_string(about.join("id/vendor")).unwrap_or_default();
            !VENDORS.contains(&vendor.trim())
        }
    }
}
fn charge(about: &Path) -> PadBattery {
    let supplies = [
        about.join("device/power_supply"),
        about.join("power_supply"),
    ];
    let supply = supplies.iter().find_map(|folder| {
        let entry = fs::read_dir(folder).ok()?.flatten().next()?;
        Some(entry.path())
    });
    let Some(supply) = supply else {
        // On a cable without a battery, or by radio and silent about it.
        const USB: &str = "0003";
        let bus = fs::read_to_string(about.join("id/bustype")).unwrap_or_default();
        return if bus.trim() == USB {
            PadBattery::Wired
        } else {
            PadBattery::Unknown
        };
    };
    let text = |name: &str| {
        let text = fs::read_to_string(supply.join(name)).unwrap_or_default();
        text.trim().to_owned()
    };
    if text("status") == "Charging" {
        return PadBattery::Wired;
    }
    match (
        text("capacity").parse::<u8>(),
        text("capacity_level").as_str(),
    ) {
        (Ok(0..=5), _) | (_, "Critical") => PadBattery::Empty,
        (Ok(6..=30), _) | (_, "Low") => PadBattery::Low,
        (Ok(31..=70), _) | (_, "Normal") => PadBattery::Medium,
        (Ok(_), _) | (_, "High" | "Full") => PadBattery::Full,
        _ => PadBattery::Unknown,
    }
}

/// Four places, filled in the order controllers are found.
#[derive(Default)]
pub struct Places(RefCell<[Option<Device>; 4]>);
impl Places {
    pub fn new() -> Self {
        Self::default()
    }
}
impl Source for Places {
    fn read(&self, slot: u32) -> Option<Raw> {
        let mut places = self.0.borrow_mut();
        let slot = usize::try_from(slot)
            .ok()
            .filter(|slot| *slot < places.len())?;
        if places[slot].is_none() {
            let taken: BTreeSet<PathBuf> =
                places.iter().flatten().map(|d| d.path.clone()).collect();
            let mut found: Vec<PathBuf> = fs::read_dir(DEVICES)
                .ok()?
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    let name = path.file_name().unwrap_or_default();
                    name.to_string_lossy().starts_with("event") && !taken.contains(path)
                })
                .collect();
            found.sort();
            places[slot] = found.iter().find_map(|path| Device::open(path));
        }
        let state = places[slot].as_mut()?.read();
        if state.is_none() {
            places[slot] = None;
        }
        state
    }
    fn battery(&self, slot: u32) -> PadBattery {
        let places = self.0.borrow();
        let device = places.get(slot as usize).and_then(Option::as_ref);
        device.map_or(PadBattery::Unknown, |d| charge(&about(&d.path)))
    }
}

/// Calls back when an input device is plugged in, taken away, or handed to this user.
pub struct Devices {
    stop: Arc<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}
impl Devices {
    pub fn watch(changed: Arc<dyn Fn() + Send + Sync>) -> Option<Self> {
        let events =
            inotify::init(inotify::CreateFlags::CLOEXEC | inotify::CreateFlags::NONBLOCK).ok()?;
        // The device appears first, and the right to read it a moment later.
        let what =
            inotify::WatchFlags::CREATE | inotify::WatchFlags::ATTRIB | inotify::WatchFlags::DELETE;
        inotify::add_watch(&events, DEVICES, what).ok()?;
        let stop = Arc::new(eventfd(0, EventfdFlags::CLOEXEC).ok()?);
        let mine = stop.clone();
        let run = move || {
            loop {
                let mut fds = [
                    PollFd::new(&*mine, PollFlags::IN),
                    PollFd::new(&events, PollFlags::IN),
                ];
                match poll(&mut fds, None) {
                    Err(Errno::INTR) => continue,
                    Err(_) => return,
                    Ok(_) if !fds[0].revents().is_empty() => return,
                    Ok(_) => {}
                }
                // One device makes several files, each announced on its own.
                let mut buffer = [0u8; 4096];
                loop {
                    while matches!(rustix::io::read(&events, &mut buffer), Ok(n) if n > 0) {}
                    if !readable(&events, Some(Duration::from_millis(50))) {
                        break;
                    }
                }
                changed();
            }
        };
        let thread = std::thread::Builder::new()
            .name("input devices".into())
            .spawn(run)
            .ok()?;
        Some(Self {
            stop,
            thread: Some(thread),
        })
    }
}
impl Drop for Devices {
    fn drop(&mut self) {
        let _ = rustix::io::write(&*self.stop, &1u64.to_ne_bytes());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(set: &[u16]) -> Bits {
        let mut all = [0u8; 96];
        for at in set {
            all[usize::from(at / 8)] |= 1 << (at % 8);
        }
        Bits::from(all)
    }
    fn at(value: i32, lowest: i32, highest: i32) -> Axis {
        Axis::new(value, lowest, highest)
    }

    #[test]
    fn a_controller_for_xbox() {
        let axes = bits(&[0, 1, 2, 3, 4, 5, 16, 17]);
        let pad = Layout::of(&bits(&[SOUTH]), &axes, true).unwrap();
        let raw = pad.raw(&bits(&[SOUTH, X_OR_NORTH, 0x13b]), |axis| match axis {
            AXIS_X => at(-32768, -32768, 32767),
            // Down, as the kernel counts.
            AXIS_Y => at(32767, -32768, 32767),
            AXIS_Z => at(255, 0, 255),
            AXIS_RZ => at(0, 0, 255),
            AXIS_HAT_X => at(1, -1, 1),
            AXIS_HAT_Y => at(-1, -1, 1),
            _ => at(0, -32768, 32767),
        });
        assert_eq!(raw.buttons, 0x1000 | 0x4000 | 0x0010 | 0x0008 | 0x0001);
        assert_eq!(raw.left, (-32767, -32767));
        assert_eq!(raw.right, (0, 0));
        assert_eq!(raw.triggers, (255, 0));
    }
    #[test]
    fn a_controller_without_letters_or_triggers() {
        // Sticks from 0 to 255, triggers that are only buttons, as many cheap ones have.
        let pad = Layout::of(&bits(&[SOUTH]), &bits(&[0, 1, 2, 5]), false).unwrap();
        assert_eq!(pad.right, Some((AXIS_Z, AXIS_RZ)));
        let raw = pad.raw(&bits(&[X_OR_NORTH, RIGHT_TRIGGER, 0x220]), |_| {
            at(127, 0, 255)
        });
        assert_eq!(raw.buttons, 0x8000 | 0x0001);
        assert_eq!(raw.triggers, (0, 255));
        // A hair from the middle: far inside the slack.
        assert!(raw.left.0.abs() < 200 && raw.right.1.abs() < 200);
    }
    #[test]
    fn mice_and_keyboards_are_left_alone() {
        assert_eq!(Layout::of(&bits(&[30, 272]), &bits(&[]), false), None);
        assert_eq!(Layout::of(&bits(&[272]), &bits(&[0, 1]), false), None);
        assert!(Device::open(Path::new("/dev/null")).is_none());
        assert_eq!(whole(Axis::default(), true), 0);
    }
    #[test]
    fn drivers_that_follow_the_place() {
        let dir = tempfile::tempdir().unwrap();
        let about = dir.path();
        fs::create_dir_all(about.join("device")).unwrap();
        fs::create_dir_all(about.join("id")).unwrap();
        assert!(has_letters(about));
        fs::write(about.join("id/vendor"), "054c\n").unwrap();
        assert!(!has_letters(about));
        let link = about.join("device/driver");
        for (driver, letters) in [("xpad", true), ("playstation", false), ("nintendo", false)] {
            let _ = fs::remove_file(&link);
            std::os::unix::fs::symlink(format!("../drivers/{driver}"), &link).unwrap();
            assert_eq!(has_letters(about), letters, "{driver}");
        }
    }
    #[test]
    fn batteries() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let file = dir.path().join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        };
        assert_eq!(charge(dir.path()), PadBattery::Unknown);
        write("id/bustype", "0003\n");
        assert_eq!(charge(dir.path()), PadBattery::Wired);
        write("device/power_supply/ps-controller/capacity", "15\n");
        write("device/power_supply/ps-controller/status", "Discharging\n");
        assert_eq!(charge(dir.path()), PadBattery::Low);
        write("device/power_supply/ps-controller/status", "Charging\n");
        assert_eq!(charge(dir.path()), PadBattery::Wired);
    }
}
