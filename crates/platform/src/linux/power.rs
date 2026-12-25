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
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::{Duration, Instant},
};
use sumiya_core::{Error, ErrorKind, Result};

const SUPPLIES: &str = "/sys/class/power_supply";
/// Some batteries take milliseconds to answer, and the reader's bar asks while it is drawn.
const FRESH: Duration = Duration::from_secs(5);
/// Few batteries tell when their charge changes by one percent.
const LOOK: Duration = Duration::from_secs(60);

/// While a watch is reporting, the reader's battery display can use its readings
/// without asking the kernel on the interface thread.
struct Readings {
    last: Option<(Instant, Power)>,
    watches: usize,
}

fn readings() -> MutexGuard<'static, Readings> {
    static READINGS: Mutex<Readings> = Mutex::new(Readings {
        last: None,
        watches: 0,
    });
    READINGS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn power() -> Power {
    let mut readings = readings();
    if let Some((at, power)) = readings.last
        && (readings.watches > 0 || at.elapsed() < FRESH)
    {
        return power;
    }
    let mut now = supplies(Path::new(SUPPLIES));
    // The energy saver, as last seen by a watch: asking for it takes a service.
    now.saver = readings.last.is_some_and(|(_, p)| p.saver);
    readings.last = Some((Instant::now(), now));
    now
}

/// One folder below `/sys/class/power_supply`.
struct Supply<'a>(&'a Path);
impl Supply<'_> {
    fn text(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.0.join(name)).ok()
    }
    fn number(&self, name: &str) -> Option<f64> {
        self.text(name)?
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
    }
    fn is(&self, name: &str, value: &str) -> bool {
        self.text(name).is_some_and(|text| text.trim() == value)
    }
}

/// Everything the kernel knows about batteries and plugs. Mice and keyboards have
/// batteries too, which say nothing about the computer.
fn supplies(folder: &Path) -> Power {
    let (mut plugs, mut plugged) = (false, false);
    let (mut percent, mut weight, mut lone) = (0., 0., None);
    let (mut left, mut flow) = (0., 0.);
    let (mut present, mut charging, mut discharging) = (false, false, false);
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
        present = true;
        let status = supply.text("status").unwrap_or_default();
        charging |= status.trim() == "Charging";
        discharging |= status.trim() == "Discharging";
        // In watt-hours where possible, or else in ampere-hours.
        let (now, full, rate) = if let Some(full) = supply.number("energy_full") {
            ("energy_now", full, "power_now")
        } else {
            (
                "charge_now",
                supply.number("charge_full").unwrap_or(0.),
                "current_now",
            )
        };
        let full = full.max(0.);
        let remaining = supply.number(now).filter(|n| *n >= 0.);
        // Not every driver publishes a percentage. A battery without a gauge
        // still powers the laptop, even if it cannot tell us how much is left.
        let capacity = supply
            .number("capacity")
            .filter(|c| (0.0..=100.0).contains(c))
            .or_else(|| {
                remaining
                    .filter(|_| full > 0.)
                    .map(|n| (100. * n / full).min(100.))
            });
        if let Some(capacity) = capacity {
            percent += capacity * full;
            weight += full;
            lone = Some(capacity);
        }
        left += remaining.unwrap_or(0.);
        // Some drivers write what flows out as a negative number.
        flow += supply.number(rate).unwrap_or(0.).abs();
    }
    let on_battery = present && !plugged && (discharging || plugs && !charging);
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
            let mut now = supplies(Path::new(SUPPLIES));
            now.saver = saver();
            readings().last = Some((Instant::now(), now));
            if last != Some(now) {
                last = Some(now);
                changed(now);
            }
        })?;
        readings().watches += 1;
        Ok(Self {
            _listener: listener,
        })
    }
    pub fn current(&self) -> Power {
        power()
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        readings().watches -= 1;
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
    fn missing_percentage_does_not_disable_saving_on_battery() {
        let dir = tempfile::tempdir().unwrap();
        supply(
            dir.path(),
            "BAT0",
            &[("type", "Battery"), ("status", "Discharging")],
        );
        let now = supplies(dir.path());
        assert!(now.on_battery && now.battery.is_none());
        supply(
            dir.path(),
            "BAT0",
            &[
                ("capacity", "-1"),
                ("charge_full", "4000000"),
                ("charge_now", "1500000"),
                ("current_now", "-500000"),
            ],
        );
        let now = supplies(dir.path());
        assert_eq!((now.battery, now.seconds_left), (Some(38), Some(10800)));
        assert!(now.on_battery);
        supply(dir.path(), "AC", &[("type", "Mains"), ("online", "1")]);
        assert!(!supplies(dir.path()).on_battery);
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
