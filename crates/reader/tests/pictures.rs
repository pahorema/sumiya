//! Decoding every format, straight and odd.
mod common;
use common::{encode, *};
use image::{DynamicImage, ImageFormat as F, Rgba, RgbaImage};
use sumiya_core::{CancellationToken, ErrorKind, Picture};
use sumiya_reader::*;

fn full(bytes: &[u8]) -> Picture {
    decode(bytes, &DecodeOptions::default()).unwrap_or_else(|e| panic!("{e:#}"))
}
fn near(a: [u8; 4], b: [u8; 4], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= tolerance)
}
/// A picture whose four corners tell which way it is turned.
fn corners(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        Rgba(match (x < w / 2, y < h / 2) {
            (true, true) => [230, 20, 20, 255],
            (false, true) => [20, 200, 20, 255],
            (true, false) => [20, 20, 220, 255],
            (false, false) => [240, 240, 240, 255],
        })
    })
}

#[test]
fn lossless_formats_keep_every_pixel() {
    let source = corners(37, 23);
    let alpha = RgbaImage::from_fn(37, 23, |x, y| {
        Rgba([x as u8 * 5, y as u8 * 9, 40, (x * 6) as u8])
    });
    for (format, ours) in [
        (F::Png, ImageFormat::Png),
        (F::WebP, ImageFormat::Webp),
        (F::Bmp, ImageFormat::Bmp),
        (F::Tiff, ImageFormat::Tiff),
    ] {
        for picture in [&source, &alpha] {
            let raw = encode(&DynamicImage::ImageRgba8(picture.clone()), format);
            let head = probe(&raw).unwrap();
            assert_eq!(
                (head.size(), head.format, head.animated),
                ((37, 23), ours, false)
            );
            let p = full(&raw);
            assert!(p.pixels()[..] == picture.as_raw()[..], "{ours:?}");
            assert_eq!(p.is_opaque(), picture == &source, "{ours:?}");
        }
        let rgb = DynamicImage::ImageRgba8(source.clone()).into_rgb8();
        let p = full(&encode(&rgb.into(), format));
        assert!(p.pixels()[..] == source.as_raw()[..] && p.is_opaque() && !p.is_gray());
    }
    let gif = encode(&DynamicImage::ImageRgba8(source.clone()), F::Gif);
    let p = full(&gif);
    assert!(near(p.pixel(1, 1), [230, 20, 20, 255], 6) && p.size() == (37, 23));
    assert!(!probe(&gif).unwrap().animated);
}

#[test]
fn lossless_webp_alpha_is_a_hint_not_a_reason_to_discard_pixels() {
    let source = RgbaImage::from_fn(29, 18, |x, y| Rgba([35, 83, 211, (x * 7 + y) as u8]));
    let mut raw = encode(&DynamicImage::ImageRgba8(source.clone()), F::WebP);
    assert_eq!(&raw[12..16], b"VP8L");
    raw[24] &= !0x10;
    let decoded = full(&raw);
    assert_eq!(decoded.pixels().as_ref(), source.as_raw());
    assert!(!decoded.is_opaque());
}

#[test]
fn deep_gray_and_palette_png() {
    let deep = image::ImageBuffer::<image::Luma<u16>, _>::from_fn(10, 4, |x, _| {
        image::Luma([x as u16 * 6000])
    });
    let p = full(&encode(&DynamicImage::ImageLuma16(deep), F::Png));
    assert!(p.is_gray() && p.is_opaque());
    assert_eq!(p.pixel(9, 0), [210, 210, 210, 255]);

    let mut raw = Vec::new();
    let mut encoder = png::Encoder::new(&mut raw, 5, 2);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::Two);
    encoder.set_palette(vec![0, 0, 0, 255, 0, 0, 0, 0, 255]);
    encoder.set_trns(vec![255, 255, 0]);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(&[0b00_01_10_00, 0b01_000000, 0, 0])
        .unwrap();
    writer.finish().unwrap();
    let p = full(&raw);
    assert_eq!(p.pixel(1, 0), [255, 0, 0, 255]);
    assert_eq!(p.pixel(2, 0)[3], 0);
    assert_eq!(p.pixel(4, 0), [255, 0, 0, 255]);
    assert!(!p.is_opaque() && !p.is_gray());
    assert!(probe(&raw).unwrap().alpha);
}

