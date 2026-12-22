//! The two message buses, asked now and then or listened to on a thread of its own.
use rune_dbus::{Connection, MatchRule, SubscriptionId};
use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll},
    fd::{AsFd, OwnedFd},
    io::Errno,
};
use std::{
    sync::{Arc, Mutex, PoisonError},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use sumiya_core::{Error, ErrorKind, Result};

/// Services answer in a millisecond. One that hangs must not take us with it.
pub const WAIT: Duration = Duration::from_secs(2);
/// Changes come in bursts: one look answers them all.
const BURST: Duration = Duration::from_millis(80);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    /// Of the desktop session: notifications, passwords, the taskbar.
    Session,
    /// Of the computer: network and power.
    System,
}

/// One connection of each kind, kept for the questions of the whole process.
static KEPT: [Mutex<Option<Connection>>; 2] = [const { Mutex::new(None) }; 2];

impl Bus {
    fn dial(self) -> rune_dbus::Result<Connection> {
        match self {
            Self::Session => Connection::session_timeout(WAIT),
            Self::System => Connection::system_timeout(WAIT),
        }
    }
    /// A connection for one caller alone, who may wait on it for signals.
    pub fn alone(self) -> Result<Connection> {
        self.dial().map_err(|e| failed(e, "message bus"))
    }
    /// The one everybody shares, for questions.
    pub fn connect(self) -> Result<Connection> {
        let mut kept = KEPT[usize::from(self == Self::System)]
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(connection) = kept.as_ref().filter(|c| !c.is_closed()) {
            return Ok(connection.clone());
        }
        let fresh = self.dial().map_err(|e| failed(e, "message bus"))?;
        *kept = Some(fresh.clone());
        Ok(fresh)
    }
}

/// A failure of a service, as ours. A service that is not there is `NotFound`.
pub fn failed(e: rune_dbus::Error, note: &'static str) -> Error {
    let kind = match &e {
        rune_dbus::Error::TimedOut => ErrorKind::Timeout,
        e if e.is_service_unavailable() => ErrorKind::NotFound,
        _ => ErrorKind::Internal,
    };
    Error::from_cause(kind, e).context(note)
}

/// Wakes a thread that waits in [`Listener`].
struct Bell(OwnedFd);
impl Bell {
    fn ring(&self) {
        // Full only if it rings already.
        let _ = rustix::io::write(&self.0, &1u64.to_ne_bytes());
    }
}

/// A thread that calls back when something it listens to changes, until it is dropped.
pub struct Listener {
    bell: Arc<Bell>,
    thread: Option<JoinHandle<()>>,
}

/// What a [`Listener`] listens to. Everything is optional: what is not there is left out.
#[derive(Default)]
pub struct Sources {
    pub signals: Vec<MatchRule>,
    /// A socket of the kernel. What it says is read and forgotten.
    pub kernel: Option<OwnedFd>,
    /// Look anyway after this long.
    pub every: Option<Duration>,
}

struct Line {
    connection: Connection,
    signals: Vec<SubscriptionId>,
}
impl Line {
    fn open(bus: Bus, rules: &[MatchRule]) -> Option<Self> {
        if rules.is_empty() {
            return None;
        }
        let connection = bus.dial().ok()?;
        let signals = rules
            .iter()
            .filter_map(|rule| connection.subscribe(rule.clone(), WAIT).ok())
            .collect();
        Some(Self {
            connection,
            signals,
        })
    }
    /// Read what came. `None` once the bus is gone.
    fn heard(&self) -> Option<bool> {
        self.connection.pump_incoming().ok()?;
        let mut any = false;
        for signal in &self.signals {
            while self.connection.try_next_signal(*signal).is_some() {
                any = true;
            }
        }
        (!self.connection.is_closed()).then_some(any)
    }
}

fn drain(socket: &OwnedFd) -> bool {
    let mut buffer = [0u8; 8192];
    let mut any = false;
    loop {
        match rustix::io::read(socket, &mut buffer) {
            Ok(n) if n > 0 => any = true,
            // More came than there was room for: something changed for certain.
            Err(Errno::NOBUFS) => any = true,
            Err(Errno::INTR) => {}
            _ => return any,
        }
    }
}

impl Listener {
    pub fn new(
        name: &str,
        bus: Bus,
        sources: Sources,
        mut look: impl FnMut() + Send + 'static,
    ) -> Result<Self> {
        let bell = Arc::new(Bell(
            eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)
                .map_err(std::io::Error::from)?,
        ));
        let mine = bell.clone();
        let run = move || {
            let mut line = Line::open(bus, &sources.signals);
            // A look before the first change: something may have happened meanwhile.
            loop {
                look();
                let mut due = sources.every.map(|every| Instant::now() + every);
                loop {
                    let mut fds = vec![PollFd::new(&mine.0, PollFlags::IN)];
                    let kernel = sources.kernel.as_ref().map(|socket| {
                        fds.push(PollFd::new(socket, PollFlags::IN));
                        fds.len() - 1
                    });
                    let signals = line.as_ref().map(|line| {
                        fds.push(PollFd::from_borrowed_fd(
                            line.connection.as_fd(),
                            PollFlags::IN,
                        ));
                        fds.len() - 1
                    });
                    let left = due.map(|due| due.saturating_duration_since(Instant::now()));
                    let ready = wait(&mut fds, left);
                    let said = |at: Option<usize>| {
                        ready > 0 && at.is_some_and(|at| !fds[at].revents().is_empty())
                    };
                    if said(Some(0)) {
                        return;
                    }
                    let (kernel, signals) = (said(kernel), said(signals));
                    drop(fds);
                    let mut changed = ready == 0;
                    if kernel && let Some(socket) = &sources.kernel {
                        changed |= drain(socket);
                    }
                    if signals {
                        match line.as_ref().and_then(Line::heard) {
                            Some(any) => changed |= any,
                            // The bus ended, and with it most of the session.
                            None => line = None,
                        }
                    }
                    if changed && ready > 0 {
                        // Let the rest of the burst arrive, and look once.
                        let soon = Instant::now() + BURST;
                        due = Some(due.map_or(soon, |due| due.min(soon)));
                    } else if changed {
                        break;
                    }
                }
            }
        };
        let thread = std::thread::Builder::new().name(name.into()).spawn(run)?;
        Ok(Self {
            bell,
            thread: Some(thread),
        })
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        self.bell.ring();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// How many are ready, none after `limit`.
fn wait(fds: &mut [PollFd<'_>], limit: Option<Duration>) -> usize {
    let limit = limit.map(|limit| Timespec {
        tv_sec: limit.as_secs().try_into().unwrap_or(i64::MAX),
        tv_nsec: limit.subsec_nanos().into(),
    });
    loop {
        match poll(fds, limit.as_ref()) {
            Err(Errno::INTR) => {}
            Ok(ready) => return ready,
            Err(_) => return 0,
        }
    }
}

/// Wait for one descriptor to have something to read.
pub fn readable(fd: impl AsFd, limit: Option<Duration>) -> bool {
    wait(&mut [PollFd::new(&fd, PollFlags::IN)], limit) > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_listener_looks_and_leaves() {
        let (send, receive) = mpsc::channel();
        let sources = Sources {
            every: Some(Duration::from_millis(20)),
            ..Sources::default()
        };
        let listener = Listener::new("test", Bus::Session, sources, move || {
            let _ = send.send(());
        })
        .unwrap();
        for _ in 0..3 {
            receive.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        // Waits for the thread, which lets go of the other end.
        drop(listener);
        while receive.try_recv().is_ok() {}
        assert_eq!(receive.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}
