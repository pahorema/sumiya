//! Batteries from the kernel, the energy saver from the service that switches it, idle time
//! from whoever draws the desktop.
use super::{
    bus::{Bus, Listener, Sources, WAIT},
    sys::schedule,
    wayland, x11,
};
use crate::Power;
use rune_dbus::MatchRule;
use rustix::{
    fd::OwnedFd,
    io::Errno,
    net::{AddressFamily, SocketFlags, SocketType, bind, netlink, socket_with},
};
use std::{
    collections::HashSet,
    fs,
    path::Path,
    process::Child,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use sumiya_core::{Error, ErrorKind, Result};

const SUPPLIES: &str = "/sys/class/power_supply";
/// Some batteries take milliseconds to answer, and the reader's bar asks while it is drawn.
const FRESH: Duration = Duration::from_secs(5);
/// Few batteries tell when their charge changes by one percent.
const LOOK: Duration = Duration::from_secs(60);

/// The energy saver, as last seen by a [`Watch`]: asking for it takes a service.
static SAVER: AtomicBool = AtomicBool::new(false);

pub fn power() -> Power {
    static LAST: Mutex<Option<(Instant, Power)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let mut now = match *last {
        Some((at, power)) if at.elapsed() < FRESH => power,
        _ => {
            let power = supplies(Path::new(SUPPLIES));
            *last = Some((Instant::now(), power));
            power
        }
    };
    now.saver = SAVER.load(Ordering::Relaxed);
    now
}

/// One folder below `/sys/class/power_supply`.
struct Supply<'a>(&'a Path);
impl Supply<'_> {
    fn text(&self, name: &str) -> Option<String> {
        let text = fs::read_to_string(self.0.join(name)).ok()?;
        Some(text.trim().to_owned())
    }
    /// Some drivers write what flows out as a negative number.
    fn number(&self, name: &str) -> Option<f64> {
        self.text(name)?.parse::<f64>().ok().map(f64::abs)
    }
    fn is(&self, name: &str, value: &str) -> bool {
        self.text(name).is_some_and(|text| text == value)
    }
}

/// Everything the kernel knows about batteries and plugs. Mice and keyboards have
/// batteries too, which say nothing about the computer.
fn supplies(folder: &Path) -> Power {
    let (mut plugs, mut plugged) = (false, false);
    let (mut percent, mut weight, mut lone) = (0., 0., None);
    let (mut left, mut flow) = (0., 0.);
    let (mut charging, mut discharging) = (false, false);
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let supply = Supply(&path);
        if supply.is("scope", "Device") {
            continue;
        }
        if !supply.is("type", "Battery") {
            if let Some(online) = supply.number("online") {
                plugs = true;
                plugged |= online > 0.;
            }
            continue;
        }
        if supply.is("present", "0") {
            continue;
        }
        let status = supply.text("status").unwrap_or_default();
        charging |= status == "Charging";
        discharging |= status == "Discharging";
        // In watt-hours where possible, or else in ampere-hours.
        let (now, full, rate) = if supply.number("energy_full").is_some() {
            ("energy_now", "energy_full", "power_now")
        } else {
            ("charge_now", "charge_full", "current_now")
        };
        let full = supply.number(full).unwrap_or(0.);
        if let Some(capacity) = supply.number("capacity").filter(|c| *c <= 100.) {
            percent += capacity * full;
            weight += full;
            lone = Some(capacity);
        }
        left += supply.number(now).unwrap_or(0.);
        flow += supply.number(rate).unwrap_or(0.);
    }
    let on_battery = lone.is_some() && !plugged && (discharging || plugs);
    let hours = if on_battery && flow > 0. {
        left / flow
    } else {
        0.
    };
    Power {
        battery: lone.map(|lone| {
            let all = if weight > 0. { percent / weight } else { lone };
            all.round() as u8
        }),
        on_battery,
        charging,
        saver: false,
        seconds_left: (hours > 0. && hours < 1000.).then_some((hours * 3600.) as u32),
    }
}

