//! For systems without an AVIF codec. Never retry a failed system decode.
use crate::image::probe::admit;
use sumiya_core::{Error, ErrorKind, Picture, Result};

pub(super) fn decode(bytes: &[u8], size: (u32, u32), max_pixels: u64) -> Result<Picture> {
    let (width, height) = size;
    let limit = max_pixels.min(16_000_000);
    admit(width, height, limit)?;
    // The memory gate charged for the container's dimensions. Allow the codec
    // to round them to whole AV1 superblocks, not to choose a larger canvas.
    let rounded = |side: u32| u64::from(side.next_multiple_of(128));
    let coded = rounded(width) * rounded(height);
    let options = heifer::Options::new()
        .with_max_threads(1)
        .with_max_pixels(limit.min(coded))
        .with_max_memory_bytes(256 << 20);
    let image = heifer::decode_srgb_rgba8(bytes, &options).map_err(|e| {
        let (kind, key) = match e {
            heifer::Error::LimitExceeded(_) => (ErrorKind::Unsupported, "error-page-dimensions"),
            _ => (ErrorKind::Corrupt, "error-page-damaged"),
        };
        Error::from_cause(kind, e).key(key)
    })?;
    admit(
        image.width,
        image.height,
        u64::from(width) * u64::from(height),
    )?;
    Picture::inspect(image.width, image.height, image.data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_pages_open_without_a_codec() {
        let shades = (0..161 * 243u32).flat_map(|i| {
            let v = (i % 161 + i / 161 / 2) as u8;
            [v, v, v, 255]
        });
        let page = Picture::inspect(161, 243, shades.collect::<Vec<_>>()).unwrap();
        let raw = crate::encode(&page, crate::ImageFormat::Avif, 65).unwrap();
        let back = decode(&raw, page.size(), 1 << 20).unwrap();
        assert!(back.is_gray() && back.size() == page.size());
        for at in [(3, 5), (80, 120), (160, 242)] {
            let (a, b) = (page.pixel(at.0, at.1)[0], back.pixel(at.0, at.1)[0]);
            assert!(a.abs_diff(b) < 12, "{at:?}: {a} {b}");
        }
    }

    #[test]
    fn avif_colour_and_limits_cover_the_coded_frame_too() {
        let gradient = include_bytes!("../../../tests/fixtures/tiny.avif");
        let page = decode(gradient, (16, 16), 256).unwrap();
        assert_eq!(page.size(), (16, 16));
        let pixels = page.pixels().as_chunks::<4>().0;
        assert!(pixels[0][0] > 245 && pixels[0][2] < 10);
        assert!(pixels[255][0] < 10 && pixels[255][2] > 245);
        let mut smaller = *gradient;
        let at = smaller.windows(4).position(|s| s == b"ispe").unwrap();
        smaller[at + 11] = 2;
        assert_eq!(crate::image::probe(&smaller).unwrap().size(), (2, 16));
        assert!(decode(&smaller, (2, 16), 32).is_err());
        assert!(decode(&gradient[..gradient.len() - 10], (16, 16), 256).is_err());
    }

    #[test]
    fn a_small_container_cannot_borrow_the_whole_page_budget() {
        // A 256 × 256 solid colour encoded with avifenc.
        let mut bytes = *include_bytes!("../../../tests/fixtures/canvas.avif");
        let at = bytes.windows(4).position(|s| s == b"ispe").unwrap();
        bytes[at + 8..at + 12].copy_from_slice(&16u32.to_be_bytes());
        bytes[at + 12..at + 16].copy_from_slice(&16u32.to_be_bytes());
        let declared = crate::image::probe(&bytes).unwrap().size();
        assert_eq!(declared, (16, 16));
        let Err(error) = decode(&bytes, declared, 16_000_000) else {
            panic!()
        };
        assert_eq!(error.message_key(), "error-page-dimensions");
    }

    #[test]
    fn oversized_avif_is_refused_before_allocating_a_frame() {
        let Err(error) = decode(&[], (2000, 8001), u64::MAX) else {
            panic!()
        };
        assert_eq!(error.message_key(), "error-page-dimensions");
    }
}
