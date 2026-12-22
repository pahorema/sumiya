use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ImageFormat {
    Jpeg,
    Png,
    Webp,
    Gif,
    Bmp,
    Tiff,
    Jxl,
    Avif,
    Heic,
}
impl ImageFormat {
    /// Told by the content, whatever the file is called.
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        Some(match bytes {
            [0xff, 0xd8, 0xff, ..] => Self::Jpeg,
            [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Self::Png,
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..,
            ] => Self::Webp,
            [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Self::Gif,
            [b'B', b'M', ..] if bytes.len() > 26 => Self::Bmp,
            [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => Self::Tiff,
            [0xff, 0x0a, ..] => Self::Jxl,
            [0, 0, 0, 12, b'J', b'X', b'L', b' ', ..] => Self::Jxl,
            [_, _, _, _, b'f', b't', b'y', b'p', rest @ ..] => {
                let size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
                let brands = &rest[..rest.len().min(size.saturating_sub(8)).min(256)];
                // The main brand, then its version, then the compatible ones.
                let mut heic = false;
                for brand in brands.as_chunks::<4>().0 {
                    match brand {
                        b"avif" | b"avis" => return Some(Self::Avif),
                        b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" => heic = true,
                        _ => {}
                    }
                }
                return heic.then_some(Self::Heic);
            }
            _ => return None,
        })
    }
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
            Self::Tiff => "tif",
            Self::Jxl => "jxl",
            Self::Avif => "avif",
            Self::Heic => "heic",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::Webp => "WebP",
            Self::Gif => "GIF",
            Self::Bmp => "BMP",
            Self::Tiff => "TIFF",
            Self::Jxl => "JPEG XL",
            Self::Avif => "AVIF",
            Self::Heic => "HEIC",
        }
    }
}

/// Whether a name looks like a picture. `img` is how saved chapters call their pages.
pub fn is_page_name(name: &str) -> bool {
    extension(name).is_some_and(|e| {
        matches!(
            e.as_str(),
            "jpg"
                | "jpeg"
                | "jpe"
                | "jfif"
                | "png"
                | "apng"
                | "webp"
                | "gif"
                | "bmp"
                | "tif"
                | "tiff"
                | "jxl"
                | "avif"
                | "heic"
                | "heif"
                | "img"
        )
    })
}
pub(crate) fn extension(name: &str) -> Option<String> {
    Some(
        Path::new(name)
            .extension()?
            .to_string_lossy()
            .to_ascii_lowercase(),
    )
}
