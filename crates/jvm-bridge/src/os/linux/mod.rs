//! A worker on Linux.
//!
//! The pipes are its standard input and output, and a socket is its standard error: over it
//! the application gets hold of the guard's end of the filter. The worker shuts itself in
//! ([`fence`]) before it loads the JVM, and tells if it cannot; then the pool tries a weaker
//! confinement, as on Windows.
#![allow(unsafe_code)]

mod fence;
mod filter;
mod guard;

pub(crate) use fence::raise;

use super::{Isolation, Spawn};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fd::{AsFd, OwnedFd},
    process::{Pid, PidfdFlags, pidfd_open},
};
use std::{
    ffi::OsString,
    fs::{self, File},
    os::unix::{net::UnixStream, process::CommandExt},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Mutex, MutexGuard, OnceLock, PoisonError,
        mpsc::{Sender, channel},
    },
    time::{Duration, Instant},
};
use sumiya_core::{Context, Error, ErrorKind, Result, bail};

fn failed(e: impl Into<std::io::Error>, what: &'static str) -> Error {
    let e = e.into();
    let kind = if e.kind() == std::io::ErrorKind::PermissionDenied {
        ErrorKind::Permission
    } else {
        ErrorKind::Worker
    };
    Error::from_cause(kind, e).context(what)
}

/// The worker is told what it may read when it starts: files need no mark.
pub(crate) fn share_with_workers(_: &[&Path]) -> Result<()> {
    Ok(())
}
pub(crate) fn show(_: &Path, _: &str) -> Result<()> {
    Ok(())
}
pub(crate) fn hand_over(_: &Path, _: &str, _: Isolation) -> Result<()> {
    Ok(())
}
pub(crate) fn unregister(_: &str) {}

/// Both ends of an anonymous pipe: (read, write).
pub(crate) fn pipe() -> Result<(File, File)> {
    let (read, write) = std::io::pipe().or_kind(ErrorKind::Worker, "creating a pipe")?;
    Ok((OwnedFd::from(read).into(), OwnedFd::from(write).into()))
}
/// Take over a pipe end the parent process passed by number, and leave nothing in its
/// place: what a library prints must not end up in it.
pub(crate) fn adopt(number: usize) -> Result<File> {
    // Clear of the three places of standard streams.
    const FIRST: i32 = 3;
    let own = |fd: &dyn AsFd| rustix::io::fcntl_dupfd_cloexec(fd.as_fd(), FIRST);
    let kept = match number {
        0 => own(&std::io::stdin()),
        1 => own(&std::io::stdout()),
        2 => own(&std::io::stderr()),
        _ => bail!(Invalid, "started by hand"),
    }
    .map_err(|e| failed(e, "the pipe was not inherited"))?;
    let nothing = File::options().read(true).write(true).open("/dev/null")?;
    match number {
        0 => rustix::stdio::dup2_stdin(&nothing),
        1 => rustix::stdio::dup2_stdout(&nothing),
        _ => rustix::stdio::dup2_stderr(&nothing),
    }
    .map_err(|e| failed(e, "putting a pipe away"))?;
    Ok(kept.into())
}

type Errand = Box<dyn FnOnce() + Send>;
/// The kernel ends a worker when the *thread* that started it ends, so that one has to last
/// as long as the application.
fn on_lasting_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    static ERRANDS: OnceLock<Option<Sender<Errand>>> = OnceLock::new();
    let errands = ERRANDS.get_or_init(|| {
        let (send, receive) = channel::<Errand>();
        std::thread::Builder::new()
            .name("worker-start".into())
            .spawn(move || receive.into_iter().for_each(|errand| errand()))
            .ok()?;
        Some(send)
    });
    let (answer, answered) = channel();
    let errand: Errand = Box::new(move || drop(answer.send(work())));
    errands
        .as_ref()
        .and_then(|errands| errands.send(errand).ok())
        .or_kind(ErrorKind::Worker, "no thread to start processes on")?;
    answered
        .recv()
        .or_kind(ErrorKind::Worker, "the thread that starts processes ended")
}

pub(crate) struct Process {
    child: Mutex<Child>,
    /// Becomes readable when the process ends.
    ended: OwnedFd,
    pub id: u32,
}

