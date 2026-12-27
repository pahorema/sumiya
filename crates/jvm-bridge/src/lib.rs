//! Extension code runs in processes of its own, one for each package.
//!
//! [`Pool`] starts a process when a package is first asked something, keeps it for the
//! next requests, and ends it when it is idle, in the way, too large or replaced. On Windows
//! and Linux the process is this same application, started again to call [`worker_main`]:
//! one JVM, the classes in `java/`, and two private pipes ([`protocol`](self)).
//!
//! # What confines an extension
//!
//! Extensions are programs of other people. Their signature says who made them, not that they
//! are harmless. On Windows and Linux every worker has limited memory, no other process, no
//! clipboard, no windows of others, and an end together with the application. It gets a bare
//! environment and no handle but its pipes. On top of that comes [`Isolation`]:
//!
//! - **Container** (the default). The system refuses it the user's documents, the profile of
//!   the application, and connections to this computer itself; the tests check all three.
//!   It can read system files, the Java runtime and its own JAR, write in the folder of its
//!   package, and connect to the internet *and the local network*, since some sources are
//!   servers at home. Pages travel through the pipe and are written by the application, so
//!   it never sees where they go.
//! - **Low integrity**, for packages the reader allows to reach this computer, or where
//!   containers do not work. It can still not change files, but it can read them, and
//!   could send what it reads.
//! - **Job** alone, if neither works, and on Windows for converting packages whose signature
//!   has been checked. It can do what the user can, except for the limits above.
//!
//! Windows has all of this ready: a job, an integrity level, an AppContainer. On Linux the
//! worker shuts itself in before it loads anything of others, with Landlock for files, a
//! filter for system calls, and the application as a guard that makes every connection in
//! its place. It can still learn there whether a file it cannot read exists.
//!
//! On Android the process is a service of the system with `isolatedProcess`: always contained, without
//! network, files or permissions. The application opens its connections, and a package that may reach this
//! device only gets that. There is no JVM: the system runs the code of extensions as it is.
//!
//! None of them keeps an extension from telling its site, or any other, what is read there,
//! from using the processor, or from exploiting a flaw of the system itself.
#![deny(unsafe_code)]

mod lease;
mod os;
mod pool;
mod process;
mod protocol;
mod queue;
#[cfg(not(target_os = "android"))]
mod runtime;
#[cfg(target_os = "android")]
#[path = "runtime/android.rs"]
mod runtime;
mod worker;

pub use os::Isolation;
pub use pool::{
    Artifact, Candidate, Limits, Pool, PoolConfig, PoolStatus, Verified, WorkerState, WorkerStatus,
};
pub use protocol::{LoadedSource, Origin, WebCookie, retry_after};
pub use runtime::JvmRuntime;
pub use worker::worker_main;