#[test]
fn interlaced_gray_alpha_png_keeps_every_sample() {
    use std::io::Write;
    // Adam7 order on a 3 × 3 canvas. Each pixel carries its index and an alpha.
    let mut data = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    for row in [&[0][..], &[2], &[6, 8], &[1], &[7], &[3, 4, 5]] {
        data.write_all(&[0]).unwrap();
        for &v in row {
            data.write_all(&[v, 255 - v]).unwrap();
        }
    }
    let mut raw = Vec::new();
    let mut info = png::Info::with_size(3, 3);
    info.color_type = png::ColorType::GrayscaleAlpha;
    info.interlaced = true;
    let mut writer = png::Encoder::with_info(&mut raw, info)
        .unwrap()
        .write_header()
        .unwrap();
    writer
        .write_chunk(png::chunk::IDAT, &data.finish().unwrap())
        .unwrap();
    writer.finish().unwrap();
    let picture = full(&raw);
    for (v, pixel) in (0u8..9).zip(picture.quads()) {
        assert_eq!(*pixel, [v, v, v, 255 - v]);
    }
    assert!(picture.is_gray() && !picture.is_opaque());
    assert_eq!(
        decode_scaled(&raw, 2).unwrap(),
        shrink(&picture, 2).unwrap()
    );
}

#[test]
fn opaque_rgba_png_cover_keeps_its_opacity() {
    let raw = encode(&corners(17, 23).into(), F::Png);
    let small = decode_scaled(&raw, 9).unwrap();
    assert!(small.is_opaque());
    assert!(small.quads().iter().all(|p| p[3] == 255));
}

#[test]
fn only_the_first_frame_of_moving_pictures() {
    let mut raw = Vec::new();
    let mut encoder = png::Encoder::new(&mut raw, 2, 2);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_animated(3, 0).unwrap();
    let mut writer = encoder.write_header().unwrap();
    for n in 1..=3 {
        writer.write_image_data(&[n * 50; 12]).unwrap();
    }
    writer.finish().unwrap();
    assert!(probe(&raw).unwrap().animated);
    assert_eq!(full(&raw).pixel(0, 0), [50, 50, 50, 255]);

    let mut raw = Vec::new();
    let mut encoder = image::codecs::gif::GifEncoder::new(&mut raw);
    for n in 1..=2u8 {
        encoder
            .encode_frame(image::Frame::new(RgbaImage::from_pixel(
                9,
                9,
                Rgba([n * 100, 0, 0, 255]),
            )))
            .unwrap();
    }
    drop(encoder);
    assert!(probe(&raw).unwrap().animated);
    assert!(near(full(&raw).pixel(4, 4), [100, 0, 0, 255], 8));
}

