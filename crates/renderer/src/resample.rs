//! High quality resizing on the processor.
use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
    images::{TypedImage, TypedImageRef},
    pixels::{U16, U16x4},
};
use std::{ops::Range, sync::LazyLock};
use sumiya_core::{Context, ErrorKind, Picture, Result, ensure};
use sumiya_diagnostics::Metric;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kernel {
    /// Three lobes: keeps screentones even and small text sharp when reducing.
    #[default]
    Lanczos,
    /// Softer, without echoes around black lines. Better for enlarging.
    CatmullRom,
    /// Plain average of the covered area, for thumbnails.
    Area,
}
impl Kernel {
    /// The usual choice for a given ratio of target to source.
    pub fn for_ratio(ratio: f32) -> Self {
        if ratio > 1. {
            Self::CatmullRom
        } else {
            Self::Lanczos
        }
    }
    fn filter(self) -> FilterType {
        match self {
            Self::Lanczos => FilterType::Lanczos3,
            Self::CatmullRom => FilterType::CatmullRom,
            Self::Area => FilterType::Box,
        }
    }
}

/// Screentones are dots of black ink on white paper. Averaged as sRGB numbers they come
/// out darker than they look, and darker by a different amount at every size; averaged
/// as light they keep their grey.
static TO_LINEAR: LazyLock<[u16; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let v = i as f64 / 255.;
        let l = if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        };
        (l * 65535.).round() as u16
    })
});
static TO_SRGB: LazyLock<Vec<u8>> = LazyLock::new(|| {
    (0..=65535u32)
        .map(|i| {
            let v = f64::from(i) / 65535.;
            let s = if v <= 0.003_130_8 {
                v * 12.92
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            };
            (s * 255.).round().clamp(0., 255.) as u8
        })
        .collect()
});

/// Resize to exactly `width` × `height`.
pub fn resample(source: &Picture, width: u32, height: u32, kernel: Kernel) -> Result<Picture> {
    resample_rows(source, width, height, 0..height, kernel)
}
/// The rows `rows` of what [`resample`] would give, without making the others. Bands of a
/// strip made one by one join without a seam, because each one sees the pixels past its
/// own edges.
pub fn resample_rows(
    source: &Picture,
    width: u32,
    height: u32,
    rows: Range<u32>,
    kernel: Kernel,
) -> Result<Picture> {
    ensure!(
        width > 0 && height > 0 && width <= 32_768 && height <= 1 << 20,
        Invalid,
        "resize to {width}×{height}"
    );
    ensure!(
        rows.start < rows.end && rows.end <= height && rows.end - rows.start <= 65_535,
        Invalid,
        "rows {rows:?} of {height}"
    );
    if source.size() == (width, height) {
        return source.crop(0, rows.start, width, rows.end - rows.start);
    }
    let _timer = Metric::Prepare.timer();
    let (linear, srgb) = (&*TO_LINEAR, TO_SRGB.as_slice());
    // Only the source rows this band can see are converted: its own, and the reach of the
    // filter on both sides.
    let ratio = f64::from(source.height()) / f64::from(height);
    let (top, bottom) = (f64::from(rows.start) * ratio, f64::from(rows.end) * ratio);
    let reach = 3. * ratio.max(1.) + 2.;
    let first = (top - reach).floor().max(0.) as u32;
    let last = ((bottom + reach).ceil() as u32).min(source.height());
    let stride = source.width() as usize;
    let quads = &source.quads()[first as usize * stride..last as usize * stride];
    let above = top - f64::from(first);
    // The sum of the two must not pass the last row, not even by a rounding error.
    let tall = (bottom - top).min(f64::from(last - first) - above);
    let tall = if above + tall > f64::from(last - first) {
        tall.next_down()
    } else {
        tall
    };
    let options = |alpha| {
        ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(kernel.filter()))
            .use_alpha(alpha)
            .crop(0., above, f64::from(source.width()), tall)
    };
    let rows = rows.end - rows.start;
    let mut resizer = Resizer::new();
    let bad = |e: String| sumiya_core::Error::new(ErrorKind::Internal, e);
    let mut out = Vec::with_capacity(width as usize * rows as usize * 4);
    if source.is_gray() && source.is_opaque() {
        // Most manga pages: one channel instead of four.
        let input: Vec<U16> = quads
            .iter()
            .map(|p| U16::new(linear[usize::from(p[0])]))
            .collect();
        let input = TypedImageRef::new(source.width(), last - first, &input)
            .or_kind(ErrorKind::Internal, "resize input")?;
        let mut output = TypedImage::<U16>::new(width, rows);
        resizer
            .resize_typed(&input, &mut output, &options(false))
            .map_err(|e| bad(e.to_string()))?;
        for p in output.pixels() {
            let v = srgb[usize::from(p.0)];
            out.extend_from_slice(&[v, v, v, 255]);
        }
    } else {
        let input: Vec<U16x4> = quads
            .iter()
            .map(|p| {
                U16x4::new([
                    linear[usize::from(p[0])],
                    linear[usize::from(p[1])],
                    linear[usize::from(p[2])],
                    u16::from(p[3]) * 257,
                ])
            })
            .collect();
        let input = TypedImageRef::new(source.width(), last - first, &input)
            .or_kind(ErrorKind::Internal, "resize input")?;
        let mut output = TypedImage::<U16x4>::new(width, rows);
        resizer
            .resize_typed(&input, &mut output, &options(!source.is_opaque()))
            .map_err(|e| bad(e.to_string()))?;
        for p in output.pixels() {
            let [r, g, b, a] = p.0;
            let alpha = if source.is_opaque() {
                255
            } else {
                ((u32::from(a) + 128) / 257) as u8
            };
            out.extend_from_slice(&[
                srgb[usize::from(r)],
                srgb[usize::from(g)],
                srgb[usize::from(b)],
                alpha,
            ]);
        }
    }
    debug_assert_eq!(PixelType::U16x4.size(), 8);
    Picture::new(width, rows, out, source.is_opaque(), source.is_gray())
}