/// Two names of one service: the old one is still the only one in some distributions.
const PROFILES: [(&str, &str); 2] = [
    (
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
    ),
    ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
];
fn saver() -> bool {
    let asked = Bus::System.connect().ok().and_then(|bus| {
        PROFILES.iter().find_map(|(name, path)| {
            bus.get_property::<String>(name, path, name, "ActiveProfile", WAIT)
                .ok()
        })
    });
    match asked {
        Some(profile) => profile == "power-saver",
        None => fs::read_to_string("/sys/firmware/acpi/platform_profile")
            .is_ok_and(|profile| profile.trim() == "low-power"),
    }
}

/// A socket on which the kernel announces what happens to devices.
fn devices() -> Option<OwnedFd> {
    let socket = socket_with(
        AddressFamily::NETLINK,
        SocketType::DGRAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        Some(netlink::KOBJECT_UEVENT),
    )
    .ok()?;
    bind(&socket, &netlink::SocketAddrNetlink::new(0, 1)).ok()?;
    Some(socket)
}

pub struct Watch {
    _listener: Listener,
}
impl Watch {
    pub fn new(changed: impl Fn(Power) + Send + Sync + 'static) -> Result<Self> {
        let sources = Sources {
            signals: PROFILES
                .iter()
                .map(|(name, path)| {
                    MatchRule::signal()
                        .sender(*name)
                        .path(*path)
                        .interface("org.freedesktop.DBus.Properties")
                        .member("PropertiesChanged")
                })
                .collect(),
            kernel: devices(),
            every: Some(LOOK),
        };
        let mut last = None;
        let listener = Listener::new("power", Bus::System, sources, move || {
            SAVER.store(saver(), Ordering::Relaxed);
            let mut now = supplies(Path::new(SUPPLIES));
            now.saver = SAVER.load(Ordering::Relaxed);
            if last != Some(now) {
                last = Some(now);
                changed(now);
            }
        })?;
        Ok(Self {
            _listener: listener,
        })
    }
    pub fn current(&self) -> Power {
        power()
    }
}

