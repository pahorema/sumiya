//! The application's side: every connection a container wants is made here in its place.
//!
//! The kernel stops the thread that calls `connect` and tells us. We copy the address, look
//! at it, and connect the very same socket ourselves. The worker cannot change the address
//! in between, because it is no longer the one that is read.
use super::ready;
use rustix::{
    fd::{AsRawFd, OwnedFd, RawFd},
    io::Errno,
    net::{connect, connect_unspec},
    process::{PidfdGetfdFlags, pidfd_getfd},
};
use std::{
    fs,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    os::unix::net::UnixStream,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use sumiya_core::Result;

/// How long a worker may take to start its program and shut itself in.
const START: Duration = Duration::from_secs(60);
/// Connections waited for at the same time. The next ones take turns.
const WAITING: usize = 64;
const DNS: u16 = 53;

/// Look after a worker for as long as it lives, on a thread that sleeps in between. `line`
/// is the other end of what the worker has for its standard error.
pub(super) fn stand(line: UnixStream, id: u32, process: OwnedFd) -> Result<()> {
    std::thread::Builder::new()
        .name("worker-guard".into())
        .stack_size(256 << 10)
        .spawn(move || {
            if let Some(listener) = meet(line, id, &process) {
                watch(&Arc::new(listener), id, &Arc::new(process));
            }
        })?;
    Ok(())
}

/// Get hold of the filter. `None` when there is none, in a weaker confinement, or when this
/// computer does not let us: then the worker hears nothing and ends.
fn meet(mut line: UnixStream, id: u32, process: &OwnedFd) -> Option<OwnedFd> {
    if !ready(&line, Some(START)) {
        return None;
    }
    let mut number = [0; 4];
    if line.read_exact(&mut number).is_err() {
        return None;
    }
    let number = i32::from_ne_bytes(number);
    if !(0..1 << 20).contains(&number) {
        // Before the fence the worker may have said on it why it does not start.
        let mut said = number.to_ne_bytes().to_vec();
        let _ = (&line).take(4000).read_to_end(&mut said);
        tracing::warn!(
            id,
            "extension process: {}",
            String::from_utf8_lossy(&said).trim()
        );
        return None;
    }
    let listener = take(process, number)
        .inspect_err(|e| tracing::warn!(id, "the filter of an extension is out of reach: {e}"))
        .ok()?;
    // Reading its memory needs the same permission, but asks for it separately.
    let mut probe = [0u8; 1];
    if let Err(e) = copy(id, address_of_program(id)?, &mut probe) {
        tracing::warn!(id, "the memory of an extension is out of reach: {e}");
        return None;
    }
    line.write_all(&[1]).ok()?;
    Some(listener)
}
fn take(process: &OwnedFd, number: RawFd) -> rustix::io::Result<OwnedFd> {
    pidfd_getfd(process, number, PidfdGetfdFlags::empty())
}
/// Some address that can be read in the process.
fn address_of_program(id: u32) -> Option<u64> {
    let maps = fs::read_to_string(format!("/proc/{id}/maps")).ok()?;
    let first = maps.lines().find(|line| line.contains(" r"))?;
    u64::from_str_radix(first.split('-').next()?, 16).ok()
}
/// Copy bytes out of the memory of the worker.
fn copy(id: u32, from: u64, into: &mut [u8]) -> std::io::Result<usize> {
    let local = libc::iovec {
        iov_base: into.as_mut_ptr().cast(),
        iov_len: into.len(),
    };
    let remote = libc::iovec {
        iov_base: from as *mut libc::c_void,
        iov_len: into.len(),
    };
    // SAFETY: the kernel writes into `into`, which is live and as long as stated, and only
    // reads the other process, whose address it checks.
    let count = unsafe { libc::process_vm_readv(id as i32, &local, 1, &remote, 1, 0) };
    usize::try_from(count).map_err(|_| std::io::Error::last_os_error())
}

fn watch(listener: &Arc<OwnedFd>, id: u32, process: &Arc<OwnedFd>) {
    let waiting = Arc::new(AtomicUsize::new(0));
    while ready(&**listener, None) {
        // SAFETY: a structure of numbers, for which zeroes are what the kernel wants to
        // find. It is live and of the size the request names.
        let mut asked: libc::seccomp_notif = unsafe { std::mem::zeroed() };
        let got = unsafe {
            libc::ioctl(
                listener.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_RECV as _,
                &raw mut asked,
            )
        };
        if got < 0 {
            match Errno::from_io_error(&std::io::Error::last_os_error()) {
                // Its thread was ended while it waited.
                Some(Errno::INTR | Errno::NOENT) if !is_over(listener) => continue,
                _ => return,
            }
        }
        let wish = Wish::read(id, process, &asked);
        let busy = waiting.load(Ordering::Relaxed) >= WAITING;
        match wish {
            Ok(wish) if wish.waits() && !busy => {
                let (listener, waiting) = (listener.clone(), waiting.clone());
                waiting.fetch_add(1, Ordering::Relaxed);
                let answer = asked.id;
                let work = {
                    let (listener, waiting) = (listener.clone(), waiting.clone());
                    move || {
                        reply(&listener, answer, wish.fulfil());
                        waiting.fetch_sub(1, Ordering::Relaxed);
                    }
                };
                let started = std::thread::Builder::new()
                    .name("worker-connect".into())
                    .stack_size(128 << 10)
                    .spawn(work);
                if started.is_err() {
                    waiting.fetch_sub(1, Ordering::Relaxed);
                    reply(&listener, answer, Err(Errno::AGAIN));
                }
            }
            Ok(wish) => reply(listener, asked.id, wish.fulfil()),
            Err(e) => reply(listener, asked.id, Err(e)),
        }
    }
}
/// The last process behind the filter has ended.
fn is_over(listener: &OwnedFd) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let mut fds = [PollFd::new(listener, PollFlags::IN)];
    let _ = poll(&mut fds, Some(&Timespec::default()));
    fds[0].revents().contains(PollFlags::HUP)
}
fn reply(listener: &OwnedFd, id: u64, result: rustix::io::Result<()>) {
    let answer = libc::seccomp_notif_resp {
        id,
        val: 0,
        error: result.map_or_else(|e| -e.raw_os_error(), |()| 0),
        flags: 0,
    };
    // SAFETY: the structure is complete, live and of the size the request names. Fails, and
    // says nothing of use, when the thread is gone.
    unsafe {
        libc::ioctl(
            listener.as_raw_fd(),
            libc::SECCOMP_IOCTL_NOTIF_SEND as _,
            &raw const answer,
        )
    };
}

