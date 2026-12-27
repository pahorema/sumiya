//! Facts about a picture from its first bytes, without decoding it.
use super::ImageFormat;
use crate::limits::{MAX_HEIGHT, MAX_PIXELS, MAX_WIDTH};
use image::metadata::Orientation;
use sumiya_core::{Error, ErrorKind, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageHead {
    /// As it will be shown, once turned the way the file asks.
    pub width: u32,
    pub height: u32,
    pub format: ImageFormat,
    /// More than one frame. Only the first is ever decoded.
    pub animated: bool,
    /// The file says that every pixel is gray.
    pub gray: bool,
    /// The file has a transparency channel, used or not.
    pub alpha: bool,
    pub(crate) orientation: Orientation,
}
impl ImageHead {
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

/// What a parser found. Sizes are those stored, before turning.
struct Raw {
    width: u32,
    height: u32,
    animated: bool,
    gray: bool,
    alpha: bool,
    orientation: Orientation,
}
impl Raw {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            animated: false,
            gray: false,
            alpha: false,
            orientation: Orientation::NoTransforms,
        }
    }
}

/// Read the head of a picture. `bytes` may be only the beginning of the file: when that
/// is not enough the answer is [`ErrorKind::Corrupt`], and trying again with more helps.
pub fn probe(bytes: &[u8]) -> Result<ImageHead> {
    let format = ImageFormat::sniff(bytes).ok_or_else(|| {
        Error::new(ErrorKind::Unsupported, "not a known picture format").key("error-page-format")
    })?;
    let raw = match format {
        ImageFormat::Jpeg => jpeg(bytes),
        ImageFormat::Png => png(bytes),
        ImageFormat::Webp => webp(bytes),
        ImageFormat::Gif => gif(bytes),
        ImageFormat::Bmp => bmp(bytes),
        ImageFormat::Tiff => tiff(bytes),
        ImageFormat::Jxl => jxl(bytes),
        ImageFormat::Avif | ImageFormat::Heic => heif(bytes),
    }
    .ok_or_else(|| {
        Error::new(
            ErrorKind::Corrupt,
            format!("{} header not readable", format.name()),
        )
        .key("error-page-damaged")
    })?;
    let turned = !matches!(
        raw.orientation,
        Orientation::NoTransforms
            | Orientation::Rotate180
            | Orientation::FlipHorizontal
            | Orientation::FlipVertical
    );
    let (width, height) = if turned {
        (raw.height, raw.width)
    } else {
        (raw.width, raw.height)
    };
    Ok(ImageHead {
        width,
        height,
        format,
        animated: raw.animated,
        gray: raw.gray,
        alpha: raw.alpha,
        orientation: raw.orientation,
    })
}

/// Refuse pictures nobody could mean to show.
pub(crate) fn admit(width: u32, height: u32, max_pixels: u64) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(
            Error::new(ErrorKind::Corrupt, "a picture without pixels").key("error-page-damaged")
        );
    }
    // Limits hold either way round, because a turned strip is still a strip.
    let (long, short) = (width.max(height), width.min(height));
    let pixels = u64::from(width) * u64::from(height);
    if long > MAX_HEIGHT || short > MAX_WIDTH || pixels > max_pixels.min(MAX_PIXELS) {
        return Err(Error::new(
            ErrorKind::Unsupported,
            format!("{width}×{height} is too large"),
        )
        .key("error-page-dimensions")
        .arg("width", width)
        .arg("height", height));
    }
    Ok(())
}

fn be16(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(*b.get(at..)?.first_chunk()?)))
}
fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*b.get(at..)?.first_chunk()?))
}
fn le16(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(*b.get(at..)?.first_chunk()?)))
}
fn le24(b: &[u8], at: usize) -> Option<u32> {
    let [x, y, z] = *b.get(at..)?.first_chunk()?;
    Some(u32::from_le_bytes([x, y, z, 0]))
}
fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*b.get(at..)?.first_chunk()?))
}
pub(crate) fn exif_orientation(exif: &[u8]) -> Orientation {
    let exif = exif.strip_prefix(b"Exif\0\0").unwrap_or(exif);
    Orientation::from_exif_chunk(exif).unwrap_or(Orientation::NoTransforms)
}

