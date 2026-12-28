//! What the system offers and the interface framework does not: memory and devices, power
//! and network, sealed secrets, notifications, the file manager, controllers. No window is
//! needed for any of it, so the command line and the services use it too.
//!
//! What a caller sees is here, the same everywhere. How each system does it is in
//! `windows`, `linux` and `android`, three folders with the same functions; what the last
//! two share is in `kernel`.
//!
//! Text the reader sees is always passed in: this crate has no words of its own.
#![deny(unsafe_code)]

#[cfg(any(target_os = "linux", target_os = "android"))]
mod kernel;
mod launch;
mod machine;
mod network;
pub mod pad;
mod power;
mod process;
mod secrets;
mod shell;
mod taskbar;
mod toast;

#[cfg(target_os = "linux")]
#[path = "linux/mod.rs"]
mod os;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod os;
#[cfg(target_os = "android")]
#[path = "android/mod.rs"]
mod os;
#[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
compile_error!("Sumiya runs on Windows, on Linux and on Android");

// Android code that needs no framework is tested on a computer too.
#[cfg(all(test, not(target_os = "android")))]
#[path = "android"]
mod android {
    mod failure;
    #[path = "documents/numbers.rs"]
    mod numbers;
    mod pixels;
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub use kernel::vulkan;

pub use launch::{Launch, Request, SCHEME};
pub use machine::{
    Adapter, Cpu, Display, Machine, ProcessMemory, cpu, machine, memory, process_memory,
    system_memory,
};
pub use network::{Connection, NetworkWatch, connection};
pub use os::machine::installation;
pub use os::process::refresh_time_zone;
pub use os::shell::Shell;
#[cfg(windows)]
pub use os::shell::THUMBNAIL_CLASS;
pub use os::toast::Toaster;
#[cfg(target_os = "android")]
pub use os::{activity, pictures, shell::open_settings, workers};
#[cfg(target_os = "linux")]
pub use os::{desktop::open_settings, heif};
pub use power::{Power, PowerWatch, idle_time, power};
pub use process::{
    APP_ID, alert, clear_recent, identify, leave_terminal, prepare, remember_file, uptime,
};
pub use secrets::{Secret, Vault, open, seal};
pub use shell::{COMIC_TYPES, FileLabels, Registered, SettingsPage};
pub use taskbar::{Progress, Taskbar};
pub use toast::{Toast, ToastProgress, ToastStatus};
