//! AVIF and HEIC through the codecs Windows has, or gets from its store.
use super::super::{ImageFormat, ImageHead, probe::admit, thumbnail_size};
use sumiya_core::{Error, ErrorKind, Picture, Result};
use windows::{
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat,
        BitmapTransform, ColorManagementMode, ExifOrientationMode,
    },
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream},
};

/// `WINCODEC_ERR_COMPONENTNOTFOUND` and `WINCODEC_ERR_COMPONENTINITIALIZEFAILURE`.
const NO_CODEC: [i32; 2] = [0x8898_2f50_u32 as i32, 0x8898_2f8b_u32 as i32];

fn failed(format: ImageFormat, e: windows::core::Error) -> Error {
    let kind = if NO_CODEC.contains(&e.code().0) {
        ErrorKind::Component
    } else {
        ErrorKind::Corrupt
    };
    let key = if kind == ErrorKind::Component {
        "error-codec-missing"
    } else {
        "error-page-damaged"
    };
    Error::from_cause(kind, e)
        .key(key)
        .arg("format", format.name())
}

/// Decode, directly at a smaller size when `side` asks for one.
pub(crate) fn decode(
    bytes: &[u8],
    head: &ImageHead,
    side: Option<u32>,
    max_pixels: u64,
) -> Result<Picture> {
    let format = head.format;
    let run = || -> windows::core::Result<_> {
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(bytes)?;
        writer.StoreAsync()?.join()?;
        writer.DetachStream()?;
        stream.Seek(0)?;
        BitmapDecoder::CreateAsync(&stream)?.join()
    };
    let decoder = run().map_err(|e| failed(format, e))?;
    let (w, h) = decoder
        .PixelWidth()
        .and_then(|w| Ok((w, decoder.PixelHeight()?)))
        .map_err(|e| failed(format, e))?;
    admit(w, h, max_pixels)?;
    let to = side.map_or((w, h), |side| thumbnail_size((w, h), side));
    let pixels = || -> windows::core::Result<_> {
        let transform = BitmapTransform::new()?;
        if to != (w, h) {
            transform.SetScaledWidth(to.0)?;
            transform.SetScaledHeight(to.1)?;
            transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
        }
        decoder
            .GetPixelDataTransformedAsync(
                BitmapPixelFormat::Rgba8,
                BitmapAlphaMode::Straight,
                &transform,
                // Turns written in the container are applied by the codec; what EXIF
                // repeats must not turn the picture again.
                ExifOrientationMode::IgnoreExifOrientation,
                ColorManagementMode::ColorManageToSRgb,
            )?
            .join()?
            .DetachPixelData()
    };
    let pixels = pixels().map_err(|e| failed(format, e))?;
    Picture::inspect(to.0, to.1, &pixels[..])
}
