//! AVIF and HEIC through the decoders of Android.
use super::super::{ImageFormat, ImageHead, probe::admit};
use sumiya_core::{Error, ErrorKind, Picture, Result};
use sumiya_platform::pictures;

/// Decode, always at full size: the caller makes it smaller.
pub(crate) fn decode(
    bytes: &[u8],
    head: &ImageHead,
    _: Option<u32>,
    max_pixels: u64,
) -> Result<Picture> {
    if head.format == ImageFormat::Avif && !sumiya_platform::activity::has_avif() {
        return super::avif::decode(bytes, head.size(), max_pixels);
    }
    let still = pictures::decode(bytes, max_pixels).map_err(|e| {
        let (kind, key) = match e.kind() {
            std::io::ErrorKind::Unsupported => (ErrorKind::Component, "error-codec-missing"),
            std::io::ErrorKind::OutOfMemory => (ErrorKind::Busy, "error-page-memory"),
            _ => (ErrorKind::Corrupt, "error-page-damaged"),
        };
        Error::from_cause(kind, e)
            .key(key)
            .arg("format", head.format.name())
    })?;
    admit(still.width, still.height, max_pixels)?;
    Picture::inspect(still.width, still.height, still.pixels)
}
