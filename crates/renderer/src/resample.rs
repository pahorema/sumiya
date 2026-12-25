//! High quality resizing on the processor.
use fast_image_resize::{
    FilterType, MulDiv, PixelTrait, ResizeAlg, ResizeOptions, Resizer,
    images::TypedImage,
    pixels::{U16, U16x3, U16x4},
};
use std::{
    ops::Range,
    sync::{Arc, LazyLock},
};
use sumiya_core::{Context, ErrorKind, Picture, Result, ensure};
use sumiya_diagnostics::Metric;

/// A single working surface, not the virtual height of a strip. Same ceiling as a
/// decoded page or the output of the upscaler.
const MAX_PIXELS: u64 = 160_000_000;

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
static TO_SRGB: LazyLock<[u8; 65536]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let v = i as f64 / 65535.;
        let s = if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        (s * 255.).round().clamp(0., 255.) as u8
    })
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
    let count = rows.end - rows.start;
    ensure!(
        u64::from(width) * u64::from(count) <= MAX_PIXELS,
        Invalid,
        "resize band {width}×{count}"
    );
    let _timer = Metric::Prepare.timer();
    let filter = match kernel {
        Kernel::Lanczos => FilterType::Lanczos3,
        Kernel::CatmullRom => FilterType::CatmullRom,
        Kernel::Area => {
            let pixels = area(source, width, height, rows);
            return Picture::new(width, count, pixels, source.is_opaque(), source.is_gray());
        }
    };
    // Only the source rows this band can see are converted: its own, and the reach of the
    // filter on both sides.
    let ratio = f64::from(source.height()) / f64::from(height);
    let (top, bottom) = (f64::from(rows.start) * ratio, f64::from(rows.end) * ratio);
    let reach = 3. * ratio.max(1.) + 2.;
    let first = (top - reach).floor().max(0.) as u32;
    let last = ((bottom + reach).ceil() as u32).min(source.height());
    // The 16-bit convolution scales horizontally first. Even a small result could
    // otherwise require gigabytes when one axis grows and the other shrinks.
    if width != source.width() && height != source.height() {
        ensure!(
            u64::from(width) * u64::from(last - first) <= MAX_PIXELS,
            Invalid,
            "resize intermediate {width}×{}",
            last - first
        );
    }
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
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(filter))
        .use_alpha(false)
        .crop(0., above, f64::from(source.width()), tall);
    let from = (source.width(), last - first);
    let to = (width, count);
    let (linear, srgb) = (&*TO_LINEAR, &*TO_SRGB);
    let pixels = if source.is_gray() && source.is_opaque() {
        // Most manga pages: one channel instead of four.
        let input = quads
            .iter()
            .map(|p| U16::new(linear[usize::from(p[0])]))
            .collect();
        let output = convolve(input, from, to, &options, false)?;
        encode(output.pixels(), |p| {
            let v = srgb[usize::from(p.0)];
            [v, v, v, 255]
        })
    } else if source.is_opaque() {
        // Keep the constant alpha channel out of both convolution passes.
        let input = quads
            .iter()
            .map(|&[r, g, b, _]| U16x3::new([r, g, b].map(|c| linear[usize::from(c)])))
            .collect();
        let output = convolve(input, from, to, &options, false)?;
        encode(output.pixels(), |p| {
            let [r, g, b] = p.0.map(|c| srgb[usize::from(c)]);
            [r, g, b, 255]
        })
    } else {
        let input = quads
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
        let output = convolve(input, from, to, &options, true)?;
        encode(output.pixels(), |p| {
            let [r, g, b, a] = p.0;
            [
                srgb[usize::from(r)],
                srgb[usize::from(g)],
                srgb[usize::from(b)],
                ((u32::from(a) + 128) / 257) as u8,
            ]
        })
    };
    Picture::new(width, count, pixels, source.is_opaque(), source.is_gray())
}

/// Write whole quads into the final shared allocation, not one byte at a time.
fn encode<P>(pixels: &[P], rgba: impl Fn(&P) -> [u8; 4]) -> Arc<[u8]> {
    let mut out: Arc<[u8]> = std::iter::repeat_n(0, pixels.len() * 4).collect();
    let dst = Arc::make_mut(&mut out).as_chunks_mut::<4>().0;
    for (q, p) in dst.iter_mut().zip(pixels) {
        *q = rgba(p);
    }
    out
}

/// The linear pixels belong to this resize. Premultiply them in place rather than
/// having the resizer make another full-size copy, and release them before encoding.
fn convolve<P: PixelTrait>(
    pixels: Vec<P>,
    from: (u32, u32),
    to: (u32, u32),
    options: &ResizeOptions,
    alpha: bool,
) -> Result<TypedImage<'static, P>> {
    let mut input = TypedImage::from_pixels(from.0, from.1, pixels)
        .or_kind(ErrorKind::Internal, "resize input")?;
    let alpha = alpha.then(MulDiv::new);
    if let Some(mul) = &alpha {
        mul.multiply_alpha_inplace_typed(&mut input)
            .or_kind(ErrorKind::Internal, "premultiply resize input")?;
    }
    let mut output = TypedImage::new(to.0, to.1);
    Resizer::new()
        .resize_typed(&input, &mut output, options)
        .or_kind(ErrorKind::Internal, "resize")?;
    if let Some(div) = alpha {
        div.divide_alpha_inplace_typed(&mut output)
            .or_kind(ErrorKind::Internal, "unpremultiply resize output")?;
    }
    Ok(output)
}