fn jpeg(b: &[u8]) -> Option<Raw> {
    let mut at = 2;
    let mut orientation = Orientation::NoTransforms;
    loop {
        while *b.get(at)? != 0xff {
            at += 1;
        }
        while *b.get(at)? == 0xff {
            at += 1;
        }
        let marker = b[at];
        at += 1;
        match marker {
            0x00 | 0x01 | 0xd0..=0xd8 => continue,
            0xd9 | 0xda => return None,
            _ => {}
        }
        let len = be16(b, at)? as usize;
        match marker {
            0xe1 => {
                let body = b.get(at + 2..at + len.max(2))?;
                if body.starts_with(b"Exif\0\0") {
                    orientation = exif_orientation(body);
                }
            }
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                return Some(Raw {
                    gray: *b.get(at + 7)? == 1,
                    orientation,
                    ..Raw::new(be16(b, at + 5)?, be16(b, at + 3)?)
                });
            }
            _ => {}
        }
        at += len.max(2);
    }
}

fn png(b: &[u8]) -> Option<Raw> {
    let mut raw = Raw::new(be32(b, 16)?, be32(b, 20)?);
    let color = *b.get(25)?;
    raw.gray = matches!(color, 0 | 4);
    raw.alpha = matches!(color, 4 | 6);
    let mut at = 33;
    // What comes before the pixels. Running out of bytes here loses only extras.
    while let (Some(len), Some(name)) = (be32(b, at), b.get(at + 4..at + 8)) {
        match name {
            b"IDAT" | b"IEND" => break,
            b"acTL" => raw.animated = be32(b, at + 8).is_some_and(|frames| frames > 1),
            b"tRNS" => raw.alpha = true,
            b"eXIf" => {
                if let Some(exif) = b.get(at + 8..at + 8 + len as usize) {
                    raw.orientation = exif_orientation(exif);
                }
            }
            _ => {}
        }
        at = at.checked_add(12)?.checked_add(len as usize)?;
    }
    Some(raw)
}

fn webp(b: &[u8]) -> Option<Raw> {
    match b.get(12..16)? {
        b"VP8 " => Some(Raw::new(le16(b, 26)? & 0x3fff, le16(b, 28)? & 0x3fff)),
        b"VP8L" => {
            let bits = le32(b, 21)?;
            Some(Raw {
                alpha: bits >> 28 & 1 == 1,
                ..Raw::new((bits & 0x3fff) + 1, (bits >> 14 & 0x3fff) + 1)
            })
        }
        b"VP8X" => {
            let flags = *b.get(20)?;
            let mut raw = Raw {
                alpha: flags & 0x10 != 0,
                animated: flags & 0x02 != 0,
                ..Raw::new(le24(b, 24)? + 1, le24(b, 27)? + 1)
            };
            if flags & 0x08 != 0 {
                if let Some(exif) = riff_chunk(b, b"EXIF") {
                    raw.orientation = exif_orientation(exif);
                } else if (b.len() as u64) < u64::from(le32(b, 4)?) + 8 {
                    // EXIF normally follows the pixels.
                    return None;
                }
            }
            Some(raw)
        }
        _ => None,
    }
}
fn riff_chunk<'a>(b: &'a [u8], wanted: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at: usize = 12;
    loop {
        let name = b.get(at..at + 4)?;
        let len = le32(b, at + 4)? as usize;
        if name == wanted {
            return b.get(at + 8..at + 8 + len);
        }
        at = at.checked_add(8 + len + len % 2)?;
    }
}

fn gif(b: &[u8]) -> Option<Raw> {
    let mut raw = Raw::new(le16(b, 6)?, le16(b, 8)?);
    raw.alpha = true;
    let table = |flags: u8| {
        if flags & 0x80 == 0 {
            0
        } else {
            3 << (usize::from(flags & 7) + 1)
        }
    };
    let mut at = 13 + table(*b.get(10)?);
    let mut frames = 0;
    // Hop over the blocks until a second frame shows up.
    while let Some(kind) = b.get(at) {
        at += match kind {
            0x21 => 2,
            0x2c => {
                frames += 1;
                if frames > 1 {
                    raw.animated = true;
                    break;
                }
                let Some(flags) = b.get(at + 9) else { break };
                11 + table(*flags)
            }
            _ => break,
        };
        while let Some(len) = b.get(at).filter(|len| **len != 0) {
            at += 1 + usize::from(*len);
        }
        at += 1;
    }
    Some(raw)
}

fn bmp(b: &[u8]) -> Option<Raw> {
    if le32(b, 14)? == 12 {
        return Some(Raw::new(le16(b, 18)?, le16(b, 20)?));
    }
    // A negative height means that rows go from the top.
    let height = (le32(b, 22)? as i32).unsigned_abs();
    Some(Raw::new(le32(b, 18)?, height))
}