#[test]
fn jpeg_full_and_small() {
    let raw = jpeg(1600, 2400, 3);
    let head = probe(&raw).unwrap();
    assert_eq!(
        (head.size(), head.format),
        ((1600, 2400), ImageFormat::Jpeg)
    );
    let p = full(&raw);
    assert!(p.is_opaque() && !p.is_gray() && p.size() == (1600, 2400));
    let original = drawing(1600, 2400, 3);
    let [r, g, b] = original.get_pixel(30, 30).0;
    assert!(near(p.pixel(30, 30), [r, g, b, 255], 12));

    for side in [3000, 2400, 1500, 700, 256, 40, 1] {
        let small = decode_scaled(&raw, side).unwrap();
        assert_eq!(small.size(), thumbnail_size((1600, 2400), side), "{side}");
        // Reduced by the decoder or by us, the picture is the same.
        let slow = shrink(&p, side).unwrap();
        let worst = small
            .quads()
            .iter()
            .zip(slow.quads())
            .map(|(a, b)| {
                a.iter()
                    .zip(b)
                    .map(|(a, b)| u32::from(a.abs_diff(*b)))
                    .sum::<u32>()
            })
            .sum::<u32>() as f32
            / small.quads().len() as f32
            / 3.;
        assert!(worst < 6., "{side}: {worst}");
    }

    let gray = DynamicImage::ImageLuma8(DynamicImage::ImageRgb8(original).into_luma8());
    let raw = encode(&gray, F::Jpeg);
    assert!(probe(&raw).unwrap().gray && full(&raw).is_gray());
    assert!(decode_scaled(&raw, 300).unwrap().is_gray());
}

#[test]
fn jpeg_thumbnails_keep_the_original_ratio_after_decoder_rounding() {
    for size in [(81, 160), (160, 81)] {
        let raw = jpeg(size.0, size.1, 1);
        // An eighth of 81 rounds up to 11 in the codec, but to 10 on screen.
        assert_eq!(
            decode_scaled(&raw, 20).unwrap().size(),
            thumbnail_size(size, 20)
        );
    }
}

#[test]
fn small_versions_of_other_formats() {
    let source = drawing(900, 1300, 5);
    let whole = Picture::inspect(
        900,
        1300,
        DynamicImage::ImageRgb8(source.clone())
            .into_rgba8()
            .into_raw(),
    )
    .unwrap();
    let wanted = shrink(&whole, 200).unwrap();
    for format in [F::Png, F::WebP, F::Bmp, F::Tiff] {
        let small = decode_scaled(&encode(&source.clone().into(), format), 200).unwrap();
        assert_eq!(small, wanted, "{format:?}");
    }
}

/// An EXIF block that only says how to turn the picture.
fn exif(orientation: u8) -> Vec<u8> {
    let mut out = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
    out.extend([orientation, 0, 0, 0, 0, 0, 0, 0]);
    out
}

fn orient(raw: &mut Vec<u8>, orientation: u8) {
    let exif = exif(orientation);
    let mut segment = vec![0xff, 0xe1];
    segment.extend((exif.len() as u16 + 8).to_be_bytes());
    segment.extend(b"Exif\0\0");
    segment.extend(&exif);
    raw.splice(2..2, segment);
}

#[test]
fn a_turned_webp_is_measured_after_the_exif_at_its_end() {
    let mut raw = encode(&DynamicImage::ImageRgb8(scanned(160, 240, 1)), F::WebP);
    assert!(raw.len() > 4096);
    raw.splice(12..12, *b"VP8X\x0a\0\0\0\x08\0\0\0\x9f\0\0\xef\0\0");
    let orientation = exif(6);
    raw.extend(b"EXIF");
    raw.extend((orientation.len() as u32).to_le_bytes());
    raw.extend(orientation);
    let length = raw.len() as u32 - 8;
    raw[4..8].copy_from_slice(&length.to_le_bytes());
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("1.webp"), &raw).unwrap();
    let book = Book::open(dir.path()).unwrap();
    assert_eq!(book.head(0, &ctl()).unwrap().size(), (240, 160));
    assert_eq!(book.dims(0), Some(full(&raw).size()));
}