/// Source pixels covered by destination pixel `i`, and their first and last
/// weights in units of 1/`output` of a source pixel. Interior pixels have weight
/// `output`. For a single pixel only the first weight applies.
fn coverage(i: u32, input: u32, output: u32) -> (Range<usize>, u64, u64) {
    let step = u64::from(output);
    let start = u64::from(i) * u64::from(input);
    let end = start + u64::from(input);
    let first = start / step;
    let last = (end - 1) / step;
    let left = ((first + 1) * step).min(end) - start;
    let right = end - last * step;
    (first as usize..last as usize + 1, left, right)
}

/// A box filter that counts pixel centres gives a whole boundary pixel to just one
/// side. Share it in proportion to coverage instead, averaging premultiplied light.
fn area(source: &Picture, width: u32, height: u32, rows: Range<u32>) -> Arc<[u8]> {
    let (linear, srgb) = (&*TO_LINEAR, &*TO_SRGB);
    let total = source.area();
    let stride = source.width() as usize;
    let quads = source.quads();
    let mut out: Arc<[u8]> = std::iter::repeat_n(0, width as usize * rows.len() * 4).collect();
    let dst = Arc::make_mut(&mut out).as_chunks_mut::<4>().0;
    let opaque = source.is_opaque();
    for (y, line) in rows.zip(dst.chunks_exact_mut(width as usize)) {
        let (ys, top, bottom) = coverage(y, source.height(), height);
        for (x, q) in line.iter_mut().enumerate() {
            let (xs, left, right) = coverage(x as u32, source.width(), width);
            let mut rgb = [0u64; 3];
            let mut alpha = 0u64;
            for y in ys.clone() {
                let dy = if y == ys.start {
                    top
                } else if y + 1 == ys.end {
                    bottom
                } else {
                    u64::from(height)
                };
                let row = &quads[y * stride..][..stride];
                let span = &row[xs.clone()];
                let mut add = |p: &[u8; 4], dx| {
                    let mut weight = dx * dy;
                    if !opaque {
                        weight *= u64::from(p[3]);
                        alpha += weight;
                    }
                    for k in 0..3 {
                        rgb[k] += weight * u64::from(linear[usize::from(p[k])]);
                    }
                };
                add(&span[0], left);
                if span.len() > 1 {
                    for p in &span[1..span.len() - 1] {
                        add(p, u64::from(width));
                    }
                    add(&span[span.len() - 1], right);
                }
            }
            // Each axis's weights sum to its source dimension. For opaque
            // pixels the common factor 255 cancels from the average.
            let weight = if opaque { total } else { alpha };
            if weight != 0 {
                let [r, g, b] = rgb.map(|c| srgb[((c + weight / 2) / weight) as usize]);
                let a = if opaque {
                    255
                } else {
                    ((alpha + total / 2) / total) as u8
                };
                *q = [r, g, b, a];
            }
        }
    }
    out
}

/// The largest size inside `max_width` × `max_height` with the shape of the source,
/// never larger than the source itself.
pub fn thumbnail(source: &Picture, max_width: u32, max_height: u32) -> Result<Picture> {
    ensure!(
        max_width > 0 && max_height > 0,
        Invalid,
        "empty thumbnail bounds"
    );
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
    fn area_splits_fractional_pixels_in_linear_light() {
        let page = Picture::inspect(3, 1, [0, 255, 0].map(|v| [v, v, v, 255]).concat()).unwrap();
        let small = resample(&page, 2, 1, Kernel::Area).unwrap();
        // Each pixel covers one black pixel and half a white one: one third of the light.
        assert_eq!(small.quads(), &[[156, 156, 156, 255]; 2]);
    }

    #[test]
    fn area_can_enlarge_one_axis_while_reducing_the_other() {
        let red = [255, 0, 0, 255];
        let green = [0, 255, 0, 255];
        let blue = [0, 0, 255, 255];
        let page = Picture::inspect(3, 2, [red, green, blue, blue, green, red].concat()).unwrap();
        let strip = resample(&page, 5, 1, Kernel::Area).unwrap();
        // Outer samples lie in one column, the neighbours share all three colours equally.
        let purple = [188, 0, 188, 255];
        let grey = [156, 156, 156, 255];
        assert_eq!(strip.quads(), &[purple, grey, green, grey, purple]);
    }

    #[test]
    fn area_shares_translucent_details_across_bands() {
        let mut pixels = [0, 255, 0, 0].repeat(9 * 9);
        pixels[40 * 4..41 * 4].copy_from_slice(&[255, 0, 0, 162]);
        let page = Picture::inspect(9, 9, pixels).unwrap();
        // The centre contributes equally to all four pixels, never the hidden green.
        let small = thumbnail(&page, 2, 2).unwrap();
        assert_eq!(small.quads(), &[[255, 0, 0, 2]; 4]);
        let bottom = resample_rows(&page, 2, 2, 1..2, Kernel::Area).unwrap();
        assert_eq!(bottom.row(0), small.row(1));
    }

    #[test]
    fn limits_apply_to_working_surfaces_not_whole_strips() {
        let page = Picture::solid(2, 20_000, [255, 0, 0, 255]).unwrap();
        assert!(resample(&page, 16_384, 32_768, Kernel::Lanczos).is_err());
        assert!(resample(&page, 16_384, 1, Kernel::Lanczos).is_err());
        let band =
            resample_rows(&page, 1024, 1 << 20, 1_000_000..1_000_001, Kernel::Lanczos).unwrap();
        assert_eq!(band.size(), (1024, 1));
        assert_eq!(band.pixel(512, 0), [255, 0, 0, 255]);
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
        assert!(thumbnail(&p, 0, 384).is_err());
        assert!(thumbnail(&p, 256, 0).is_err());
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