/// The largest size inside `max_width` × `max_height` with the shape of the source,
/// never larger than the source itself.
pub fn thumbnail(source: &Picture, max_width: u32, max_height: u32) -> Result<Picture> {
    let (w, h) = source.size();
    let scale = (f64::from(max_width) / f64::from(w))
        .min(f64::from(max_height) / f64::from(h))
        .min(1.);
    let side = |v: u32| ((f64::from(v) * scale).round() as u32).max(1);
    let kernel = if scale < 0.25 {
        Kernel::Area
    } else {
        Kernel::Lanczos
    };
    resample(source, side(w), side(h), kernel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn tones(period: u32, ink: u32) -> Picture {
        // A checkerboard-like screen: `ink` dark pixels out of every `period`².
        let (w, h) = (240, 240);
        let raw: Vec<u8> = (0..h)
            .flat_map(|y| {
                (0..w).flat_map(move |x| {
                    let v = if (x % period) * period + y % period < ink {
                        0
                    } else {
                        255
                    };
                    [v, v, v, 255]
                })
            })
            .collect();
        Picture::inspect(w, h, raw).unwrap()
    }

    #[test]
    fn screentones_keep_their_grey() {
        // Half the paper covered: half the light, which is 188 in sRGB and not 128.
        let half = tones(2, 2);
        for size in [97, 120, 61] {
            let small = resample(&half, size, size, Kernel::Lanczos).unwrap();
            let sum: u64 = small
                .quads()
                .iter()
                .map(|p| u64::from(TO_LINEAR[usize::from(p[0])]))
                .sum();
            let light = sum as f64 / small.quads().len() as f64 / 65535.;
            assert!((light - 0.5).abs() < 0.02, "{size}: {light}");
            assert!(small.is_gray() && small.is_opaque());
        }
        let even = resample(&half, 120, 120, Kernel::Area).unwrap();
        assert!(even.quads().iter().all(|p| p[0].abs_diff(188) <= 1));
    }

    #[test]
    fn transparent_pixels_do_not_bleed() {
        // Green hidden under zero alpha must not tint the red beside it.
        let raw: Vec<u8> = (0..64 * 64)
            .flat_map(|i| {
                if i % 64 < 32 {
                    [255, 0, 0, 255]
                } else {
                    [0, 255, 0, 0]
                }
            })
            .collect();
        let small = resample(
            &Picture::inspect(64, 64, raw).unwrap(),
            21,
            21,
            Kernel::Lanczos,
        )
        .unwrap();
        assert!(small.quads().iter().filter(|p| p[3] > 8).all(|p| p[1] < 8));
    }

    #[test]
    fn thumbnails_fit_and_never_grow() {
        let p = Picture::solid(800, 1200, [9, 200, 40, 255]).unwrap();
        let t = thumbnail(&p, 256, 384).unwrap();
        assert_eq!(t.size(), (256, 384));
        assert!(
            t.quads()
                .iter()
                .all(|q| q[0].abs_diff(9) <= 1 && q[1].abs_diff(200) <= 1)
        );
        assert_eq!(thumbnail(&p, 9000, 9000).unwrap().size(), (800, 1200));
    }

    #[test]
    fn bands_join_without_a_seam() {
        let (w, h) = (90u32, 700u32);
        let raw: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let v = (i.wrapping_mul(2_654_435_761) >> 24) as u8;
                [v, v / 2, 255 - v, 255]
            })
            .collect();
        let page = Picture::inspect(w, h, raw).unwrap();
        for (tw, th) in [(61, 473), (140, 1088)] {
            let whole = resample(&page, tw, th, Kernel::Lanczos).unwrap();
            let mut at = 0;
            for cut in [1, 170, 171, 400, th] {
                let band = resample_rows(&page, tw, th, at..cut, Kernel::Lanczos).unwrap();
                assert_eq!(band.size(), (tw, cut - at));
                for y in 0..cut - at {
                    for (a, b) in band.row(y).iter().zip(whole.row(at + y)) {
                        assert!(a.abs_diff(*b) <= 1, "row {} of {th}", at + y);
                    }
                }
                at = cut;
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]
        #[test]
        fn flat_colours_stay_flat(w in 1..70u32, h in 1..70u32, tw in 1..90u32, th in 1..90u32, c in any::<[u8; 3]>()) {
            let p = Picture::solid(w, h, [c[0], c[1], c[2], 255]).unwrap();
            for kernel in [Kernel::Lanczos, Kernel::CatmullRom, Kernel::Area] {
                let r = resample(&p, tw, th, kernel).unwrap();
                prop_assert_eq!(r.size(), (tw, th));
                for q in r.quads() {
                    for k in 0..3 { prop_assert!(q[k].abs_diff(c[k]) <= 2, "{:?} {:?}", q, c); }
                }
            }
        }
    }
}