#[test]
fn turned_pictures() {
    let red = [230, 20, 20, 255];
    // Where the corner that was top left ends up: left or right, top or bottom.
    for (orientation, left, top) in [
        (1, true, true),
        (2, false, true),
        (3, false, false),
        (4, true, false),
        (5, true, true),
        (6, false, true),
        (7, false, false),
        (8, true, false),
    ] {
        let mut raw = encode(
            &DynamicImage::ImageRgba8(corners(40, 64)).into_rgb8().into(),
            F::Jpeg,
        );
        orient(&mut raw, orientation);
        let size = if orientation < 5 { (40, 64) } else { (64, 40) };
        assert_eq!(probe(&raw).unwrap().size(), size, "{orientation}");
        for (picture, scale) in [(full(&raw), 1), (decode_scaled(&raw, 32).unwrap(), 2)] {
            let (w, h) = picture.size();
            assert_eq!((w * scale, h * scale), size, "{orientation}");
            let x = if left { 3 } else { w - 4 };
            let y = if top { 3 } else { h - 4 };
            assert!(
                near(picture.pixel(x, y), red, 25),
                "{orientation} {:?}",
                picture.pixel(x, y)
            );
        }
    }
    // The same rule by hand for the four corners of a quarter turn.
    let mut raw = Vec::new();
    let mut encoder = png::Encoder::new(&mut raw, 2, 1);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header().unwrap();
    writer.write_chunk(png::chunk::eXIf, &exif(6)).unwrap();
    writer.write_image_data(&[10, 200]).unwrap();
    writer.finish().unwrap();
    let p = full(&raw);
    assert_eq!(
        (p.size(), p.pixel(0, 0)[0], p.pixel(0, 1)[0]),
        ((1, 2), 10, 200)
    );
}

#[test]
fn colour_profiles() {
    // Fully saturated green of a wider space is outside sRGB; a middle colour moves.
    let with_profile = |profile: &moxcms::ColorProfile, color: [u8; 3]| {
        let mut raw = Vec::new();
        let mut info = png::Info::with_size(4, 4);
        info.color_type = png::ColorType::Rgb;
        info.bit_depth = png::BitDepth::Eight;
        info.icc_profile = Some(profile.encode().unwrap().into());
        let mut writer = png::Encoder::with_info(&mut raw, info)
            .unwrap()
            .write_header()
            .unwrap();
        writer.write_image_data(&color.repeat(16)).unwrap();
        writer.finish().unwrap();
        full(&raw).pixel(1, 1)
    };
    let adobe = with_profile(&moxcms::ColorProfile::new_adobe_rgb(), [100, 150, 100]);
    assert!(adobe[0] < 90 && adobe[1].abs_diff(150) <= 3, "{adobe:?}");
    let same = with_profile(&moxcms::ColorProfile::new_srgb(), [100, 150, 100]);
    assert_eq!(same, [100, 150, 100, 255]);

    // A gray profile lighter than sRGB, as scanners write them.
    let mut raw = Vec::new();
    let mut info = png::Info::with_size(2, 2);
    info.color_type = png::ColorType::Grayscale;
    info.bit_depth = png::BitDepth::Eight;
    info.icc_profile = Some(
        moxcms::ColorProfile::new_gray_with_gamma(1.8)
            .encode()
            .unwrap()
            .into(),
    );
    let mut writer = png::Encoder::with_info(&mut raw, info)
        .unwrap()
        .write_header()
        .unwrap();
    writer.write_image_data(&[128; 4]).unwrap();
    writer.finish().unwrap();
    let p = full(&raw);
    // The limit counts pixels, not bytes of the embedded profile.
    let options = DecodeOptions {
        max_pixels: 4,
        ..DecodeOptions::default()
    };
    assert_eq!(decode(&raw, &options).unwrap(), p);
    assert!(
        p.is_gray() && (140..150).contains(&p.pixel(0, 0)[0]),
        "{:?}",
        p.pixel(0, 0)
    );
}

