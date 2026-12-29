//! Pictures written again, in the formats saved pages can have.
use super::ImageFormat;
use image::{
    ExtendedColorType, ImageEncoder,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
};
use sumiya_core::{Context, Error, ErrorKind, Picture, Result};

/// Write a picture as PNG, JPEG, WebP, AVIF or JPEG XL. `quality` goes from 1 to 100 and means
/// something else in each of them; at 100 WebP and JPEG XL lose nothing, and PNG never does.
pub fn encode(picture: &Picture, format: ImageFormat, quality: u8) -> Result<Vec<u8>> {
    // Decoders repeat what the file says, and a palette of greys says it has colours.
    let picture = &Picture::inspect(picture.width(), picture.height(), picture.pixels().clone())?;
    match format {
        ImageFormat::Png => png(picture),
        ImageFormat::Jpeg => jpeg(picture, quality),
        ImageFormat::Webp => {
            let options = still(quality, heifer::EncodeCodec::WebP);
            through_heifer(
                picture,
                &if quality >= 100 {
                    options.with_format(heifer::EncodeFormat::Lossless)
                } else {
                    options
                },
            )
        }
        ImageFormat::Avif => through_heifer(picture, &still(quality, heifer::EncodeCodec::Av1)),
        ImageFormat::Jxl => jxl(picture, quality),
        other => Err(Error::new(
            ErrorKind::Unsupported,
            format!("pages are not written as {}", other.name()),
        )),
    }
}

/// The only channel of a page without colours, or nothing if it has more to say.
fn lightness(picture: &Picture) -> Option<Vec<u8>> {
    (picture.is_gray() && picture.is_opaque())
        .then(|| picture.quads().iter().map(|p| p[1]).collect())
}

fn colours(picture: &Picture) -> Vec<u8> {
    picture
        .quads()
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect()
}

/// Without the channels that say nothing: they would make it three times as large.
fn png(picture: &Picture) -> Result<Vec<u8>> {
    let (w, h) = picture.size();
    let mut out = Vec::new();
    let encoder = PngEncoder::new(&mut out);
    if let Some(gray) = lightness(picture) {
        encoder.write_image(&gray, w, h, ExtendedColorType::L8)
    } else if picture.is_opaque() {
        encoder.write_image(&colours(picture), w, h, ExtendedColorType::Rgb8)
    } else {
        encoder.write_image(picture.pixels(), w, h, ExtendedColorType::Rgba8)
    }
    .or_kind(ErrorKind::Internal, "encoding a page")?;
    Ok(out)
}

fn jpeg(picture: &Picture, quality: u8) -> Result<Vec<u8>> {
    let (w, h) = picture.size();
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    if let Some(gray) = lightness(picture) {
        encoder.encode(&gray, w, h, ExtendedColorType::L8)
    } else {
        // JPEG has no transparency: what shows through is paper.
        let over =
            |v: u8, a: u8| ((u32::from(v) * u32::from(a) + 255 * (255 - u32::from(a))) / 255) as u8;
        let rgb: Vec<u8> = picture
            .quads()
            .iter()
            .flat_map(|p| [0, 1, 2].map(|i| over(p[i], p[3])))
            .collect();
        encoder.encode(&rgb, w, h, ExtendedColorType::Rgb8)
    }
    .or_kind(ErrorKind::Unsupported, "encoding a page")?;
    Ok(out)
}

/// The caller already works on several pages at once.
fn still(quality: u8, codec: heifer::EncodeCodec) -> heifer::EncodeOptions {
    heifer::EncodeOptions::new()
        .with_codec(codec)
        .with_quality(quality)
        .with_max_threads(1)
}
fn through_heifer(picture: &Picture, options: &heifer::EncodeOptions) -> Result<Vec<u8>> {
    let (w, h) = picture.size();
    if let Some(gray) = lightness(picture) {
        heifer::encode_gray8(w, h, &gray, options)
    } else {
        heifer::encode_rgba8(w, h, picture.pixels(), options)
    }
    .or_kind(ErrorKind::Unsupported, "encoding a page")
}

