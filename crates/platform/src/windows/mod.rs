//! Windows: the registry, the runtime and the shell. What the compiler cannot check is in
//! `sys`.
pub mod machine;
pub mod network;
pub mod pad;
pub mod power;
pub mod process;
pub mod secrets;
pub mod shell;
mod sys;
pub mod toast;

pub mod taskbar {
    pub use super::sys::taskbar::Button;
}