/// The smallest encoder that can write what common ones do not: any number of
/// components, any marker, progressive scans. Every block has a single colour.
fn flat_jpeg(
    blocks: (u16, u16),
    color: &[u8],
    adobe: Option<u8>,
    progressive: bool,
    icc: Option<&[u8]>,
) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8];
    let mut segment = |marker: u8, body: &[u8]| {
        out.extend([0xff, marker]);
        out.extend((body.len() as u16 + 2).to_be_bytes());
        out.extend(body);
    };
    if let Some(transform) = adobe {
        let mut body = b"Adobe\0\x64\0\0\0\0".to_vec();
        body.push(transform);
        segment(0xee, &body);
    }
    if let Some(icc) = icc {
        let pieces: Vec<&[u8]> = icc.chunks(60_000).collect();
        for (i, piece) in pieces.iter().enumerate() {
            let mut body = b"ICC_PROFILE\0".to_vec();
            body.extend([i as u8 + 1, pieces.len() as u8]);
            body.extend(*piece);
            segment(0xe2, &body);
        }
    }
    let mut table = vec![0];
    table.extend([8; 64]);
    segment(0xdb, &table);
    let n = color.len() as u8;
    let mut frame = vec![8];
    frame.extend((blocks.1 * 8).to_be_bytes());
    frame.extend((blocks.0 * 8).to_be_bytes());
    frame.push(n);
    (1..=n).for_each(|id| frame.extend([id, 0x11, 0]));
    segment(if progressive { 0xc2 } else { 0xc0 }, &frame);
    // DC sizes 0 to 8 with four bit codes; AC has the end of block alone.
    let mut dc = vec![0, 0, 0, 0, 9];
    dc.extend([0; 12]);
    dc.extend(0..9);
    segment(0xc4, &dc);
    let mut ac = vec![0x10, 1];
    ac.extend([0; 15]);
    ac.push(0);
    segment(0xc4, &ac);
    let mut scan = vec![n];
    (1..=n).for_each(|id| scan.extend([id, 0]));
    scan.extend(if progressive { [0, 0, 0] } else { [0, 63, 0] });
    segment(0xda, &scan);

    let mut bits: Vec<bool> = Vec::new();
    let mut put =
        |value: u32, len: u32| (0..len).rev().for_each(|i| bits.push(value >> i & 1 == 1));
    for block in 0..u32::from(blocks.0) * u32::from(blocks.1) {
        for level in color {
            // With a step of 8 the DC term is the level itself, around 128.
            let delta = if block == 0 {
                i32::from(*level) - 128
            } else {
                0
            };
            let size = 32 - delta.unsigned_abs().leading_zeros();
            put(size, 4);
            let code = if delta < 0 {
                delta + (1 << size) - 1
            } else {
                delta
            };
            put(code as u32, size);
            if !progressive {
                put(0, 1);
            }
        }
    }
    while !bits.len().is_multiple_of(8) {
        bits.push(true);
    }
    for byte in bits.chunks(8) {
        let byte = byte.iter().fold(0u8, |b, bit| b << 1 | u8::from(*bit));
        out.push(byte);
        if byte == 0xff {
            out.push(0);
        }
    }
    out.extend([0xff, 0xd9]);
    out
}

#[test]
fn turned_jpeg_with_height_after_the_scan() {
    let mut raw = flat_jpeg((3, 2), &[90], None, false, None);
    let frame = raw.windows(2).position(|m| m == [0xff, 0xc0]).unwrap();
    raw[frame + 5..frame + 7].fill(0);
    let end = raw.len() - 2;
    raw.splice(end..end, [0xff, 0xdc, 0, 4, 0, 16]);
    orient(&mut raw, 6);
    let options = DecodeOptions {
        max_pixels: 1024,
        ..DecodeOptions::default()
    };
    let p = decode(&raw, &options).unwrap();
    assert_eq!(p.size(), (16, 24));
    assert!(near(p.pixel(15, 23), [90, 90, 90, 255], 1));
}