enum To {
    /// Undo an earlier connection.
    Nowhere,
    Somewhere(SocketAddr),
}
/// One connection the worker asked for.
struct Wish {
    socket: OwnedFd,
    to: To,
}
impl Wish {
    fn read(id: u32, process: &OwnedFd, asked: &libc::seccomp_notif) -> rustix::io::Result<Self> {
        let [socket, address, length, ..] = asked.data.args;
        let mut raw = [0u8; 28];
        let length = usize::try_from(length as u32).unwrap_or(0).min(raw.len());
        if length < 2 {
            return Err(Errno::INVAL);
        }
        let got = copy(id, address, &mut raw[..length])
            .map_err(|e| Errno::from_io_error(&e).unwrap_or(Errno::FAULT))?;
        let to = parse(&raw[..got]).ok_or(Errno::AFNOSUPPORT)?;
        if let To::Somewhere(to) = &to
            && is_here(to.ip())
            && !(to.port() == DNS && names_servers().contains(&to.ip()))
        {
            tracing::debug!(id, "an extension wanted to reach this computer");
            return Err(Errno::ACCESS);
        }
        let socket = take(process, socket as RawFd)?;
        Ok(Self { socket, to })
    }
    /// Whether connecting takes as long as the other side needs to answer.
    fn waits(&self) -> bool {
        use rustix::{
            fs::{OFlags, fcntl_getfl},
            net::{SocketType, sockopt::socket_type},
        };
        matches!(self.to, To::Somewhere(_))
            && socket_type(&self.socket) == Ok(SocketType::STREAM)
            && fcntl_getfl(&self.socket).is_ok_and(|flags| !flags.contains(OFlags::NONBLOCK))
    }
    fn fulfil(self) -> rustix::io::Result<()> {
        match self.to {
            To::Nowhere => connect_unspec(&self.socket),
            To::Somewhere(to) => connect(&self.socket, &to),
        }
    }
}
/// A `sockaddr`, as the C library writes it.
fn parse(raw: &[u8]) -> Option<To> {
    let family = i32::from(u16::from_ne_bytes([*raw.first()?, *raw.get(1)?]));
    let port = || Some(u16::from_be_bytes([*raw.get(2)?, *raw.get(3)?]));
    match family {
        libc::AF_UNSPEC => Some(To::Nowhere),
        libc::AF_INET => {
            let ip: [u8; 4] = raw.get(4..8)?.try_into().ok()?;
            let to = SocketAddrV4::new(Ipv4Addr::from(ip), port()?);
            Some(To::Somewhere(to.into()))
        }
        libc::AF_INET6 => {
            let ip: [u8; 16] = raw.get(8..24)?.try_into().ok()?;
            let word = |at: usize| {
                let bytes = raw.get(at..at + 4).and_then(|b| b.try_into().ok());
                bytes.map_or(0, u32::from_ne_bytes)
            };
            let to =
                SocketAddrV6::new(Ipv6Addr::from(ip), port()?, u32::from_be(word(4)), word(24));
            Some(To::Somewhere(to.into()))
        }
        _ => None,
    }
}

