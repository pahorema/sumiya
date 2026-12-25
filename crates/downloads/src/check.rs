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
    let whole = match format {
        ImageFormat::Jpeg => jpeg(raw),
        ImageFormat::Png => png(raw),
        ImageFormat::Gif => gif(raw),
        ImageFormat::Webp => webp(raw),
        ImageFormat::Bmp => {
            let size = u32::from_le_bytes(raw[2..6].try_into().unwrap()) as usize;
            let pixels = u32::from_le_bytes(raw[10..14].try_into().unwrap()) as usize;
            Some(pixels >= 26 && pixels < size && size <= raw.len())
        }
        ImageFormat::Tiff => tiff(raw),
        // A bare JPEG XL codestream has no enclosing length or end marker.
        ImageFormat::Jxl if raw.starts_with(b"\xff\x0a") => Some(true),
        ImageFormat::Avif | ImageFormat::Heic | ImageFormat::Jxl => boxes(raw, format),
    }
    .unwrap_or(false);
    Ok(Checked { format, whole })
}

/// A copy for export or relocation cannot be fixed by retrying the same bytes.
pub(crate) fn complete(raw: &[u8], index: u32) -> Result<ImageFormat> {
    let checked = check(raw)?;
    ensure!(checked.whole, Corrupt, "page {index} is damaged");
    Ok(checked.format)
}

// Skip the segments before the first scan. An EXIF thumbnail has its own end
// marker, even when the main picture was cut in the middle.
fn jpeg(mut data: &[u8]) -> Option<bool> {
    loop {
        data = data.strip_prefix(&[0xff])?;
        while let Some(rest) = data.strip_prefix(&[0xff]) {
            data = rest;
        }
        let (&marker, rest) = data.split_first()?;
        data = rest;
        match marker {
            0x01 | 0xd0..=0xd8 => continue,
            0x00 | 0xd9 => return None,
            _ => {}
        }
        let len = u16::from_be_bytes(*data.first_chunk()?) as usize;
        if len < 2 {
            return None;
        }
        data = data.get(len..)?;
        if marker == 0xda {
            return Some(data.get(1..)?.windows(2).rev().any(|w| w == [0xff, 0xd9]));
        }
    }
}

fn png(raw: &[u8]) -> Option<bool> {
    let mut data = raw.get(8..)?.strip_prefix(b"\0\0\0\rIHDR")?.get(17..)?;
    let mut pixels = false;
    loop {
        let len = u32::from_be_bytes(*data.first_chunk()?) as usize;
        match data.get(4..8)? {
            b"IDAT" => pixels |= len != 0,
            // The empty IEND chunk has a fixed CRC. Its name alone can occur
            // inside an earlier chunk or survive a cut through the CRC.
            b"IEND" => return Some(pixels && data.starts_with(b"\0\0\0\0IEND\xaeB`\x82")),
            _ => {}
        }
        data = data.get(12 + len..)?;
    }
}

fn gif(raw: &[u8]) -> Option<bool> {
    let table = |flags: u8| {
        if flags & 0x80 == 0 {
            0
        } else {
            6 << (flags & 7)
        }
    };
    let mut data = raw.get(13 + table(*raw.get(10)?)..)?;
    let mut frame = false;
    loop {
        data = match data.first()? {
            0x3b => return Some(frame),
            0x21 => data.get(2..)?,
            0x2c => {
                let blocks = data.get(11 + table(*data.get(9)?)..)?;
                if *blocks.first()? == 0 {
                    return None;
                }
                frame = true;
                blocks
            }
            _ => return None,
        };
        // Both extensions and images consist of length-prefixed sub-blocks.
        loop {
            let (&len, rest) = data.split_first()?;
            data = rest.get(len as usize..)?;
            if len == 0 {
                break;
            }
        }
    }
}

fn webp(raw: &[u8]) -> Option<bool> {
    let end = 8 + u32::from_le_bytes(*raw.get(4..)?.first_chunk()?) as usize;
    let mut at = 12;
    let mut pixels = false;
    while at < end {
        let name = raw.get(at..at + 4)?;
        let len = u32::from_le_bytes(*raw.get(at + 4..)?.first_chunk()?) as usize;
        at += 8 + len;
        if at > end || at > raw.len() {
            return None;
        }
        pixels |= len != 0 && matches!(name, b"VP8 " | b"VP8L" | b"ANMF");
        // Some encoders omit the last padding byte. Never excuse a lost
        // byte of the image itself, even when the RIFF size is just one off.
        at += len % 2;
    }
    Some(pixels)
}

// TIFF has no trailer. Check the extents of the first image's strips or tiles,
// including the case where the directory precedes the pixels.
fn tiff(raw: &[u8]) -> Option<bool> {
    let little = raw.starts_with(b"II");
    let value = |bytes: &[u8]| -> Option<usize> {
        Some(match (little, bytes) {
            (true, &[a, b]) => u16::from_le_bytes([a, b]) as usize,
            (false, &[a, b]) => u16::from_be_bytes([a, b]) as usize,
            (true, &[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]) as usize,
            (false, &[a, b, c, d]) => u32::from_be_bytes([a, b, c, d]) as usize,
            _ => return None,
        })
    };
    let dir = raw.get(value(raw.get(4..8)?)?..)?;
    let count = value(dir.get(..2)?)?;
    let entries = dir.get(2..2 + 12 * count)?.as_chunks::<12>().0;
    let values = |tag| {
        let entry = entries.iter().find(|e| value(&e[..2]) == Some(tag))?;
        let width = match value(&entry[2..4])? {
            3 => 2,
            4 => 4,
            _ => return None,
        };
        let len = value(&entry[4..8])? * width;
        let data = if len <= 4 {
            &entry[8..]
        } else {
            raw.get(value(&entry[8..])?..)?
        };
        Some(data.get(..len)?.chunks_exact(width))
    };
    let (offsets, sizes) = values(273)
        .zip(values(279))
        .or_else(|| values(324).zip(values(325)))?;
    if offsets.len() == 0 || offsets.len() != sizes.len() {
        return None;
    }
    for (offset, size) in offsets.zip(sizes) {
        if value(offset)? + value(size)? > raw.len() {
            return None;
        }
    }
    Some(true)
}

