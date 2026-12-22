use rustix::{
    io::Errno,
    process::{Pid, getpriority_process},
};

/// `struct sched_attr` of `linux/sched/types.h`.
#[repr(C)]
#[derive(Default)]
struct Attributes {
    size: u32,
    policy: u32,
    flags: u64,
    nice: i32,
    priority: u32,
    runtime: u64,
    deadline: u64,
    period: u64,
    clamp_min: u32,
    clamp_max: u32,
}
const SCHED_OTHER: u32 = 0;
const SCHED_BATCH: u32 = 3;
const CLAMP_MAX: u64 = 0x40;
/// The scheduler counts the load of a core from 0 to this.
const WHOLE: u32 = 1024;
/// As much as a frugal core gives; the clock of a large one stays low.
const FRUGAL: u32 = 256;

fn set(thread: i32, attributes: &Attributes) -> Result<(), Errno> {
    // SAFETY: the structure is live, complete and states its own size. A thread that is not
    // ours, or is gone, makes the call fail.
    let done = unsafe {
        libc::syscall(
            libc::SYS_sched_setattr,
            thread,
            std::ptr::from_ref(attributes),
            0u32,
        )
    };
    if done == 0 {
        Ok(())
    } else {
        // SAFETY: the address is that of this thread's own error number.
        Err(Errno::from_raw_os_error(unsafe {
            *libc::__errno_location()
        }))
    }
}

/// Let the kernel run a thread at low clocks and, where there are two kinds, on the small
/// cores. Its priority stays. Zero is the calling thread.
pub fn throttle(thread: i32, on: bool) -> Result<(), Errno> {
    let mut attributes = Attributes {
        size: size_of::<Attributes>() as u32,
        policy: if on { SCHED_BATCH } else { SCHED_OTHER },
        flags: CLAMP_MAX,
        nice: getpriority_process(Pid::from_raw(thread))?,
        clamp_max: if on { FRUGAL } else { WHOLE },
        ..Attributes::default()
    };
    match set(thread, &attributes) {
        // Kernels built without load clamping: background work is still told apart.
        Err(Errno::OPNOTSUPP | Errno::INVAL) => {
            attributes.flags = 0;
            set(thread, &attributes)
        }
        done => done,
    }
}
