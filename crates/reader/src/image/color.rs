//! Embedded colour profiles turned into sRGB.
//!
//! All pages of a book usually carry the same profile, so the tables built for it are
//! kept. A profile that turns out to be sRGB under another name costs nothing.
use crate::source::lock;
use moxcms::{ColorProfile, DataColorSpace, Layout, Transform8BitExecutor, TransformOptions};
use std::sync::{Arc, Mutex};
use sumiya_core::ContentHash;

/// How the samples of the picture are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Samples {
    Gray,
    Rgb,
    /// Ink amounts: 255 is full ink.
    Cmyk,
}

#[derive(Clone)]
pub(crate) enum Convert {
    /// Gray level to colour.
    Table(Arc<[[u8; 3]; 256]>),
    Pixels(Arc<Transform8BitExecutor>),
}

type Known = Vec<(ContentHash, Samples, Option<Convert>)>;
static KNOWN: Mutex<Known> = Mutex::new(Vec::new());

/// What to do to pixels described by `icc`; nothing when they are sRGB already, or when
/// the profile cannot be used, which leaves them as every simpler viewer shows them.
pub(crate) fn converter(icc: &[u8], samples: Samples) -> Option<Convert> {
    if icc.len() < 128 {
        return None;
    }
    let id = ContentHash::of(icc);
    if let Some((.., found)) = lock(&KNOWN)
        .iter()
        .find(|(i, s, _)| *i == id && *s == samples)
    {
        return found.clone();
    }
    let made = build(icc, samples);
    let mut known = lock(&KNOWN);
    if known.len() >= 16 {
        known.remove(0);
    }
    known.push((id, samples, made.clone()));
    made
}

fn build(icc: &[u8], samples: Samples) -> Option<Convert> {
    let profile = ColorProfile::new_from_slice(icc)
        .inspect_err(|e| tracing::debug!(error = %e, "colour profile not readable"))
        .ok()?;
    let (space, layout) = match samples {
        Samples::Gray => (DataColorSpace::Gray, Layout::Gray),
        Samples::Rgb => (DataColorSpace::Rgb, Layout::Rgba),
        Samples::Cmyk => (DataColorSpace::Cmyk, Layout::Rgba),
    };
    if profile.color_space != space {
        return None;
    }
    let out = if samples == Samples::Gray {
        Layout::Rgb
    } else {
        Layout::Rgba
    };
    let transform = profile
        .create_transform_8bit(
            layout,
            &ColorProfile::new_srgb(),
            out,
            TransformOptions::default(),
        )
        .inspect_err(|e| tracing::debug!(error = %e, "colour profile not usable"))
        .ok()?;
    match samples {
        Samples::Gray => {
            let levels: Vec<u8> = (0..=255).collect();
            let mut table = [[0; 3]; 256];
            transform
                .transform(&levels, table.as_flattened_mut())
                .ok()?;
            let same = table
                .iter()
                .zip(0..=255)
                .all(|(rgb, level)| rgb.iter().all(|c| c.abs_diff(level) <= 2));
            (!same).then(|| Convert::Table(Arc::new(table)))
        }
        Samples::Rgb => {
            // Colours all over the cube: when none moves, the profile is sRGB.
            let level = |n: u32| (n * 51) as u8;
            let cube: Vec<u8> = (0..216)
                .flat_map(|i| [level(i % 6), level(i / 6 % 6), level(i / 36), 255])
                .collect();
            let mut moved = vec![0; cube.len()];
            transform.transform(&cube, &mut moved).ok()?;
            let same = cube.iter().zip(&moved).all(|(a, b)| a.abs_diff(*b) <= 2);
            (!same).then_some(Convert::Pixels(transform))
        }
        Samples::Cmyk => Some(Convert::Pixels(transform)),
    }
}

impl Convert {
    /// Rewrite RGBA pixels, whatever they are read as. Alpha stays for RGB and becomes
    /// full for inks.
    pub fn apply(&self, pixels: &mut [u8], samples: Samples) {
        match self {
            Self::Table(table) => {
                for p in pixels.as_chunks_mut::<4>().0 {
                    let [r, g, b] = table[usize::from(p[0])];
                    *p = [r, g, b, p[3]];
                }
            }
            Self::Pixels(transform) => {
                // In pieces that fit the cache, as the transform needs its own output.
                let mut out = vec![0; (64 << 10).min(pixels.len())];
                for piece in pixels.chunks_mut(64 << 10) {
                    let out = &mut out[..piece.len()];
                    if transform.transform(piece, out).is_err() {
                        return;
                    }
                    if samples == Samples::Cmyk {
                        for p in out.as_chunks_mut::<4>().0 {
                            p[3] = 255;
                        }
                    }
                    piece.copy_from_slice(out);
                }
            }
        }
    }
    /// Whether gray input stays gray.
    pub fn keeps_gray(&self) -> bool {
        matches!(self, Self::Table(t) if t.iter().all(|[r, g, b]| r == g && g == b))
    }
}