#[test]
fn unusual_jpegs() {
    for progressive in [false, true] {
        let gray = full(&flat_jpeg((3, 2), &[90], None, progressive, None));
        assert!(
            gray.size() == (24, 16)
                && gray.is_gray()
                && near(gray.pixel(23, 15), [90, 90, 90, 255], 1)
        );
        // Red in YCbCr.
        let red = full(&flat_jpeg((3, 2), &[76, 85, 255], None, progressive, None));
        assert!(
            near(red.pixel(5, 5), [254, 0, 0, 255], 3),
            "{:?}",
            red.pixel(5, 5)
        );
        // Stored without conversion, as Adobe marks it.
        let rgb = full(&flat_jpeg(
            (3, 2),
            &[10, 200, 90],
            Some(0),
            progressive,
            None,
        ));
        assert!(
            near(rgb.pixel(5, 5), [10, 200, 90, 255], 2),
            "{:?}",
            rgb.pixel(5, 5)
        );
        // Inks are stored upside down: no cyan, some magenta, much yellow, a little black.
        let cmyk = full(&flat_jpeg(
            (3, 2),
            &[255, 180, 60, 230],
            Some(0),
            progressive,
            None,
        ));
        assert!(
            near(cmyk.pixel(5, 5), [230, 162, 54, 255], 4),
            "{:?}",
            cmyk.pixel(5, 5)
        );
        assert!(cmyk.is_opaque() && !cmyk.is_gray());
        // The same through YCCK: paper white in the three first channels.
        let white = full(&flat_jpeg(
            (3, 2),
            &[0, 128, 128, 255],
            Some(2),
            progressive,
            None,
        ));
        assert!(
            near(white.pixel(5, 5), [255, 255, 255, 255], 3),
            "{:?}",
            white.pixel(5, 5)
        );
    }
}

/// Windows has a profile for offset printing; other machines skip the comparison.
#[test]
fn inks_with_a_profile() {
    let Ok(icc) = std::fs::read(r"C:\Windows\System32\spool\drivers\color\RSWOP.icm") else {
        eprintln!("no CMYK profile on this machine");
        return;
    };
    let show = |inks: [u8; 4], adobe| {
        full(&flat_jpeg((2, 2), &inks, Some(adobe), false, Some(&icc))).pixel(3, 3)
    };
    let paper = show([255; 4], 0);
    assert!(paper[..3].iter().all(|c| *c > 235), "{paper:?}");
    let black = show([255, 255, 255, 0], 0);
    assert!(black[..3].iter().all(|c| *c < 80), "{black:?}");
    // Full cyan ink is a muted blue on paper, not the pure one of a screen.
    let cyan = show([0, 255, 255, 255], 0);
    assert!(
        cyan[0] < 60 && (130..200).contains(&cyan[1]) && cyan[2] > 190,
        "{cyan:?}"
    );
    let ycck = show([0, 128, 128, 255], 2);
    assert!(near(ycck, paper, 4), "{ycck:?} {paper:?}");
}

#[test]
fn jpeg_xl() {
    use zune_core::{bit_depth::BitDepth, colorspace::ColorSpace, options::EncoderOptions};
    let source = corners(70, 50);
    for (pixels, space) in [
        (source.as_raw().clone(), ColorSpace::RGBA),
        (
            DynamicImage::ImageRgba8(source.clone())
                .into_rgb8()
                .into_raw(),
            ColorSpace::RGB,
        ),
        (
            DynamicImage::ImageRgba8(source.clone())
                .into_luma8()
                .into_raw(),
            ColorSpace::Luma,
        ),
    ] {
        let options = EncoderOptions::new(70, 50, space, BitDepth::Eight);
        let mut raw = Vec::new();
        zune_jpegxl::JxlSimpleEncoder::new(&pixels, options)
            .encode(&mut raw)
            .unwrap();
        let head = probe(&raw).unwrap();
        assert_eq!((head.size(), head.format), ((70, 50), ImageFormat::Jxl));
        let p = full(&raw);
        assert!(p.is_opaque());
        if space == ColorSpace::Luma {
            assert!(head.gray && p.is_gray());
        } else {
            assert!(
                p.quads()
                    .iter()
                    .zip(source.pixels())
                    .all(|(a, b)| near(*a, b.0, 1)),
                "{space:?}"
            );
        }
        assert_eq!(decode_scaled(&raw, 35).unwrap().size(), (35, 25));
    }
}