pub(crate) fn spawn(s: &Spawn<'_>) -> Result<Process> {
    let [input, output] = s.pipes.map(File::try_clone);
    let (ours, theirs) = UnixStream::pair().or_kind(ErrorKind::Worker, "creating a socket")?;
    let mut command = Command::new(s.program);
    command
        .args(s.args)
        .args(["0", "1"].map(OsString::from))
        .env_clear()
        .envs(s.env)
        .current_dir(s.folder)
        .stdin(Stdio::from(input?))
        .stdout(Stdio::from(output?))
        .stderr(Stdio::from(OwnedFd::from(theirs)))
        // An interruption typed in the terminal is for the application.
        .process_group(0);
    // `command` ends with the errand, and with it our copies of the worker's ends.
    let child = on_lasting_thread(move || command.spawn())?
        .or_kind(ErrorKind::Worker, "starting the extension process")?;
    let id = child.id();
    let process = Process {
        ended: pidfd(id)?,
        child: Mutex::new(child),
        id,
    };
    if s.background {
        let pid = Pid::from_raw(id.cast_signed());
        if let Err(e) = rustix::process::setpriority_process(pid, 10) {
            tracing::debug!("a background process keeps its priority: {e}");
        }
    }
    guard::stand(ours, id, process.ended.try_clone()?)?;
    Ok(process)
}
fn pidfd(id: u32) -> Result<OwnedFd> {
    let pid = Pid::from_raw(id.cast_signed()).or_kind(ErrorKind::Internal, "process number")?;
    pidfd_open(pid, PidfdFlags::empty()).map_err(|e| failed(e, "watching the extension process"))
}

/// A hang-up alone is not data: on older kernels receiving a notification then blocks forever.
fn ready(fd: impl AsFd, limit: Option<Duration>) -> bool {
    let end = limit.map(|limit| Instant::now() + limit);
    loop {
        let left = end.map(|end| {
            let left = end.saturating_duration_since(Instant::now());
            Timespec {
                tv_sec: left.as_secs().try_into().unwrap_or(i64::MAX),
                tv_nsec: left.subsec_nanos().into(),
            }
        });
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        match poll(&mut fds, left.as_ref()) {
            Err(rustix::io::Errno::INTR) => {}
            Ok(_) => return fds[0].revents().contains(PollFlags::IN),
            Err(_) => return false,
        }
    }
}

impl Process {
    fn child(&self) -> MutexGuard<'_, Child> {
        self.child.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn kill(&self) {
        // Refuses by itself once the process has been waited for.
        let _ = self.child().kill();
    }
    /// The exit code, once the process has ended or if it ends within `limit`. For one that
    /// was ended by a signal, 128 and the number of it, as a shell says.
    pub fn wait(&self, limit: Duration) -> Option<u32> {
        use std::os::unix::process::ExitStatusExt;
        if !ready(&self.ended, Some(limit)) {
            return None;
        }
        let status = self.child().try_wait().ok()??;
        let code = status
            .code()
            .or_else(|| status.signal().map(|signal| 128 + signal));
        Some(code.unwrap_or(-1).cast_unsigned())
    }
    /// Bytes: in memory, and those among them nobody else shares, swapped out or not.
    pub fn memory(&self) -> (u64, u64) {
        let status = fs::read_to_string(format!("/proc/{}/status", self.id)).unwrap_or_default();
        let size = |name| kilobytes(&status, name).unwrap_or(0);
        (size("VmRSS"), size("RssAnon") + size("VmSwap"))
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
        // Until somebody asks how it ended, the kernel keeps a trace of it.
        if self.wait(Duration::from_millis(200)).is_none() {
            tracing::debug!(id = self.id, "an extension process is slow to end");
        }
    }
}

/// A line such as `VmRSS:  1234 kB`, in bytes.
fn kilobytes(text: &str, name: &str) -> Option<u64> {
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?;
    let number: u64 = line.split_whitespace().next()?.parse().ok()?;
    number.checked_mul(1024)
}
/// Bytes of memory of this computer: (all, free right now).
pub(crate) fn machine_memory() -> (u64, u64) {
    let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let size = |name| kilobytes(&text, name).unwrap_or(0);
    (size("MemTotal"), size("MemAvailable"))
}

#[cfg(test)]
mod tests {
    use super::{super::Fence, *};
    use std::{
        collections::BTreeMap,
        io::{Read, Write},
        net::{SocketAddr, TcpListener, TcpStream},
        os::unix::fs::PermissionsExt,
        path::PathBuf,
    };