/// Who can tell how long nobody touched anything.
enum Watcher {
    Wayland(wayland::Idle),
    X11(Box<x11::Idle>),
    /// GNOME, in milliseconds.
    Mutter,
    /// Everyone else, in seconds.
    Saver(&'static str),
    Nobody,
}
impl Watcher {
    fn find() -> Self {
        if let Some(idle) = wayland::Idle::new() {
            return Self::Wayland(idle);
        }
        if Self::Mutter.ask().is_some() {
            return Self::Mutter;
        }
        // Under Wayland this would only know about the windows of X11.
        if !wayland::is_here()
            && let Some(idle) = x11::Idle::new()
        {
            return Self::X11(Box::new(idle));
        }
        ["/org/freedesktop/ScreenSaver", "/ScreenSaver"]
            .into_iter()
            .map(Self::Saver)
            .find(|saver| saver.ask().is_some())
            .unwrap_or(Self::Nobody)
    }
    fn ask(&self) -> Option<Duration> {
        let call = |name, path, method| {
            Bus::Session
                .connect()
                .ok()
                .map(|bus| (bus, name, path, method))
        };
        match self {
            Self::Wayland(idle) => Some(idle.time()),
            Self::X11(idle) => idle.time(),
            Self::Mutter => {
                let name = "org.gnome.Mutter.IdleMonitor";
                let path = "/org/gnome/Mutter/IdleMonitor/Core";
                let (bus, name, path, method) = call(name, path, "GetIdletime")?;
                bus.call::<_, u64>(Some(name), path, Some(name), method, &(), WAIT)
                    .ok()
                    .map(Duration::from_millis)
            }
            Self::Saver(path) => {
                let name = "org.freedesktop.ScreenSaver";
                let (bus, name, path, method) = call(name, *path, "GetSessionIdleTime")?;
                bus.call::<_, u32>(Some(name), path, Some(name), method, &(), WAIT)
                    .ok()
                    .map(|seconds| Duration::from_secs(seconds.into()))
            }
            Self::Nobody => None,
        }
    }
}

pub fn idle() -> Option<Duration> {
    static WATCHER: OnceLock<Arc<Watcher>> = OnceLock::new();
    WATCHER
        .get_or_init(|| {
            let found = Watcher::find();
            if matches!(found, Watcher::Nobody) {
                tracing::info!("this desktop does not say how long nobody used it");
            }
            Arc::new(found)
        })
        .ask()
}

fn throttled(done: std::result::Result<(), Errno>, note: &'static str) -> Result<()> {
    done.map_err(|e| {
        let kind = match e {
            Errno::PERM | Errno::ACCESS => ErrorKind::Permission,
            Errno::SRCH => ErrorKind::NotFound,
            _ => ErrorKind::Internal,
        };
        Error::from_cause(kind, std::io::Error::from(e)).context(note)
    })
}
pub fn throttle_thread(on: bool) -> Result<()> {
    throttled(schedule::throttle(0, on), "thread efficiency mode")
}
/// Threads started later take after the one that starts them.
pub fn throttle_process(process: &Child, on: bool) -> Result<()> {
    let folder = format!("/proc/{}/task", process.id());
    let mut done = HashSet::new();
    // Again while new ones appear: they may have been started by one not yet reached.
    for _ in 0..8 {
        let mut fresh = false;
        for entry in fs::read_dir(&folder)?.flatten() {
            let Some(id) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
                continue;
            };
            if done.insert(id) {
                fresh = true;
                match schedule::throttle(id, on) {
                    // It ended meanwhile.
                    Err(Errno::SRCH) => {}
                    other => throttled(other, "process efficiency mode")?,
                }
            }
        }
        if !fresh {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supply(folder: &Path, name: &str, values: &[(&str, &str)]) {
        let folder = folder.join(name);
        fs::create_dir_all(&folder).unwrap();
        for (name, value) in values {
            fs::write(folder.join(name), format!("{value}\n")).unwrap();
        }
    }

    #[test]
    fn a_laptop_on_battery_and_plugged_in() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(supplies(dir.path()), Power::default());
        assert_eq!(supplies(&dir.path().join("missing")), Power::default());
        supply(dir.path(), "AC", &[("type", "Mains"), ("online", "0")]);
        let battery = [
            ("type", "Battery"),
            ("present", "1"),
            ("status", "Discharging"),
            ("capacity", "40"),
            ("energy_full", "50000000"),
            ("energy_now", "20000000"),
            ("power_now", "-10000000"),
        ];
        supply(dir.path(), "BAT0", &battery);
        // A mouse, which is not what the computer runs on.
        let mouse = [
            ("type", "Battery"),
            ("scope", "Device"),
            ("status", "Discharging"),
            ("capacity", "3"),
        ];
        supply(dir.path(), "hidpp_battery_0", &mouse);
        let now = supplies(dir.path());
        assert_eq!((now.battery, now.on_battery), (Some(40), true));
        assert_eq!((now.charging, now.seconds_left), (false, Some(7200)));

        // A second battery, larger and empty.
        let second = [
            ("type", "Battery"),
            ("status", "Not charging"),
            ("capacity", "0"),
            ("energy_full", "150000000"),
            ("energy_now", "0"),
            ("power_now", "0"),
        ];
        supply(dir.path(), "BAT1", &second);
        assert_eq!(supplies(dir.path()).battery, Some(10));

        supply(dir.path(), "AC", &[("online", "1")]);
        supply(dir.path(), "BAT0", &[("status", "Charging")]);
        let now = supplies(dir.path());
        assert!(!now.on_battery && now.charging && now.seconds_left.is_none());
    }
    #[test]
    fn a_desktop_computer_with_a_mouse() {
        let dir = tempfile::tempdir().unwrap();
        supply(dir.path(), "usb", &[("type", "USB"), ("online", "0")]);
        assert_eq!(supplies(dir.path()), Power::default());
    }
    #[test]
    fn threads_are_marked() {
        std::thread::spawn(|| {
            let policy = || {
                let stat = fs::read_to_string("/proc/thread-self/stat").unwrap();
                let after = stat.rsplit_once(')').unwrap().1;
                after.split_whitespace().nth(38).unwrap().to_owned()
            };
            assert_eq!(policy(), "0");
            throttle_thread(true).unwrap();
            assert_eq!(policy(), "3");
            throttle_thread(false).unwrap();
            assert_eq!(policy(), "0");
        })
        .join()
        .unwrap();
    }
}