#[test]
fn jpeg_xl_box_header_across_a_read_boundary() {
    use zune_core::{bit_depth::BitDepth, colorspace::ColorSpace, options::EncoderOptions};
    let mut stream = Vec::new();
    let settings = EncoderOptions::new(17, 13, ColorSpace::RGB, BitDepth::Eight);
    zune_jpegxl::JxlSimpleEncoder::new(&[25, 50, 75].repeat(17 * 13), settings)
        .encode(&mut stream)
        .unwrap();
    let mut raw = b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x14ftypjxl \0\0\0\0jxl ".to_vec();
    // Only the size field of jxlc fits in the first 4096 bytes.
    raw.extend((4092 - raw.len() as u32).to_be_bytes());
    raw.extend(b"free");
    raw.resize(4092, 0);
    raw.extend((8 + stream.len() as u32).to_be_bytes());
    raw.extend(b"jxlc");
    raw.extend(&stream);
    assert_eq!(probe(&raw).unwrap().size(), (17, 13));
    assert_eq!(full(&raw), full(&stream));
}

#[test]
fn avif_through_the_system() {
    let raw = include_bytes!("fixtures/tiny.avif");
    assert_eq!(
        sumiya_core::digest(raw),
        "3b7a8eef5d677d76058ba8d95b2e98dc0bb15fe42c70f2acd80ce8652657326a"
    );
    let head = probe(raw).unwrap();
    assert_eq!(head.format, ImageFormat::Avif);
    match decode(raw, &DecodeOptions::default()) {
        Ok(p) => assert_eq!(p.size(), head.size()),
        // Windows can list the format and still lack the part for AV1, as its servers do;
        // Linux may have no `libheif`.
        // Either way the reader is told what to install.
        Err(e) => assert_eq!(
            (e.kind(), e.message_key()),
            (ErrorKind::Component, "error-codec-missing"),
            "{e:#}"
        ),
    }
}

#[test]
fn heads_from_the_first_bytes_only() {
    let page = jpeg(1000, 1400, 1);
    assert_eq!(probe(&page[..1024]).unwrap().size(), (1000, 1400));
    assert_eq!(probe(&page[..20]).unwrap_err().kind(), ErrorKind::Corrupt);
    let page = png(500, 700, 1);
    assert_eq!(probe(&page[..64]).unwrap().size(), (500, 700));
    let e = probe(b"<html>403 Forbidden</html>").unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Unsupported, "error-page-format")
    );
    assert!(probe(b"").is_err());
}

#[test]
fn refuses_the_absurd_and_stops_when_asked() {
    // A header that promises 60000 × 60000 pixels.
    let mut raw = png(10, 10, 1);
    raw[16..20].copy_from_slice(&60_000u32.to_be_bytes());
    raw[20..24].copy_from_slice(&60_000u32.to_be_bytes());
    let e = decode(&raw, &DecodeOptions::default()).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Unsupported, "error-page-dimensions")
    );
    let few = DecodeOptions {
        max_pixels: 1000,
        ..DecodeOptions::default()
    };
    assert!(decode(&png(40, 40, 1), &few).is_err());
    let cancel = CancellationToken::new();
    cancel.cancel();
    let stopped = DecodeOptions {
        cancel,
        ..DecodeOptions::default()
    };
    assert!(
        decode(&jpeg(400, 400, 1), &stopped)
            .unwrap_err()
            .is_cancelled()
    );
    let cut = png(300, 300, 1);
    let e = decode(&cut[..cut.len() / 2], &DecodeOptions::default()).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Corrupt, "error-page-damaged")
    );
}

