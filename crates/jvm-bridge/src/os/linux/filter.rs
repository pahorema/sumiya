//! Which system calls a worker may make, as a program for the kernel's filter.
//!
//! What it may not do is listed, and everything newer than the newest call known here: a
//! JVM needs too many calls to list those it may make. Files are not a matter of the filter
//! but of Landlock, except for the few ways to change them Landlock does not see.
use super::super::Isolation;
use libc::{EACCES, EAFNOSUPPORT, ENOSYS, EPERM, c_long, sock_filter};

#[cfg(target_arch = "x86_64")]
const ARCHITECTURE: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCHITECTURE: u32 = 0xc000_00b7;
/// `mseal`, of Linux 6.10. Whoever asks for a later one is told that it does not exist and
/// does without.
const NEWEST: u32 = 462;

const LOAD: u16 = 0x20;
const AND: u16 = 0x54;
const JUMP_EQUAL: u16 = 0x15;
const JUMP_GREATER: u16 = 0x25;
#[cfg(target_arch = "x86_64")]
const JUMP_AT_LEAST: u16 = 0x35;
const JUMP_ANY_BIT: u16 = 0x45;
const RETURN: u16 = 0x06;

const NUMBER: u32 = 0;
const ARCH: u32 = 4;
/// The low half of an argument; the high one is four bytes further.
const fn argument(n: u32) -> u32 {
    16 + 8 * n
}

fn refuse(error: i32) -> u32 {
    libc::SECCOMP_RET_ERRNO | error.cast_unsigned()
}

/// When a call goes through; otherwise it fails with the error beside it.
enum Only {
    Never,
    /// Only TCP and UDP go through the connection guard.
    Internet,
    /// The argument, a whole number, is one of these.
    OneOf(u32, Vec<u32>),
    /// The argument is none of these.
    NoneOf(u32, Vec<u32>),
    /// The argument has one of these bits.
    WithBits(u32, u32),
    /// The argument is a pointer to nothing.
    Null(u32),
}

struct Program(Vec<sock_filter>);
impl Program {
    fn step(&mut self, code: u16, yes: u8, no: u8, value: u32) {
        self.0.push(sock_filter {
            code,
            jt: yes,
            jf: no,
            k: value,
        });
    }
    /// The number of the call is loaded before and after each rule that does not match.
    fn rule(&mut self, call: c_long, only: &Only, error: i32) {
        let mut body = Self(Vec::new());
        match only {
            Only::Never => {}
            Only::Internet => {
                // Both the type and the protocol matter: zero selects the type's default.
                body.step(LOAD, 0, 0, argument(0));
                body.step(JUMP_EQUAL, 1, 0, libc::AF_INET as u32);
                body.step(JUMP_EQUAL, 0, 8, libc::AF_INET6 as u32);
                body.step(LOAD, 0, 0, argument(1));
                body.step(
                    AND,
                    0,
                    0,
                    !(libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK) as u32,
                );
                body.step(JUMP_EQUAL, 1, 0, libc::SOCK_STREAM as u32);
                body.step(JUMP_EQUAL, 0, 4, libc::SOCK_DGRAM as u32);
                body.step(LOAD, 0, 0, argument(2));
                body.step(JUMP_EQUAL, 3, 0, 0);
                body.step(JUMP_EQUAL, 2, 0, libc::IPPROTO_TCP as u32);
                body.step(JUMP_EQUAL, 1, 0, libc::IPPROTO_UDP as u32);
            }
            Only::OneOf(at, values) => {
                body.step(LOAD, 0, 0, argument(*at));
                for (n, value) in values.iter().enumerate() {
                    // Over the others and the refusal, to where it goes through.
                    body.step(JUMP_EQUAL, (values.len() - n) as u8, 0, *value);
                }
            }
            Only::NoneOf(at, values) => {
                body.step(LOAD, 0, 0, argument(*at));
                for (n, value) in values.iter().enumerate() {
                    let last = n + 1 == values.len();
                    let to_refusal = (values.len() - 1 - n) as u8;
                    body.step(JUMP_EQUAL, to_refusal, u8::from(last), *value);
                }
            }
            Only::WithBits(at, bits) => {
                body.step(LOAD, 0, 0, argument(*at));
                body.step(JUMP_ANY_BIT, 1, 0, *bits);
            }
            Only::Null(at) => {
                body.step(LOAD, 0, 0, argument(*at));
                body.step(JUMP_EQUAL, 0, 2, 0);
                body.step(LOAD, 0, 0, argument(*at) + 4);
                body.step(JUMP_EQUAL, 1, 0, 0);
            }
        }
        body.step(RETURN, 0, 0, refuse(error));
        if !matches!(only, Only::Never) {
            body.step(RETURN, 0, 0, libc::SECCOMP_RET_ALLOW);
        }
        self.step(JUMP_EQUAL, 0, body.0.len() as u8, call as u32);
        self.0.append(&mut body.0);
    }
}

