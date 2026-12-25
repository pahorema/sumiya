//! AVIF and HEIC through `libheif`, which most distributions have or can install.
use super::super::{ImageFormat, color::Samples, color::converter, probe::admit};
use moxcms::ColorProfile;
use sumiya_core::{Error, ErrorKind, Picture, Result};
use sumiya_platform::heif::{self, Failure};

/// Decode, always at full size: the caller makes it smaller.
pub(crate) fn decode(
    bytes: &[u8],
    format: ImageFormat,
    _: Option<u32>,
    max_pixels: u64,
) -> Result<Picture> {
    let mut refused = None;
    let accept = |w, h| admit(w, h, max_pixels).inspect_err(|e| refused = Some(e.clone()));
    let still = heif::decode(bytes, accept);
    if let Some(refused) = refused {
        return Err(refused);
    }
    let mut still = still.map_err(|failure| {
        let (kind, key, detail) = match failure {
            Failure::Missing => (
                ErrorKind::Component,
                "error-codec-missing",
                "libheif has no decoder for it".to_owned(),
            ),
            Failure::Damaged(detail) => (ErrorKind::Corrupt, "error-page-damaged", detail),
            Failure::Refused => (
                ErrorKind::Unsupported,
                "error-page-dimensions",
                String::new(),
            ),
        };
        Error::new(kind, detail)
            .key(key)
            .arg("format", format.name())
    })?;
    admit(still.width, still.height, max_pixels)?;
    let profile = still
        .profile
        .take()
        .or_else(|| still.colours.and_then(described));
    if let Some(convert) = profile.and_then(|icc| converter(&icc, Samples::Rgb)) {
        convert.apply(&mut still.pixels, Samples::Rgb);
    }
    Picture::inspect(still.width, still.height, still.pixels)
}
/// A profile for colours given by number. Those of phones and recent screens are wider than
/// sRGB; everything else is shown as it is.
fn described((primaries, transfer): (u16, u16)) -> Option<Vec<u8>> {
    const DISPLAY_P3: u16 = 12;
    /// Curves for bright screens would need their own way of becoming dark.
    const HDR: [u16; 2] = [16, 18];
    (primaries == DISPLAY_P3 && !HDR.contains(&transfer))
        .then(|| ColorProfile::new_display_p3().encode().ok())?
}

/// Which of the optional formats this machine can read right now.
pub fn system_codecs() -> Vec<ImageFormat> {
    let [heic, avif] = heif::formats();
    [(ImageFormat::Avif, avif), (ImageFormat::Heic, heic)]
        .into_iter()
        .filter(|(_, there)| *there)
        .map(|(format, _)| format)
        .collect()
}