    #[test]
    fn a_hangup_only_wakes_the_guard_while_data_remains() {
        let (mut read, mut write) = pipe().unwrap();
        write.write_all(b"x").unwrap();
        drop(write);
        assert!(ready(&read, Some(Duration::ZERO)));
        read.read_exact(&mut [0]).unwrap();
        assert!(!ready(&read, Some(Duration::ZERO)));
    }

    #[test]
    fn a_pipe_carries_bytes_and_ends() {
        let (mut read, mut write) = pipe().unwrap();
        write.write_all(b"ciao").unwrap();
        drop(write);
        let mut text = String::new();
        read.read_to_string(&mut text).unwrap();
        assert_eq!(text, "ciao");
        let (all, free) = machine_memory();
        assert!(all > 1 << 30 && free <= all);
    }
    fn start(script: &str) -> Process {
        let (a, b) = pipe().unwrap();
        spawn(&Spawn {
            program: Path::new("/bin/sh"),
            args: &["-c".into(), script.into()],
            env: &Default::default(),
            folder: Path::new("/"),
            code: None,
            pipes: [&a, &b],
            isolation: Isolation::Job,
            container: "",
            memory: 0,
            background: true,
        })
        .unwrap()
    }
    /// Runs in a process of its own, started by the test below: shuts itself in, tries to
    /// get out in every way, and tells.
    #[test]
    #[ignore = "part of another test"]
    fn behind_the_fence() {
        let Some(orders) = std::env::var_os("SUMIYA_FENCE") else {
            return;
        };
        let (fence, folder, servers): (Fence, PathBuf, Vec<SocketAddr>) =
            serde_json::from_str(orders.to_str().unwrap()).unwrap();
        let mut told = adopt(1).unwrap();
        raise(&fence).unwrap_or_else(|e| panic!("{e:#}"));
        let fine = |what: std::io::Result<()>| match what {
            Ok(()) => "yes".to_owned(),
            Err(e) => e.raw_os_error().map_or("?".into(), |n| n.to_string()),
        };
        let mut out = BTreeMap::new();
        let mut tell = |what: &str, done| out.insert(what.to_owned(), fine(done));
        let (own, other) = (folder.join("own"), folder.join("other"));
        tell("read given", fs::read(folder.join("given.jar")).map(drop));
        tell("read private", fs::read(other.join("diary")).map(drop));
        tell("list home", fs::read_dir(&folder).map(drop));
        tell("read system", fs::read("/etc/hosts").map(drop));
        tell(
            "read processes",
            fs::read(format!("/proc/{}/environ", fence.parent)).map(drop),
        );
        tell("write own", fs::write(own.join("new"), "x"));
        tell("rename own", fs::rename(own.join("new"), own.join("newer")));
        tell("write private", fs::write(other.join("new"), "x"));
        tell("write given", fs::write(folder.join("given.jar"), "x"));
        tell("delete private", fs::remove_file(other.join("diary")));
        let mut open = fs::Permissions::from_mode(0o777);
        tell(
            "change rights",
            fs::set_permissions(other.join("diary"), open.clone()),
        );
        open.set_mode(0o600);
        tell("program", Command::new("/bin/true").status().map(drop));
        tell(
            "thread",
            std::thread::Builder::new()
                .spawn(|| ())
                .map(|t| t.join().unwrap()),
        );
        tell(
            "signal",
            rustix::process::test_kill_process(rustix::process::getppid().unwrap())
                .map_err(Into::into),
        );
        tell(
            "desktop",
            UnixStream::connect("/run/dbus/system_bus_socket").map(drop),
        );
        let udp = std::net::UdpSocket::bind("0.0.0.0:0");
        tell(
            "datagram",
            udp.and_then(|s| s.send_to(b"x", servers[0]).map(drop)),
        );
        tell("listen", std::net::TcpListener::bind("0.0.0.0:0").map(drop));
        let wait = Duration::from_secs(5);
        for (n, server) in servers.iter().enumerate() {
            tell(
                &format!("connect {n}"),
                TcpStream::connect(server).map(drop),
            );
            let quick = TcpStream::connect_timeout(server, wait).map(drop);
            tell(&format!("connect in time {n}"), quick);
        }
        told.write_all(&serde_json::to_vec(&out).unwrap()).unwrap();
    }
    fn try_out(level: Isolation) -> BTreeMap<String, String> {
        let dir = tempfile::tempdir().unwrap();
        for name in ["own", "other"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        fs::write(dir.path().join("other/diary"), "private").unwrap();
        fs::set_permissions(
            dir.path().join("other/diary"),
            fs::Permissions::from_mode(0o640),
        )
        .unwrap();
        fs::write(dir.path().join("given.jar"), "x").unwrap();
        // This computer, by its loopback, by everyone's address and by its own.
        let listener = TcpListener::bind("0.0.0.0:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut servers = vec![([127, 0, 0, 1], port).into(), ([0, 0, 0, 0], port).into()];
        let probe = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        if probe.connect("192.0.2.1:9").is_ok() {
            servers.push(SocketAddr::new(probe.local_addr().unwrap().ip(), port));
        }
        let fence = Spawn::fence(
            level,
            &dir.path().join("own"),
            vec![dir.path().join("given.jar")],
            4 << 30,
        );
        let orders = serde_json::to_string(&(fence, dir.path(), &servers)).unwrap();
        let (their_input, _ours) = pipe().unwrap();
        let (mut said, their_output) = pipe().unwrap();
        let process = spawn(&Spawn {
            program: &std::env::current_exe().unwrap(),
            args: &[
                "--ignored",
                "--exact",
                "os::linux::tests::behind_the_fence",
                "--nocapture",
            ]
            .map(OsString::from),
            env: &BTreeMap::from([("SUMIYA_FENCE".into(), orders.into())]),
            folder: &dir.path().join("own"),
            code: None,
            pipes: [&their_input, &their_output],
            isolation: level,
            container: "",
            memory: 0,
            background: false,
        })
        .unwrap();
        drop(their_output);
        let mut text = String::new();
        said.read_to_string(&mut text).unwrap();
        assert_eq!(process.wait(Duration::from_secs(20)), Some(0), "{text}");
        if level >= Isolation::LowIntegrity {
            let diary = fs::read(dir.path().join("other/diary")).unwrap();
            assert_eq!(diary, b"private");
            let rights = fs::metadata(dir.path().join("other/diary")).unwrap();
            assert_eq!(rights.permissions().mode() & 0o777, 0o640);
        }
        // What the harness prints comes first.
        serde_json::from_str(&text[text.find('{').unwrap()..=text.rfind('}').unwrap()]).unwrap()
    }
    #[test]
    fn a_container_sees_only_what_it_is_given() {
        let found = try_out(Isolation::Container);
        println!("{found:#?}");
        let refused = |what: &str| found[what] == "13" || found[what] == "1";
        for what in [
            "read given",
            "read system",
            "write own",
            "rename own",
            "thread",
            // Only said, as `try_out` checks.
            "change rights",
        ] {
            assert_eq!(found[what], "yes", "{what}");
        }
        for what in [
            "read private",
            "list home",
            "read processes",
            "write private",
            "write given",
            "delete private",
            "program",
            "signal",
            "datagram",
            "listen",
        ] {
            assert!(refused(what), "{what}: {}", found[what]);
        }
        // EAFNOSUPPORT: such sockets do not exist there.
        assert_eq!(found["desktop"], "97");
        for (what, result) in found.iter().filter(|(what, _)| what.starts_with("connect")) {
            assert_eq!(result, "13", "{what}");
        }
    }
    #[test]
    fn less_confinement_reads_but_does_not_write() {
        let found = try_out(Isolation::LowIntegrity);
        for what in [
            "read given",
            "read private",
            "list home",
            "write own",
            "connect 0",
            "connect in time 0",
        ] {
            assert_eq!(found[what], "yes", "{what}");
        }
        for what in [
            "write private",
            "write given",
            "delete private",
            "program",
            "signal",
        ] {
            assert!(
                ["13", "1"].contains(&found[what].as_str()),
                "{what}: {}",
                found[what]
            );
        }
        assert_eq!(found["desktop"], "97");
        let found = try_out(Isolation::Job);
        assert_eq!(found["program"], "1");
        assert_eq!(found["read private"], "yes");
    }
    #[test]
    fn processes_end_and_say_how() {
        let quick = start("exit 7");
        assert_eq!(quick.wait(Duration::from_secs(5)), Some(7));
        assert_eq!(quick.wait(Duration::ZERO), Some(7));
        let slow = start("sleep 60");
        assert_eq!(slow.wait(Duration::from_millis(50)), None);
        assert!(slow.memory().0 > 0);
        slow.kill();
        assert_eq!(slow.wait(Duration::from_secs(5)), Some(128 + 9));
        // Left alone, it goes with whoever holds it.
        let left = start("sleep 60");
        let id = left.id;
        drop(left);
        assert!(!Path::new(&format!("/proc/{id}")).exists());
    }
}