/// The program for one level. With `guarded` every `connect` waits for the application.
pub fn program(level: Isolation, guarded: bool) -> Vec<sock_filter> {
    use Only::*;
    let own = std::process::id();
    let mut p = Program(Vec::new());
    p.step(LOAD, 0, 0, ARCH);
    p.step(JUMP_EQUAL, 1, 0, ARCHITECTURE);
    p.step(RETURN, 0, 0, libc::SECCOMP_RET_KILL_PROCESS);
    p.step(LOAD, 0, 0, NUMBER);
    // Calls of the other way of using this processor would have other numbers.
    #[cfg(target_arch = "x86_64")]
    {
        p.step(JUMP_AT_LEAST, 0, 1, 0x4000_0000);
        p.step(RETURN, 0, 0, libc::SECCOMP_RET_KILL_PROCESS);
    }
    p.step(JUMP_GREATER, 0, 1, NEWEST);
    p.step(RETURN, 0, 0, refuse(ENOSYS));

    // No other process, and no other program in this one. The C library asks for threads
    // in the older way when the newer one, whose flags cannot be seen here, is missing.
    p.rule(libc::SYS_execve, &Never, EPERM);
    p.rule(libc::SYS_execveat, &Never, EPERM);
    p.rule(libc::SYS_clone3, &Never, ENOSYS);
    let threads = WithBits(0, libc::CLONE_THREAD.cast_unsigned());
    p.rule(libc::SYS_clone, &threads, EPERM);
    #[cfg(target_arch = "x86_64")]
    for call in [libc::SYS_fork, libc::SYS_vfork] {
        p.rule(call, &Never, EPERM);
    }
    // Nothing to the processes of others, nor out of the reach of the application.
    p.rule(libc::SYS_kill, &OneOf(0, vec![own]), EPERM);
    p.rule(libc::SYS_tgkill, &OneOf(0, vec![own]), EPERM);
    p.rule(libc::SYS_prlimit64, &OneOf(0, vec![0, own]), EPERM);
    p.rule(
        libc::SYS_prctl,
        &NoneOf(0, vec![libc::PR_SET_PDEATHSIG.cast_unsigned()]),
        EPERM,
    );
    // The desktop, passwords and everything else that listens on a socket of this kind.
    // A pair of them connected to each other reaches nobody, and Java wants one.
    p.rule(libc::SYS_socket, &Internet, EAFNOSUPPORT);
    // A new connection only the usual way, where somebody can look at it.
    p.rule(libc::SYS_io_uring_setup, &Never, ENOSYS);
    for call in NEVER {
        p.rule(*call, &Never, EPERM);
    }
    if level >= Isolation::LowIntegrity {
        // Landlock sees neither of these: the first cuts a file, the others change who may
        // do what with it, also outside the folder of the worker.
        for call in CHANGES {
            p.rule(*call, &Never, EPERM);
        }
        // Java changes the rights of every archive it writes, to those it has already. It
        // is told that this went well, and nothing changes for any file.
        const DONE: i32 = 0;
        for call in RIGHTS {
            p.rule(*call, &Never, DONE);
        }
        // With no path it is about a file already open.
        p.rule(libc::SYS_utimensat, &Null(1), EPERM);
    }
    if level >= Isolation::Container {
        // An address could hide in these. The C library is told to look names up without.
        p.rule(libc::SYS_sendmsg, &Never, EACCES);
        p.rule(libc::SYS_sendmmsg, &Never, EACCES);
        p.rule(libc::SYS_sendto, &Null(4), EACCES);
        // Nobody calls an extension.
        p.rule(libc::SYS_listen, &Never, EACCES);
        p.rule(libc::SYS_inotify_init1, &Never, EPERM);
        if guarded {
            p.step(JUMP_EQUAL, 0, 1, libc::SYS_connect as u32);
            p.step(RETURN, 0, 0, libc::SECCOMP_RET_USER_NOTIF);
        } else {
            p.rule(libc::SYS_connect, &Never, EACCES);
        }
    }
    p.step(RETURN, 0, 0, libc::SECCOMP_RET_ALLOW);
    p.0
}

