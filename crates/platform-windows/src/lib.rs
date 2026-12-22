//! What Windows offers and the interface framework does not: memory and devices, power and
//! network, sealed secrets, notifications, Explorer, controllers. No window is needed for
//! any of it, so the command line and the services use it too.
//!
//! Text the reader sees is always passed in: this crate has no words of its own.
#![deny(unsafe_code)]

mod launch;
mod machine;
mod network;
pub mod pad;
mod power;
mod process;
mod secrets;
mod shell;
mod sys;
mod taskbar;
mod toast;

pub use launch::{Launch, Request, SCHEME};
pub use machine::{
    Adapter, Cpu, Display, Machine, ProcessMemory, cpu, machine, memory, process_memory,
};
pub use network::{Connection, NetworkWatch, connection};
pub use power::{Power, PowerWatch, idle_time, power, process_efficiency, thread_efficiency};
pub use process::{APP_ID, alert, clear_recent, identify, leave_terminal, remember_file, uptime};
pub use secrets::{Secret, Vault, open, seal};
pub use shell::{COMIC_TYPES, FileLabels, Registered, Shell, THUMBNAIL_CLASS};
pub use taskbar::{Progress, Taskbar};
pub use toast::{Toast, ToastProgress, ToastStatus, Toaster};
