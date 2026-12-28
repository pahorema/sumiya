//! AVIF and HEIC through the system, with a bounded AVIF decoder for older Android.
#[cfg(any(target_os = "android", test))]
mod avif;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "android", path = "android.rs")]
mod codecs;

pub(crate) use codecs::decode;