#[test]
fn damaged_pictures_never_panic() {
    let page: DynamicImage = drawing(60, 80, 1).into();
    let mut samples: Vec<Vec<u8>> = [F::Png, F::Jpeg, F::WebP, F::Gif, F::Bmp, F::Tiff]
        .into_iter()
        .map(|f| encode(&page, f))
        .collect();
    samples.push(flat_jpeg((4, 4), &[1, 2, 3, 4], Some(2), true, None));
    samples.push(include_bytes!("fixtures/tiny.avif").to_vec());
    let mut seed = 0x9e37_79b9_u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    for sample in samples {
        for round in 0..60 {
            let mut bad = sample.clone();
            for _ in 0..1 + round % 5 {
                let at = random() % bad.len().min(if round % 2 == 0 { 200 } else { usize::MAX });
                bad[at] = random() as u8;
            }
            if round % 7 == 0 {
                bad.truncate(random() % sample.len());
            }
            let options = DecodeOptions {
                max_pixels: 4_000_000,
                ..DecodeOptions::default()
            };
            let _ = probe(&bad);
            let _ = decode(&bad, &options);
        }
    }
}

/// Windows can write HEIC only with the HEVC extension installed: without it there is
/// nothing to read either.
#[cfg(windows)]
#[test]
fn heic_through_windows() {
    use windows::{
        Graphics::Imaging::{BitmapAlphaMode, BitmapEncoder, BitmapPixelFormat},
        Storage::Streams::{DataReader, InMemoryRandomAccessStream},
    };
    let make = || -> windows::core::Result<Vec<u8>> {
        let stream = InMemoryRandomAccessStream::new()?;
        let encoder =
            BitmapEncoder::CreateAsync(BitmapEncoder::HeifEncoderId()?, &stream)?.join()?;
        let source = corners(128, 64);
        encoder.SetPixelData(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Ignore,
            128,
            64,
            96.,
            96.,
            source.as_raw(),
        )?;
        encoder.FlushAsync()?.join()?;
        let mut raw = vec![0; stream.Size()? as usize];
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        reader.LoadAsync(raw.len() as u32)?.join()?;
        reader.ReadBytes(&mut raw)?;
        Ok(raw)
    };
    let raw = match make() {
        Ok(raw) => raw,
        Err(e) => {
            eprintln!("HEIC cannot be written here: {e}");
            return;
        }
    };
    let head = probe(&raw).unwrap();
    assert_eq!((head.size(), head.format), ((128, 64), ImageFormat::Heic));
    let p = full(&raw);
    assert_eq!(p.size(), (128, 64));
    assert!(
        near(p.pixel(10, 10), [230, 20, 20, 255], 30),
        "{:?}",
        p.pixel(10, 10)
    );
    assert_eq!(decode_scaled(&raw, 32).unwrap().size(), (32, 16));
}

#[test]
#[ignore = "160 megapixels: run it with --release"]
fn the_longest_strips() {
    let (w, h) = (3400, 47_000);
    let mut raw = Vec::new();
    let mut encoder = png::Encoder::new(&mut raw, w, h);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_compression(png::Compression::Fast);
    let line: Vec<u8> = (0..w * 3).map(|x| (x / 40) as u8).collect();
    encoder
        .write_header()
        .unwrap()
        .write_image_data(&line.repeat(h as usize))
        .unwrap();
    let start = std::time::Instant::now();
    // More than fit at once: they wait for each other instead of filling the memory.
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                let p = full(&raw);
                assert_eq!(p.size(), (w, h));
                assert_eq!(rows(&p, 40_000..41_000).len(), (w * 1000 * 4) as usize);
            });
        }
    });
    let whole = start.elapsed();
    let start = std::time::Instant::now();
    assert_eq!(decode_scaled(&raw, 1200).unwrap().size(), (87, 1200));
    eprintln!("three whole {whole:?}, one small {:?}", start.elapsed());

    let strip = scanned_jpeg(1600, 47_900, 1);
    let start = std::time::Instant::now();
    assert_eq!(full(&strip).size(), (1600, 47_900));
    eprintln!("JPEG strip of 77 megapixels {:?}", start.elapsed());
}
