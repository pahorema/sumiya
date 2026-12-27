//! AVIF and HEIC through the codecs the system has.
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "android", path = "android.rs")]
mod codecs;

pub(crate) use codecs::decode;
