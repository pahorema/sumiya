//! Android: what the kernel says, and for everything else the framework, which speaks Java.
//! `Host.kt` in `crates/android` is the other half of this folder; the calls between the two
//! are in `sys`.
//!
//! Without a `Host`, as in a program started from a shell, nothing here panics: what cannot
//! be asked is left out.
pub mod activity;
mod documents;
mod failure;
pub mod machine;
pub mod network;
pub mod pad;
pub mod pictures;
mod pixels;
pub mod power;
pub mod process;
pub mod secrets;
pub mod shell;
mod sys;
pub mod taskbar;
pub mod toast;
pub mod workers;
