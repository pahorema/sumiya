//! NetworkManager where it runs, or else the routes the kernel knows.
use super::bus::{Bus, Listener, Sources, WAIT};
use crate::Connection;
use rune_dbus::{MatchRule, Value, VarDict};
use rustix::{
    fd::OwnedFd,
    net::{AddressFamily, SocketFlags, SocketType, bind, netlink, socket_with},
};
use std::path::Path;
use sumiya_core::Result;

const MANAGER: &str = "org.freedesktop.NetworkManager";
const PLACE: &str = "/org/freedesktop/NetworkManager";

pub fn connection() -> Connection {
    managed().unwrap_or_else(|| Connection {
        online: routed(Path::new("/proc/net")),
        metered: false,
    })
}

/// What NetworkManager says, if it runs.
fn managed() -> Option<Connection> {
    let all: VarDict = Bus::System
        .connect()
        .ok()?
        .call(
            Some(MANAGER),
            PLACE,
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &(MANAGER,),
            WAIT,
        )
        .ok()?;
    let number = |name: &str| all.get(name).and_then(Value::as_u32);
    // Another program may take care of the network while NetworkManager sits idle.
    const DISCONNECTED: u32 = 20;
    let state = number("State")?;
    if state < DISCONNECTED {
        return None;
    }
    Some(judge(
        state,
        number("Connectivity").unwrap_or(0),
        number("Metered").unwrap_or(0),
        || routed(Path::new("/proc/net")),
    ))
}
/// The numbers are those of `nm-dbus-interface.h`. `way_out` is what the kernel knows.
fn judge(
    state: u32,
    connectivity: u32,
    metered: u32,
    way_out: impl FnOnce() -> bool,
) -> Connection {
    const PORTAL: u32 = 2;
    const FULL: u32 = 4;
    const CONNECTED_SITE: u32 = 60;
    Connection {
        // A network that blocks the page NetworkManager checks with looks limited, and is
        // not. A page of a hotel that wants a password does stop everything. A line that
        // belongs to another program, such as systemd-networkd, looks disconnected.
        online: connectivity == FULL
            || connectivity != PORTAL && (state >= CONNECTED_SITE || way_out()),
        // Yes, and "I think so" for phones.
        metered: matches!(metered, 1 | 3),
    }
}

/// Whether there is a way out: a default route on something else than the loopback.
fn routed(net: &Path) -> bool {
    const UP: u32 = 1;
    const REJECT: u32 = 0x200;
    let hex = |text: Option<&str>| text.and_then(|t| u32::from_str_radix(t, 16).ok());
    let usable = |flags: Option<&str>| hex(flags).is_some_and(|f| f & (UP | REJECT) == UP);
    let four = std::fs::read_to_string(net.join("route")).unwrap_or_default();
    if four.lines().skip(1).any(|line| {
        let mut parts = line.split_whitespace();
        // Interface, destination, gateway, flags, and three numbers before the mask.
        parts.next() != Some("lo")
            && hex(parts.next()) == Some(0)
            && usable(parts.nth(1))
            && hex(parts.nth(3)) == Some(0)
    }) {
        return true;
    }
    let six = std::fs::read_to_string(net.join("ipv6_route")).unwrap_or_default();
    six.lines().any(|line| {
        let mut parts = line.split_whitespace();
        parts.next() == Some("00000000000000000000000000000000")
            && parts.next() == Some("00")
            && usable(parts.nth(6))
            && parts.next().is_some_and(|interface| interface != "lo")
    })
}

/// A socket that says when an address or a route comes or goes.
fn changes() -> Option<OwnedFd> {
    // Links, addresses and routes of both protocols, from `linux/rtnetlink.h`.
    const GROUPS: u32 = 0x1 | 0x10 | 0x40 | 0x100 | 0x400;
    let socket = socket_with(
        AddressFamily::NETLINK,
        SocketType::RAW,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )
    .ok()?;
    bind(&socket, &netlink::SocketAddrNetlink::new(0, GROUPS)).ok()?;
    Some(socket)
}

pub struct Watch {
    _listener: Listener,
}
impl Watch {
    pub fn new(changed: impl Fn(Connection) + Send + 'static) -> Result<Self> {
        let sources = Sources {
            signals: vec![
                MatchRule::signal()
                    .sender(MANAGER)
                    .path(PLACE)
                    .interface("org.freedesktop.DBus.Properties")
                    .member("PropertiesChanged"),
            ],
            kernel: changes(),
            every: None,
        };
        let mut last = None;
        let listener = Listener::new("network", Bus::System, sources, move || {
            let now = connection();
            if last.replace(now) != Some(now) {
                changed(now);
            }
        })?;
        Ok(Self {
            _listener: listener,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_manager_means() {
        let online = |state, connectivity| judge(state, connectivity, 0, || false).online;
        assert!(online(70, 4) && online(70, 0) && online(60, 3));
        assert!(!online(20, 1) && !online(50, 1) && !online(60, 2));
        // The line of another program, and a page that wants a password first.
        assert!(judge(20, 1, 0, || true).online && !judge(60, 2, 0, || true).online);
        assert_eq!(
            [0, 1, 2, 3, 4].map(|m| judge(70, 4, m, || false).metered),
            [false, true, false, true, false]
        );
    }
    #[test]
    fn routes_of_the_kernel() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!routed(dir.path()));
        let head =
            "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n";
        let near = "wlan0\t0001A8C0\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0\n";
        let out = "wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n";
        let write = |name: &str, text: String| std::fs::write(dir.path().join(name), text).unwrap();
        write("route", format!("{head}{near}"));
        assert!(!routed(dir.path()));
        let zero = "0".repeat(32);
        let six = |interface: &str| {
            format!("{zero} 00 {zero} 00 {zero} ffffffff 00000001 00000000 00000003 {interface}\n")
        };
        write("ipv6_route", six("lo"));
        assert!(!routed(dir.path()));
        write("ipv6_route", six("wlan0"));
        assert!(routed(dir.path()));
        write("ipv6_route", six("wlan0").replace("00000003", "00200201"));
        assert!(!routed(dir.path()));
        write("ipv6_route", String::new());
        write("route", format!("{head}{}", out.replace("wlan0", "lo")));
        assert!(!routed(dir.path()));
        write("route", format!("{head}{}", out.replace("0003", "0201")));
        assert!(!routed(dir.path()));
        write("route", format!("{head}{near}{out}"));
        assert!(routed(dir.path()));
    }
}