/// Of no use to a program that reads web pages, and of some to one that wants out.
const NEVER: &[c_long] = &[
    // The memory and the open files of others.
    libc::SYS_ptrace,
    libc::SYS_process_vm_readv,
    libc::SYS_process_vm_writev,
    libc::SYS_process_madvise,
    libc::SYS_pidfd_open,
    libc::SYS_pidfd_getfd,
    libc::SYS_pidfd_send_signal,
    libc::SYS_kcmp,
    libc::SYS_rt_sigqueueinfo,
    libc::SYS_rt_tgsigqueueinfo,
    libc::SYS_tkill,
    libc::SYS_shmget,
    libc::SYS_shmat,
    libc::SYS_shmctl,
    libc::SYS_msgget,
    libc::SYS_msgsnd,
    libc::SYS_msgrcv,
    libc::SYS_msgctl,
    libc::SYS_semget,
    libc::SYS_semop,
    libc::SYS_semctl,
    libc::SYS_mq_open,
    libc::SYS_mq_unlink,
    // The pace of others.
    libc::SYS_setpriority,
    libc::SYS_ioprio_set,
    // Keys, and other worlds of names.
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_keyctl,
    libc::SYS_unshare,
    libc::SYS_setns,
    libc::SYS_mount,
    libc::SYS_umount2,
    libc::SYS_pivot_root,
    libc::SYS_chroot,
    libc::SYS_open_tree,
    libc::SYS_move_mount,
    libc::SYS_fsopen,
    libc::SYS_fsmount,
    libc::SYS_fspick,
    libc::SYS_mount_setattr,
    libc::SYS_name_to_handle_at,
    libc::SYS_open_by_handle_at,
    // Large parts of the kernel, where mistakes are found every year.
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
    libc::SYS_bpf,
    libc::SYS_perf_event_open,
    libc::SYS_userfaultfd,
    libc::SYS_fanotify_init,
    libc::SYS_personality,
    libc::SYS_init_module,
    libc::SYS_finit_module,
    libc::SYS_delete_module,
    libc::SYS_kexec_load,
    libc::SYS_acct,
    libc::SYS_quotactl,
    libc::SYS_swapon,
    libc::SYS_swapoff,
    libc::SYS_reboot,
];
#[cfg(target_arch = "aarch64")]
const CHANGES: &[c_long] = &[
    libc::SYS_truncate,
    libc::SYS_fchownat,
    libc::SYS_setxattr,
    libc::SYS_lsetxattr,
    libc::SYS_removexattr,
    libc::SYS_lremovexattr,
];
#[cfg(target_arch = "x86_64")]
const CHANGES: &[c_long] = &[
    libc::SYS_truncate,
    libc::SYS_chown,
    libc::SYS_lchown,
    libc::SYS_fchownat,
    libc::SYS_utime,
    libc::SYS_utimes,
    libc::SYS_futimesat,
    libc::SYS_setxattr,
    libc::SYS_lsetxattr,
    libc::SYS_removexattr,
    libc::SYS_lremovexattr,
];
#[cfg(target_arch = "aarch64")]
const RIGHTS: &[c_long] = &[libc::SYS_fchmodat, FCHMODAT2];
#[cfg(target_arch = "x86_64")]
const RIGHTS: &[c_long] = &[libc::SYS_chmod, libc::SYS_fchmodat, FCHMODAT2];
/// Of Linux 6.6, with the same number on every processor.
const FCHMODAT2: c_long = 452;

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a program the way the kernel does.
    fn run(program: &[sock_filter], call: c_long, arguments: [u64; 6]) -> u32 {
        let word = |at: u32| match at {
            NUMBER => call as u32,
            ARCH => ARCHITECTURE,
            at => {
                let whole = arguments[(at as usize - 16) / 8];
                (whole >> (8 * (at % 8))) as u32
            }
        };
        let (mut at, mut held) = (0, 0);
        loop {
            let step = &program[at];
            at += 1;
            let yes = match step.code {
                LOAD => {
                    held = word(step.k);
                    continue;
                }
                AND => {
                    held &= step.k;
                    continue;
                }
                RETURN => return step.k,
                JUMP_EQUAL => held == step.k,
                JUMP_GREATER => held > step.k,
                JUMP_ANY_BIT => held & step.k != 0,
                0x35 => held >= step.k,
                other => panic!("{other:#x}"),
            };
            at += usize::from(if yes { step.jt } else { step.jf });
        }
    }

    #[test]
    fn what_goes_through() {
        const FINE: u32 = libc::SECCOMP_RET_ALLOW;
        let all = program(Isolation::Container, true);
        assert!(all.len() < 4096);
        let at = |call, first: u64| run(&all, call, [first, 0, 0, 0, 0, 0]);
        assert_eq!(at(libc::SYS_read, 0), FINE);
        assert_eq!(at(libc::SYS_openat, 0), FINE);
        assert_eq!(at(libc::SYS_execve, 0), refuse(EPERM));
        assert_eq!(at(libc::SYS_clone3, 0), refuse(ENOSYS));
        assert_eq!(at(libc::SYS_clone, 0x11), refuse(EPERM));
        assert_eq!(at(libc::SYS_clone, 0x3d_0f00), FINE);
        assert_eq!(at(1000, 0), refuse(ENOSYS));
        let own = u64::from(std::process::id());
        assert_eq!(at(libc::SYS_kill, own), FINE);
        assert_eq!(at(libc::SYS_kill, 1), refuse(EPERM));
        // To everyone.
        assert_eq!(at(libc::SYS_kill, u64::MAX), refuse(EPERM));
        assert_eq!(at(libc::SYS_prctl, 1), refuse(EPERM));
        assert_eq!(at(libc::SYS_prctl, 15), FINE);
        for (family, kind, protocol, answer) in [
            (1, 1, 0, refuse(EAFNOSUPPORT)),
            (2, 1, 0, FINE),
            (10, 2, 17, FINE),
            (
                2,
                (libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK) as u64,
                6,
                FINE,
            ),
            (16, 1, 0, refuse(EAFNOSUPPORT)),
            (2, 1, 132, refuse(EAFNOSUPPORT)),
            (10, 5, 0, refuse(EAFNOSUPPORT)),
        ] {
            assert_eq!(
                run(&all, libc::SYS_socket, [family, kind, protocol, 0, 0, 0]),
                answer
            );
        }
        assert_eq!(at(libc::SYS_connect, 5), libc::SECCOMP_RET_USER_NOTIF);
        let send = |address| run(&all, libc::SYS_sendto, [3, 1, 1, 0, address, 0]);
        assert_eq!(send(0), FINE);
        assert_eq!(send(0x7fff_0000_1000), refuse(EACCES));
        assert_eq!(send(1 << 40), refuse(EACCES), "nothing in the low half");
        assert_eq!(at(libc::SYS_truncate, 0), refuse(EPERM));

        let low = program(Isolation::LowIntegrity, false);
        assert_eq!(run(&low, libc::SYS_connect, [5, 0, 0, 0, 0, 0]), FINE);
        assert_eq!(run(&low, libc::SYS_truncate, [0; 6]), refuse(EPERM));
        let job = program(Isolation::Job, false);
        assert_eq!(run(&job, libc::SYS_truncate, [0; 6]), FINE);
        assert_eq!(run(&job, libc::SYS_execve, [0; 6]), refuse(EPERM));
        // Without a guard nobody would answer.
        let shut = program(Isolation::Container, false);
        assert_eq!(
            run(&shut, libc::SYS_connect, [5, 0, 0, 0, 0, 0]),
            refuse(EACCES)
        );
    }
    #[test]
    fn several_values() {
        let mut p = Program(Vec::new());
        p.step(LOAD, 0, 0, NUMBER);
        p.rule(7, &Only::NoneOf(0, vec![1, 2, 3]), EPERM);
        p.rule(8, &Only::OneOf(0, vec![1, 2, 3]), EPERM);
        p.step(RETURN, 0, 0, libc::SECCOMP_RET_ALLOW);
        for value in 0..5 {
            let (listed, fine) = ((1..=3).contains(&value), libc::SECCOMP_RET_ALLOW);
            let none = run(&p.0, 7, [value, 0, 0, 0, 0, 0]);
            let one = run(&p.0, 8, [value, 0, 0, 0, 0, 0]);
            assert_eq!((none == fine, one == fine), (!listed, listed), "{value}");
        }
    }
}
