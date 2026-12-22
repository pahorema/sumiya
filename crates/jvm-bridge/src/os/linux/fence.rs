//! The worker's side: it gives up what it does not need, for good, while it still has one
//! thread and has run nothing of others.
use super::{
    super::{Fence, Isolation},
    adopt, failed, filter, ready,
};
use landlock::{
    ABI, Access, AccessFs, CompatLevel, Compatible, Ruleset, RulesetAttr, RulesetCreatedAttr,
    Scope, path_beneath_rules,
};
use rustix::process::{Resource, Rlimit, Signal, getppid, setrlimit};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use sumiya_core::{Context, Error, ErrorKind, Result, ensure};

/// What a JVM reads of the system. Nobody keeps anything private there, and the entries of
/// other processes are not among it.
const SYSTEM: [&str; 21] = [
    "/usr",
    "/lib",
    "/lib64",
    "/etc",
    // Distributions that keep every program in a place of its own.
    "/nix/store",
    "/gnu/store",
    "/proc/self",
    "/proc/meminfo",
    "/proc/cpuinfo",
    "/proc/stat",
    "/proc/cgroups",
    "/proc/filesystems",
    "/proc/sys/kernel",
    "/proc/sys/net",
    "/proc/sys/vm",
    "/sys/devices/system",
    "/sys/fs/cgroup",
    "/sys/kernel/mm",
    "/dev/zero",
    "/dev/random",
    "/dev/urandom",
];

/// Shut this process in. Whatever cannot be done is an error: the application then decides
/// whether less is enough.
pub(crate) fn raise(fence: &Fence) -> Result<()> {
    let Some(level) = fence.level else {
        return Err(Error::new(ErrorKind::Invalid, "started by hand"));
    };
    let line = adopt(2)?;
    leave_nothing_open(&line)?;
    end_with(fence.parent)?;
    limit(fence.memory)?;
    if level >= Isolation::LowIntegrity {
        landlock(level, fence)?;
    }
    rustix::thread::set_no_new_privs(true).map_err(|e| failed(e, "giving up privileges"))?;
    guard(level, line)
}

/// Files of the application another library left open for its children.
fn leave_nothing_open(line: &File) -> Result<()> {
    use std::os::fd::AsRawFd;
    // Ours are the last: the two pipes and the socket were moved up in this order, or lie
    // in between. Each is marked to be closed at the start of another program, and the
    // others are not.
    let ours = line.as_raw_fd();
    for entry in std::fs::read_dir("/proc/self/fd")?.flatten() {
        let Some(number) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
        else {
            continue;
        };
        if number < 3 || number == ours {
            continue;
        }
        // SAFETY: a number is asked about and closed. What nobody here opened, nobody here
        // uses: files of this process carry the mark, as the standard library makes them.
        unsafe {
            let marks = libc::fcntl(number, libc::F_GETFD);
            if marks >= 0 && marks & libc::FD_CLOEXEC == 0 {
                libc::close(number);
            }
        }
    }
    Ok(())
}

fn end_with(parent: u32) -> Result<()> {
    rustix::process::set_parent_process_death_signal(Some(Signal::KILL))
        .map_err(|e| failed(e, "ending together with the application"))?;
    // It may have ended before this.
    let now = getppid().map(|pid| pid.as_raw_nonzero().get().cast_unsigned());
    ensure!(now == Some(parent), Worker, "the application is gone");
    Ok(())
}

fn limit(memory: u64) -> Result<()> {
    let at_most = |limit| Rlimit {
        current: Some(limit),
        maximum: Some(limit),
    };
    // Memory that can be written and is not shared, once it is asked for: what Windows
    // calls committed.
    if memory > 0 {
        setrlimit(Resource::Data, at_most(memory)).map_err(|e| failed(e, "limiting memory"))?;
    }
    // A picture of the memory of an extension helps nobody.
    setrlimit(Resource::Core, at_most(0)).map_err(|e| failed(e, "limiting memory"))
}

fn landlock(level: Isolation, fence: &Fence) -> Result<()> {
    // Files as Linux 5.13 has them are a must. Signals and nameless sockets came later;
    // the filter of system calls covers the same without them.
    const NEWEST: ABI = ABI::V6;
    let refused = |e: landlock::RulesetError| {
        Error::from_cause(ErrorKind::Worker, e).context("the kernel does not confine files")
    };
    let wide;
    let readable: Vec<PathBuf> = if level >= Isolation::Container {
        SYSTEM
            .iter()
            .map(PathBuf::from)
            // Often a link to a file of the service that writes it.
            .chain(std::fs::canonicalize("/etc/resolv.conf").ok())
            .chain(fence.readable.iter().cloned())
            .collect()
    } else {
        wide = PathBuf::from("/");
        vec![wide]
    };
    let nothing = [Path::new("/dev/null")];
    let made = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(ABI::V1))
        .map_err(refused)?
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(AccessFs::from_all(NEWEST))
        .and_then(|rules| rules.scope(Scope::from_all(NEWEST)))
        .and_then(Ruleset::create)
        .map_err(refused)?;
    made.add_rules(path_beneath_rules(&readable, AccessFs::from_read(NEWEST)))
        .and_then(|rules| {
            rules.add_rules(path_beneath_rules(
                &fence.writable,
                AccessFs::from_all(NEWEST),
            ))
        })
        .and_then(|rules| {
            rules.add_rules(path_beneath_rules(
                nothing,
                AccessFs::ReadFile | AccessFs::WriteFile,
            ))
        })
        .map_err(refused)?
        .restrict_self()
        .map_err(refused)?;
    // What counts is that it works.
    let away = std::fs::read_dir("/home").is_err() && std::fs::read_dir("/tmp").is_err();
    ensure!(
        level < Isolation::Container || away,
        Worker,
        "files are still open to everyone"
    );
    Ok(())
}

/// Put the filter in place. In a container the application holds the other end of it, and
/// says when it does.
fn guard(level: Isolation, mut line: File) -> Result<()> {
    let guarded = level >= Isolation::Container;
    let mut program = filter::program(level, guarded);
    let filter = libc::sock_fprog {
        len: u16::try_from(program.len()).or_kind(ErrorKind::Internal, "filter")?,
        filter: program.as_mut_ptr(),
    };
    let install = |flags: libc::c_ulong| {
        // SAFETY: the filter and its program are live and complete; the kernel copies them.
        let done = unsafe {
            libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                flags,
                std::ptr::from_ref(&filter),
            )
        };
        if done < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(done as i32)
        }
    };
    if !guarded {
        install(0).map_err(|e| failed(e, "filtering system calls"))?;
        return Ok(());
    }
    // A thread that waits for an answer is not to be woken by a signal and ask twice;
    // kernels before 5.19 cannot promise it.
    let listener = install(
        libc::SECCOMP_FILTER_FLAG_NEW_LISTENER | libc::SECCOMP_FILTER_FLAG_WAIT_KILLABLE_RECV,
    )
    .or_else(|_| install(libc::SECCOMP_FILTER_FLAG_NEW_LISTENER))
    .map_err(|e| failed(e, "filtering system calls"))?;
    // The application takes the end by its number: this process can no longer send one.
    line.write_all(&listener.to_ne_bytes())?;
    ensure!(
        ready(&line, Some(Duration::from_secs(20))),
        Worker,
        "nobody guards the connections"
    );
    let mut answer = [0];
    line.read_exact(&mut answer)
        .or_kind(ErrorKind::Worker, "nobody guards the connections")?;
    // SAFETY: the number the kernel just gave to this process alone, used by nothing else.
    unsafe { libc::close(listener) };
    Ok(())
}