fn next_box<'a>(input: &mut &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
    let data = *input;
    let name = data.get(4..8)?;
    let (head, end) = match u32::from_be_bytes(*data.first_chunk()?) {
        0 => (8, data.len()),
        1 => (
            16,
            usize::try_from(u64::from_be_bytes(*data.get(8..)?.first_chunk()?)).ok()?,
        ),
        n => (8, n as usize),
    };
    let body = data.get(head..end)?;
    *input = &data[end..];
    Some((name, body))
}

fn boxes(mut data: &[u8], format: ImageFormat) -> Option<bool> {
    let mut pixels = false;
    while !data.is_empty() {
        let (name, body) = next_box(&mut data)?;
        if format == ImageFormat::Jxl {
            pixels |= match name {
                b"jxlc" => !body.is_empty(),
                // A fragmented codestream marks its last part in the high bit.
                b"jxlp" => body.len() >= 4 && body[0] & 0x80 != 0,
                _ => false,
            };
        } else if name == b"meta" {
            let mut children = body.get(4..)?;
            while !children.is_empty() {
                let (name, body) = next_box(&mut children)?;
                pixels |= name == b"idat" && !body.is_empty();
            }
        } else {
            pixels |= name == b"mdat" && !body.is_empty();
        }
    }
    Some(pixels)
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
            (Codec::Bmp, ImageFormat::Bmp),
            (Codec::Tiff, ImageFormat::Tiff),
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
            assert!(broken(&raw[..raw.len() * 3 / 4]), "{name:?}");
            if matches!(format, Codec::Jpeg | Codec::Png | Codec::Gif) {
                assert!(broken(&raw[..raw.len() - 1]), "{name:?}");
                // What a power cut leaves behind.
                let mut zeros = raw.clone();
                zeros[raw.len() * 3 / 4..].fill(0);
                assert!(broken(&zeros), "{name:?}");
            }
        }
        assert!(check(b"<html>blocked</html>").is_err());
        assert!(check(b"").is_err());
    }

    #[test]
    fn embedded_markers_are_not_page_ends() {
        let raw = sample(Codec::Jpeg, 77);
        let mut photo = b"\xff\xd8\xff\xe1".to_vec();
        photo.extend_from_slice(&((raw.len() + 2) as u16).to_be_bytes());
        photo.extend_from_slice(&raw);
        photo.extend_from_slice(&raw[2..]);
        assert!(check(&photo).unwrap().whole);
        photo.truncate(photo.len() - 2);
        assert!(!check(&photo).unwrap().whole);

        let mut png = sample(Codec::Png, 77);
        png.truncate(png.len() - 12);
        png.extend_from_slice(b"\0\0\0\x20tEXt\0\0\0\0IEND\xaeB`\x82");
        assert!(!check(&png).unwrap().whole);

        let mut gif = sample(Codec::Gif, 77);
        gif.pop();
        gif.extend_from_slice(b"\x21\xfe\x05text;");
        assert!(!check(&gif).unwrap().whole);
        gif.extend_from_slice(b"\0;");
        assert!(check(&gif).unwrap().whole);
    }

    #[test]
    fn webp_can_omit_padding_but_not_payload() {
        let mut raw = sample(Codec::WebP, 42);
        let len = u32::from_le_bytes(raw[16..20].try_into().unwrap()) as usize;
        raw.truncate(20 + len);
        assert!(check(&raw).unwrap().whole);
        raw.pop();
        assert!(!check(&raw).unwrap().whole);
    }

    #[test]
    fn avif_properties_alone_are_not_a_picture() {
        let raw = include_bytes!("../../reader/tests/fixtures/tiny.avif");
        assert!(check(raw).unwrap().whole);
        let media = raw.windows(4).position(|w| w == b"mdat").unwrap() - 4;
        for len in [media, media + 1, raw.len() - 1] {
            assert!(!check(&raw[..len]).unwrap().whole);
        }
    }

    #[test]
    fn tiff_pixels_after_the_directory_must_fit() {
        let mut raw = b"II*\0\x08\0\0\0\x04\0".to_vec();
        for (tag, value) in [(256u16, 1u32), (257, 1), (273, 62), (279, 1)] {
            raw.extend_from_slice(&tag.to_le_bytes());
            raw.extend_from_slice(b"\x04\0\x01\0\0\0");
            raw.extend_from_slice(&value.to_le_bytes());
        }
        raw.extend_from_slice(&[0; 4]);
        assert!(!check(&raw).unwrap().whole);
        raw.push(0xff);
        assert!(check(&raw).unwrap().whole);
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
