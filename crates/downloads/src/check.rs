//! Tells a whole picture from a broken one without decoding its pixels.
use sumiya_core::{ErrorKind, Result, ensure};
use sumiya_reader::{ImageFormat, probe};

/// The reader would refuse anything larger.
pub(crate) const MAX_PAGE_BYTES: u64 = sumiya_reader::MAX_PAGE_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Checked {
    pub format: ImageFormat,
    /// The end is where the format says it should be. Not so for a file cut half way.
    pub whole: bool,
}

/// Read the header of a page. Fails when it is not a picture at all.
pub(crate) fn check(raw: &[u8]) -> Result<Checked> {
    ensure!(!raw.is_empty(), Corrupt, "empty page");
    ensure!(
        raw.len() as u64 <= MAX_PAGE_BYTES,
        Corrupt,
        "page of {} bytes",
        raw.len()
    );
    // Whatever a site sends instead of a picture may be a picture next time.
    let format = probe(raw)
        .map_err(|e| e.with_kind(ErrorKind::Corrupt))?
        .format;
    let u32_le = |at: usize| {
        raw.get(at..at + 4)
            .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let whole = match format {
        ImageFormat::Jpeg => raw.windows(2).rev().any(|w| w == [0xff, 0xd9]),
        ImageFormat::Png => raw.windows(4).rev().take(4096).any(|w| w == b"IEND"),
        ImageFormat::Webp => raw.len() + 1 >= u32_le(4).saturating_add(8),
        ImageFormat::Bmp => raw.len() >= u32_le(2),
        // The first box holds no pixels, so something has to follow it.
        ImageFormat::Avif | ImageFormat::Heic => {
            raw.len() > u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize
        }
        ImageFormat::Gif | ImageFormat::Tiff | ImageFormat::Jxl => true,
    };
    Ok(Checked { format, whole })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::ImageFormat as Codec;
    use proptest::prelude::*;
    use std::io::Cursor;

    pub(crate) fn sample(format: Codec, shade: u8) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image::RgbImage::from_fn(24, 32, |x, y| image::Rgb([shade, x as u8 * 9, y as u8 * 7]))
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn whole_and_broken_pictures() {
        for (format, name) in [
            (Codec::Jpeg, ImageFormat::Jpeg),
            (Codec::Png, ImageFormat::Png),
            (Codec::WebP, ImageFormat::Webp),
            (Codec::Gif, ImageFormat::Gif),
        ] {
            let raw = sample(format, 90);
            assert_eq!(
                check(&raw).unwrap(),
                Checked {
                    format: name,
                    whole: true
                }
            );
            let broken = |raw: &[u8]| !check(raw).is_ok_and(|c| c.whole);
            if format != Codec::Gif {
                assert!(broken(&raw[..raw.len() * 3 / 4]), "{name:?}");
            }
            if matches!(format, Codec::Jpeg | Codec::Png) {
                // What a power cut leaves behind.
                let mut zeros = raw.clone();
                zeros[raw.len() * 3 / 4..].fill(0);
                assert!(broken(&zeros), "{name:?}");
            }
        }
        assert!(check(b"<html>blocked</html>").is_err());
        assert!(check(b"").is_err());
    }
    proptest! {
        #[test]
        fn never_panics(raw in proptest::collection::vec(any::<u8>(), 0..400), head in 0..6usize) {
            let heads: [&[u8]; 6] = [b"", b"\xff\xd8\xff\xe0", b"\x89PNG\r\n\x1a\n", b"RIFF\x04\0\0\0WEBPVP8 ", b"\0\0\0\x20ftypavif", b"GIF89a"];
            let mut all = heads[head].to_vec();
            all.extend(raw);
            let _ = check(&all);
        }
    }
}