fn tiff(b: &[u8]) -> Option<Raw> {
    let little = b.starts_with(b"II");
    let short = |at| if little { le16(b, at) } else { be16(b, at) };
    let long = |at| if little { le32(b, at) } else { be32(b, at) };
    let first = long(4)? as usize;
    let mut raw = Raw::new(0, 0);
    for i in 0..short(first)? as usize {
        let at = first + 2 + i * 12;
        let value = if short(at + 2)? == 3 {
            short(at + 8)?
        } else {
            long(at + 8)?
        };
        match short(at)? {
            256 => raw.width = value,
            257 => raw.height = value,
            262 => raw.gray = value <= 1,
            274 => {
                raw.orientation = u8::try_from(value)
                    .ok()
                    .and_then(Orientation::from_exif)
                    .unwrap_or(Orientation::NoTransforms);
            }
            338 => raw.alpha = true,
            _ => {}
        }
    }
    (raw.width > 0 && raw.height > 0).then_some(raw)
}

fn jxl(b: &[u8]) -> Option<Raw> {
    use jxl_oxide::InitializeResult;
    let mut image = jxl_oxide::JxlImage::builder()
        .pool(jxl_oxide::JxlThreadPool::none())
        .build_uninit();
    // The header is at the start; frames would be parsed too, so feed little at a time.
    let mut rest = b;
    while !rest.is_empty() {
        // A box header crossing a chunk boundary is left for the next call.
        let consumed = image.feed_bytes(&rest[..rest.len().min(4096)]).ok()?;
        if consumed == 0 {
            return None;
        }
        rest = &rest[consumed..];
        match image.try_init().ok()? {
            InitializeResult::NeedMoreData(more) => image = more,
            InitializeResult::Initialized(image) => {
                let format = image.pixel_format();
                return Some(Raw {
                    // The decoder turns the picture by itself.
                    gray: format.is_grayscale(),
                    alpha: format.has_alpha(),
                    animated: image.image_header().metadata.animation.is_some(),
                    ..Raw::new(image.width(), image.height())
                });
            }
        }
    }
    None
}

/// The boxes at one level of an ISO media file.
struct Boxes<'a>(&'a [u8]);
impl<'a> Iterator for Boxes<'a> {
    type Item = (&'a [u8], &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let b = self.0;
        let name = b.get(4..8)?;
        let (head, size) = match be32(b, 0)? {
            0 => (8, b.len()),
            1 => (
                16,
                usize::try_from(u64::from_be_bytes(*b.get(8..)?.first_chunk()?)).ok()?,
            ),
            n => (8, n as usize),
        };
        let body = b.get(head..size)?;
        self.0 = &b[size..];
        Some((name, body))
    }
}
fn child<'a>(b: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    Boxes(b).find(|(n, _)| n == name).map(|(_, body)| body)
}

/// AVIF and HEIC: the properties tied to the primary item.
fn heif(b: &[u8]) -> Option<Raw> {
    let meta = child(b, b"meta")?.get(4..)?;
    let pitm = child(meta, b"pitm")?;
    let primary = if *pitm.first()? == 0 {
        be16(pitm, 4)?
    } else {
        be32(pitm, 4)?
    };
    let iprp = child(meta, b"iprp")?;
    let properties: Vec<_> = Boxes(child(iprp, b"ipco")?).take(1024).collect();

    let ipma = child(iprp, b"ipma")?;
    let (version, wide) = (*ipma.first()?, ipma.get(3)? & 1 == 1);
    let mut at = 8;
    let mut raw = Raw::new(0, 0);
    for _ in 0..be32(ipma, 4)? {
        let item = if version == 0 {
            at += 2;
            be16(ipma, at - 2)?
        } else {
            at += 4;
            be32(ipma, at - 4)?
        };
        let count = usize::from(*ipma.get(at)?);
        at += 1;
        for _ in 0..count {
            let index = if wide {
                at += 2;
                be16(ipma, at - 2)? & 0x7fff
            } else {
                at += 1;
                u32::from(ipma.get(at - 1)? & 0x7f)
            };
            if item != primary {
                continue;
            }
            let Some((name, body)) = (index as usize)
                .checked_sub(1)
                .and_then(|i| properties.get(i))
            else {
                continue;
            };
            match *name {
                b"ispe" => (raw.width, raw.height) = (be32(body, 4)?, be32(body, 8)?),
                // Quarter turns, which the system decoder applies by itself.
                b"irot" if body.first()? & 1 == 1 => raw.orientation = Orientation::Rotate90,
                _ => {}
            }
        }
    }
    raw.animated = matches!(b.get(8..12), Some(b"avis" | b"hevc"));
    (raw.width > 0 && raw.height > 0).then_some(raw)
}