fn jxl(picture: &Picture, quality: u8) -> Result<Vec<u8>> {
    let (w, h) = (picture.width() as usize, picture.height() as usize);
    let mut config = jixel::EncodeConfig::default()
        .with_quality(f32::from(quality))
        .with_lossless(quality >= 100);
    config.num_threads = 1;
    if let Some(gray) = lightness(picture) {
        jixel::encode_image_gray(&gray, w, h, &config)
    } else if picture.is_opaque() {
        jixel::encode_image(&colours(picture), w, h, &config)
    } else {
        jixel::encode_image_with_alpha(picture.pixels(), w, h, &config)
    }
    .map_err(|e| Error::new(ErrorKind::Unsupported, format!("encoding a page: {e:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DecodeOptions, decode};

    const FORMATS: [ImageFormat; 4] = [
        ImageFormat::Jpeg,
        ImageFormat::Webp,
        ImageFormat::Avif,
        ImageFormat::Jxl,
    ];

    /// Ink, a ramp and dots.
    fn page(w: u32, h: u32, colour: bool, clear: bool) -> Picture {
        let pixels: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let v = match (x / 16 + y / 16) % 3 {
                    0 => 255 - (x * 160 / w) as u8,
                    1 if x % 16 < 3 => 10,
                    1 => 245,
                    _ => 120,
                };
                let alpha = if clear && y < h / 2 { 0 } else { 255 };
                if colour {
                    [v, v / 2 + 60, 200 - v / 2, alpha]
                } else {
                    [v, v, v, alpha]
                }
            })
            .collect();
        Picture::inspect(w, h, pixels).unwrap()
    }
    fn again(raw: &[u8]) -> Picture {
        decode(raw, &DecodeOptions::default()).unwrap()
    }
    fn far(a: &Picture, b: &Picture) -> f64 {
        assert_eq!(a.size(), b.size());
        let sum: u64 = a
            .pixels()
            .iter()
            .zip(b.pixels().iter())
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        sum as f64 / a.pixels().len() as f64
    }

    #[test]
    fn every_format_gives_the_same_page_back() {
        for (w, h) in [(1, 1), (7, 3), (161, 243)] {
            for colour in [false, true] {
                let page = page(w, h, colour, false);
                for format in FORMATS {
                    let raw = encode(&page, format, 90).unwrap();
                    assert_eq!(ImageFormat::sniff(&raw), Some(format));
                    let back = again(&raw);
                    let far = far(&page, &back);
                    assert!(far < 6., "{format:?} {w}×{h} colour {colour}: {far}");
                    assert!(back.is_opaque());
                    // Lossy WebP keeps colours apart from lightness, and rounds them.
                    let grey = |p: &[u8; 4]| p[0].abs_diff(p[1]) <= 1 && p[1].abs_diff(p[2]) <= 1;
                    assert!(
                        colour || back.quads().iter().all(grey),
                        "{format:?} {w}×{h}"
                    );
                }
            }
        }
    }

    #[test]
    fn png_and_the_highest_quality_of_webp_and_jpeg_xl_lose_nothing() {
        for (colour, clear) in [(false, false), (true, false), (true, true)] {
            let page = page(161, 242, colour, clear);
            for format in [ImageFormat::Png, ImageFormat::Webp, ImageFormat::Jxl] {
                let back = again(&encode(&page, format, 100).unwrap());
                // What is under full transparency cannot be seen.
                let same = page
                    .quads()
                    .iter()
                    .zip(back.quads())
                    .all(|(a, b)| a == b || a[3] == 0 && b[3] == 0);
                assert!(same, "{format:?} colour {colour} clear {clear}");
            }
        }
    }

    #[test]
    fn transparency_stays_except_in_jpeg() {
        let page = page(161, 242, true, true);
        for format in FORMATS {
            let back = again(&encode(&page, format, 90).unwrap());
            let above = back.pixel(80, 20);
            if format == ImageFormat::Jpeg {
                assert_eq!(above, [255; 4]);
            } else {
                assert_eq!(above[3], 0, "{format:?}");
            }
            assert_eq!(back.pixel(80, 220)[3], 255, "{format:?}");
        }
    }

    #[test]
    fn a_strip_too_tall_for_webp_is_refused() {
        let strip = page(16, 17_000, false, false);
        let error = encode(&strip, ImageFormat::Webp, 80).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert_eq!(
            again(&encode(&strip, ImageFormat::Jpeg, 80).unwrap()).size(),
            strip.size()
        );
    }
}
