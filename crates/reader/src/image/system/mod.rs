//! AVIF and HEIC through the system, with a bounded AVIF decoder where it has none.
use super::{ImageFormat, ImageHead};
use sumiya_core::{ErrorKind, Picture, Result};

mod avif;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "android", path = "android.rs")]
mod codecs;

/// Pages can be saved as AVIF, so they open on every computer, whatever is installed there.
pub(crate) fn decode(
    bytes: &[u8],
    head: &ImageHead,
    side: Option<u32>,
    max_pixels: u64,
) -> Result<Picture> {
    match codecs::decode(bytes, head, side, max_pixels) {
        Err(e) if head.format == ImageFormat::Avif && e.kind() == ErrorKind::Component => {
            avif::decode(bytes, head.size(), max_pixels)
        }
        done => done,
    }
}
