//! AVIF and HEIC through the codecs the system has.
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod codecs;

pub(crate) use codecs::decode;
pub use codecs::system_codecs;