/// Whether an address leads back to this computer, by any of its names.
fn is_here(ip: IpAddr) -> bool {
    let inner = match ip {
        IpAddr::V4(_) => None,
        // `::ffff:127.0.0.1`, and the older `::127.0.0.1`.
        IpAddr::V6(ip) => ip.to_ipv4().filter(|_| !ip.is_loopback()),
    };
    if let Some(inner) = inner {
        return is_here(inner.into());
    }
    ip.is_loopback() || ip.is_unspecified() || own_addresses().contains(&ip)
}
/// The addresses of every network card, right now.
fn own_addresses() -> Vec<IpAddr> {
    let mut list = std::ptr::null_mut();
    let mut found = Vec::new();
    // SAFETY: on success the kernel's answer is a list that ends with a null pointer. Each
    // address in it is null or as long as its family says, and copied before the list is
    // given back.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return found;
        }
        let mut at = list;
        while let Some(entry) = at.as_ref() {
            if let Some(address) = entry.ifa_addr.as_ref() {
                let length = match i32::from(address.sa_family) {
                    libc::AF_INET => size_of::<libc::sockaddr_in>(),
                    libc::AF_INET6 => size_of::<libc::sockaddr_in6>(),
                    _ => 0,
                };
                let raw = std::slice::from_raw_parts(entry.ifa_addr.cast::<u8>(), length);
                if let Some(To::Somewhere(address)) = parse(raw) {
                    found.push(address.ip());
                }
            }
            at = entry.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    found
}
/// Who the C library asks for names. On many systems it is a service of this computer, the
/// one thing here a container has to reach.
fn names_servers() -> Vec<IpAddr> {
    let text = fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    let servers = servers_in(&text);
    if servers.is_empty() {
        return vec![Ipv4Addr::LOCALHOST.into()];
    }
    servers
}
fn servers_in(text: &str) -> Vec<IpAddr> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some("nameserver")).then(|| words.next())?
        })
        .filter_map(|server| server.split('%').next()?.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_by_all_its_names() {
        for here in [
            "127.0.0.1",
            "127.8.9.10",
            "0.0.0.0",
            "::1",
            "::",
            "::ffff:127.0.0.1",
            "::127.0.0.1",
            "::ffff:0.0.0.0",
        ] {
            assert!(is_here(here.parse().unwrap()), "{here}");
        }
        for ip in own_addresses() {
            assert!(is_here(ip), "{ip}");
        }
        assert!(own_addresses().iter().any(IpAddr::is_loopback));
        for away in ["1.1.1.1", "2606:4700::1111", "::ffff:1.1.1.1"] {
            assert!(!is_here(away.parse().unwrap()), "{away}");
        }
    }
    #[test]
    fn addresses_as_the_library_writes_them() {
        let mut raw = Vec::new();
        raw.extend(2u16.to_ne_bytes());
        raw.extend(443u16.to_be_bytes());
        raw.extend([10, 0, 0, 7]);
        raw.extend([0; 8]);
        let Some(To::Somewhere(to)) = parse(&raw) else {
            panic!()
        };
        assert_eq!(to, "10.0.0.7:443".parse().unwrap());
        assert!(parse(&raw[..6]).is_none() && parse(&[]).is_none());
        assert!(matches!(parse(&[0; 16]), Some(To::Nowhere)));
        // A socket of files.
        assert!(parse(&[1, 0, b'/', b'x']).is_none());
        let mut raw = 10u16.to_ne_bytes().to_vec();
        raw.extend(80u16.to_be_bytes());
        raw.extend([0; 4]);
        raw.extend(Ipv6Addr::LOCALHOST.octets());
        raw.extend(3u32.to_ne_bytes());
        let Some(To::Somewhere(SocketAddr::V6(to))) = parse(&raw) else {
            panic!()
        };
        assert_eq!((to.port(), to.scope_id()), (80, 3));
        assert!(is_here((*to.ip()).into()));
    }
    #[test]
    fn who_is_asked_for_names() {
        let text =
            "# x\nnameserver 127.0.0.53\nsearch home\nnameserver fe80::1%wlan0\nnameserver no\n";
        let expected: [IpAddr; 2] = ["127.0.0.53".parse().unwrap(), "fe80::1".parse().unwrap()];
        assert_eq!(servers_in(text), expected);
    }
    #[test]
    fn memory_and_files_of_a_child_can_be_reached() {
        // The kernel lets a parent look at its children, unless it was told otherwise.
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let id = child.id();
        let mut one = [0u8; 4];
        let from = address_of_program(id).unwrap();
        let got = copy(id, from, &mut one);
        println!("{got:?} {one:?}");
        let process = super::super::pidfd(id).unwrap();
        println!("{:?}", take(&process, 0));
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
