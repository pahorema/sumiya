//! Linux: the message buses of the desktop, `/proc` and `/sys`, Vulkan, Wayland and X11.
//! What the compiler cannot check is in `sys`.
//!
//! Desktops differ in what they offer. Whatever is missing is left out and said once in the
//! log; nothing here is needed for the application to work.
mod bus;
pub mod desktop;
pub mod machine;
pub mod network;
pub mod pad;
pub mod power;
pub mod process;
mod recent;
pub mod secrets;
pub mod shell;
mod sys;
pub mod taskbar;
pub mod toast;
mod wayland;
mod x11;

pub use sys::{heif, vulkan};
