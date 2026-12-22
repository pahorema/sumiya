//! What kind of page this is, from a few thousand well chosen pixels.
use sumiya_core::Picture;

/// Side of the squares looked at. A multiple of eight, to line up with JPEG blocks.
const PATCH: usize = 64;
/// Squares per page. Enough to meet every part of a page, few enough for a millisecond.
const PATCHES: usize = 48;

/// Facts about a page that decide how to enlarge it.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct Analysis {
    /// Black and white, even if the paper yellowed or a small stamp has a colour.
    pub gray: bool,
    /// A gray page whose paper or stamps have a colour worth keeping.
    pub tinted: bool,
    /// Share of the page that has a colour of its own, 0 to 1.
    pub colored: f32,
    /// Strength of the 8×8 grid that strong JPEG compression leaves behind.
    pub blocking: f32,
    /// Share of the smooth areas that is rough: grain or compression noise.
    pub grain: f32,
    /// Worth cleaning, when the network for this page has a variant for it.
    pub noisy: bool,
    /// How sudden the outlines are: 1 is pixel sharp, below a third is a blurred scan.
    pub sharpness: f32,
    /// Distance in pixels between the dots of the screentones, if there are any.
    pub screentone: Option<f32>,
    /// Factor that brings the page to a comfortable resolution.
    pub factor: u8,
}

/// Takes about a millisecond whatever the size of the page.
pub fn analyse(picture: &Picture) -> Analysis {
    let (w, h) = (picture.width() as usize, picture.height() as usize);
    let patches = places(w, h);
    let mut paper = Paper::default();
    if !picture.is_gray() {
        for &(x, y) in &patches {
            paper.look(picture, x, y);
        }
    }
    let (cast, usable) = paper.cast();
    let mut color = (0u32, 0u32);
    let mut texture = Texture::default();
    let mut luma = [[0i16; PATCH]; PATCH];
    for &(x, y) in &patches {
        let (pw, ph) = (PATCH.min(w - x), PATCH.min(h - y));
        for (row, line) in luma.iter_mut().take(ph).enumerate() {
            let from = (y + row) * w + x;
            let quads = &picture.quads()[from..from + pw];
            for (dst, p) in line.iter_mut().zip(quads) {
                *dst = luma_of(p);
            }
            if !picture.is_gray() && row % 2 == 0 {
                for (p, l) in quads.iter().zip(line.iter()).step_by(2) {
                    color.0 += u32::from(off_paper(p, *l, cast) > 16.);
                    color.1 += 1;
                }
            }
        }
        texture.look(&luma, pw, ph);
    }
    let colored = color.0 as f32 / color.1.max(1) as f32;
    let gray = picture.is_gray() || (usable && colored < 0.03);
    let grain = texture.grain();
    let blocking = texture.blocking();
    let page = if h > w * 3 { w } else { w.min(h) };
    Analysis {
        gray,
        tinted: gray && !picture.is_gray() && (length(cast) > 4. || colored > 0.0005),
        colored,
        blocking,
        grain,
        noisy: grain > 0.1 || blocking > 0.5,
        sharpness: texture.sharpness(),
        screentone: texture.screentone(),
        factor: if page < 720 { 4 } else { 2 },
    }
}

/// Upper left corners of the squares to look at, spread evenly.
fn places(w: usize, h: usize) -> Vec<(usize, usize)> {
    let (across, down) = (w.div_ceil(PATCH), h.div_ceil(PATCH));
    let ratio = (across as f64 / down as f64).sqrt();
    let columns = ((PATCHES as f64).sqrt() * ratio).round().max(1.) as usize;
    let columns = columns.min(across).min(PATCHES);
    let rows = (PATCHES / columns).clamp(1, down);
    let place = |i: usize, count: usize, length: usize| {
        let room = length.saturating_sub(PATCH);
        let at = if count > 1 {
            room * i / (count - 1)
        } else {
            room / 2
        };
        // On the JPEG grid, which starts at the corner of the picture.
        at / 8 * 8
    };
    (0..rows)
        .flat_map(|r| (0..columns).map(move |c| (place(c, columns, w), place(r, rows, h))))
        .collect()
}

pub(crate) fn luma_of(p: &[u8; 4]) -> i16 {
    ((77 * u32::from(p[0]) + 150 * u32::from(p[1]) + 29 * u32::from(p[2]) + 128) >> 8) as i16
}
fn length([a, b]: [f32; 2]) -> f32 {
    a.hypot(b)
}

/// Finds the colour of the paper: how far the lightest tones are from neutral.
#[derive(Default)]
struct Paper {
    /// Per lightness step of eight: count, sum of red − luma, sum of blue − luma.
    steps: [(u32, i32, i32); 32],
}
impl Paper {
    fn look(&mut self, picture: &Picture, x: usize, y: usize) {
        let w = picture.width() as usize;
        let (pw, ph) = (PATCH.min(w - x), PATCH.min(picture.height() as usize - y));
        for row in (0..ph).step_by(4) {
            let from = (y + row) * w + x;
            for p in picture.quads()[from..from + pw].iter().step_by(4) {
                let l = luma_of(p);
                let step = &mut self.steps[l as usize / 8];
                step.0 += 1;
                step.1 += i32::from(p[0]) - i32::from(l);
                step.2 += i32::from(p[2]) - i32::from(l);
            }
        }
    }
    /// The cast, and whether paper could look like that. Paper turns yellow or brown;
    /// a strong green or blue is a picture.
    fn cast(&self) -> ([f32; 2], bool) {
        let total: u32 = self.steps.iter().map(|s| s.0).sum();
        let (mut count, mut red, mut blue) = (0, 0, 0);
        for step in self.steps.iter().rev() {
            count += step.0;
            red += step.1;
            blue += step.2;
            if count * 5 >= total {
                break;
            }
        }
        let n = count.max(1) as f32;
        let cast = [red as f32 / n, blue as f32 / n];
        let warm = cast[0] >= -2. && cast[1] <= 2.;
        (cast, length(cast) <= if warm { 56. } else { 20. })
    }
}
/// Distance of a pixel's colour from everything ink on this paper can look like: the
/// line from neutral to the colour of the paper, and a little beyond.
fn off_paper(p: &[u8; 4], luma: i16, cast: [f32; 2]) -> f32 {
    let own = [
        f32::from(i16::from(p[0]) - luma),
        f32::from(i16::from(p[2]) - luma),
    ];
    let square = cast[0] * cast[0] + cast[1] * cast[1];
    let along = if square < 1. {
        0.
    } else {
        ((own[0] * cast[0] + own[1] * cast[1]) / square).clamp(0., 1.3)
    };
    length([own[0] - along * cast[0], own[1] - along * cast[1]])
}

#[derive(Default)]
struct Texture {
    /// Sum and count of small steps between neighbours, by position in the JPEG grid.
    grid: [(u64, u64); 8],
    smooth: u32,
    rough: u32,
    /// Outlines by how much of their contrast falls on one pixel, in twentieths.
    outlines: [u32; 21],
    tones: Vec<f32>,
    textured: u32,
}
impl Texture {
    fn look(&mut self, luma: &[[i16; PATCH]; PATCH], w: usize, h: usize) {
        let at = |x: usize, y: usize| luma[y][x];
        for line in &luma[..h] {
            let line = &line[..w];
            for (x, pair) in line.array_windows::<2>().enumerate() {
                let step = (pair[1] - pair[0]).unsigned_abs();
                if step < 24 {
                    let slot = &mut self.grid[(x + 1) % 8];
                    slot.0 += u64::from(step);
                    slot.1 += 1;
                }
            }
        }
        for y in (1..h.saturating_sub(1)).step_by(2) {
            for x in (1..w.saturating_sub(1)).step_by(2) {
                let v = at(x, y);
                let around = [at(x - 1, y), at(x + 1, y), at(x, y - 1), at(x, y + 1)];
                if !(12..=243).contains(&v) || around.iter().any(|a| (a - v).abs() > 28) {
                    continue;
                }
                self.smooth += 1;
                self.rough += u32::from((4 * v - around.iter().sum::<i16>()).abs() > 24);
            }
        }
        for y in (0..h).step_by(4) {
            let line = &luma[y][..w];
            for window in line.array_windows::<8>() {
                let contrast = (window[7] - window[0]).abs();
                let step = (window[4] - window[3]).abs();
                // Only outlines that rise all the way once, with the step in the middle.
                let highest = window
                    .array_windows::<2>()
                    .all(|p| (p[1] - p[0]).abs() <= step);
                if contrast > 80 && highest {
                    self.outlines[usize::from(step.unsigned_abs().min(contrast.unsigned_abs()))
                        * 20
                        / usize::from(contrast.unsigned_abs())] += 1;
                }
            }
        }
        if w == PATCH && h == PATCH {
            self.tone(luma);
        }
    }
    /// Screentones repeat themselves: compare rows with themselves, moved.
    fn tone(&mut self, luma: &[[i16; PATCH]; PATCH]) {
        const LAGS: usize = 13;
        let mut sums = [0i64; LAGS];
        for y in (4..PATCH).step_by(8) {
            let line = &luma[y];
            let mean = line.iter().map(|v| i32::from(*v)).sum::<i32>() / PATCH as i32;
            for (lag, sum) in sums.iter_mut().enumerate() {
                *sum += line[..PATCH - LAGS]
                    .iter()
                    .zip(&line[lag..])
                    .map(|(a, b)| (i32::from(*a) - mean) * (i32::from(*b) - mean))
                    .sum::<i32>() as i64;
            }
        }
        let count = (8 * (PATCH - LAGS)) as i64;
        if sums[0] < 150 * count {
            return;
        }
        self.textured += 1;
        let r = sums.map(|s| s as f32 / sums[0] as f32);
        let peak = (2..LAGS - 1)
            .filter(|&k| r[k] > 0.5 && r[k] >= r[k - 1] && r[k] >= r[k + 1])
            .find(|&k| r[1..k].iter().any(|v| *v < r[k] - 0.4));
        if let Some(k) = peak {
            // The true distance lies between two whole pixels.
            let bend = r[k - 1] - 2. * r[k] + r[k + 1];
            let shift = if bend.abs() > 1e-6 {
                0.5 * (r[k - 1] - r[k + 1]) / bend
            } else {
                0.
            };
            self.tones.push(k as f32 + shift);
        }
    }

    fn blocking(&self) -> f32 {
        let mean = self.grid.map(|(sum, n)| sum as f32 / n.max(1) as f32);
        let others = mean[1..].iter().sum::<f32>() / 7.;
        let highest = mean[1..].iter().copied().fold(0., f32::max);
        // Only the border of the blocks stands out in a compressed picture.
        if mean[0] <= highest {
            return 0.;
        }
        (mean[0] - others) / (others + 0.5)
    }
    fn grain(&self) -> f32 {
        if self.smooth < 256 {
            return 0.;
        }
        self.rough as f32 / self.smooth as f32
    }
    fn sharpness(&self) -> f32 {
        let total: u32 = self.outlines.iter().sum();
        if total < 32 {
            return 1.;
        }
        let mut seen = 0;
        for (i, n) in self.outlines.iter().enumerate() {
            seen += n;
            if seen * 2 >= total {
                return i as f32 / 20.;
            }
        }
        1.
    }
    fn screentone(&self) -> Option<f32> {
        if self.tones.len() < 2 || self.tones.len() * 5 < self.textured as usize {
            return None;
        }
        let mut sorted = self.tones.clone();
        sorted.sort_by(f32::total_cmp);
        Some(sorted[sorted.len() / 2])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, RgbImage, codecs::jpeg::JpegEncoder};

    fn picture(w: u32, h: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Picture {
        let mut raw = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                raw.extend(pixel(x, y));
                raw.push(255);
            }
        }
        Picture::inspect(w, h, raw).unwrap()
    }
    fn jpeg(p: &Picture, quality: u8) -> Picture {
        let rgb: Vec<u8> = p.quads().iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        let image = RgbImage::from_raw(p.width(), p.height(), rgb).unwrap();
        let mut raw = Vec::new();
        JpegEncoder::new_with_quality(&mut raw, quality)
            .encode_image(&DynamicImage::ImageRgb8(image))
            .unwrap();
        let back = image::load_from_memory(&raw).unwrap().into_rgba8();
        Picture::inspect(back.width(), back.height(), back.into_raw()).unwrap()
    }
    /// Panels with outlines, a gradient and white paper.
    fn ink(x: u32, y: u32) -> u8 {
        if x % 190 < 3 || y % 240 < 3 || (x + y) % 97 < 2 {
            15
        } else if y % 240 > 120 {
            (90 + (x % 190) / 2) as u8
        } else {
            250
        }
    }
    fn noise(x: u32, y: u32) -> i32 {
        let n = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
        ((n ^ (n >> 13)).wrapping_mul(1_274_126_177) >> 16 & 63) as i32 - 32
    }

    #[test]
    fn old_paper_and_stamps_stay_black_and_white() {
        let plain = analyse(&picture(1000, 1500, |x, y| [ink(x, y); 3]));
        assert!(plain.gray && !plain.tinted && !plain.noisy);
        assert_eq!(plain.factor, 2);
        let yellow = |x, y| {
            let v = u32::from(ink(x, y));
            [v * 230 / 255, v * 212 / 255, v * 178 / 255].map(|c| c as u8)
        };
        let old = analyse(&picture(1000, 1500, yellow));
        assert!(old.gray && old.tinted, "{old:?}");
        let scanned = analyse(&jpeg(&picture(1000, 1500, yellow), 80));
        assert!(scanned.gray && scanned.tinted, "{scanned:?}");
        let stamp = analyse(&picture(1000, 1500, |x, y| {
            if (800..900).contains(&x) && (1300..1420).contains(&y) {
                [200, 30, 40]
            } else {
                [ink(x, y); 3]
            }
        }));
        assert!(stamp.gray, "{stamp:?}");
        // A little noise in the colours of a gray JPEG is no colour.
        let gray = analyse(&jpeg(&picture(1000, 1500, |x, y| [ink(x, y); 3]), 70));
        assert!(gray.gray && !gray.tinted);
    }
    #[test]
    fn colour_pages_are_recognised() {
        let cover = analyse(&picture(800, 1200, |x, y| {
            [(x / 4) as u8, 90, (y / 5) as u8]
        }));
        assert!(!cover.gray && cover.colored > 0.3);
        assert!(!analyse(&Picture::solid(64, 64, [200, 40, 40, 255]).unwrap()).gray);
        // Blue sky over a white, inked lower half.
        let sky = analyse(&picture(800, 1200, |x, y| {
            if y < 300 {
                [120, 170, 235]
            } else {
                [ink(x, y); 3]
            }
        }));
        assert!(!sky.gray, "{sky:?}");
        // One panel in colour on an otherwise black and white page.
        let panel = analyse(&picture(1000, 1500, |x, y| {
            if x < 400 && y < 300 {
                [230, 150, 120]
            } else {
                [ink(x, y); 3]
            }
        }));
        assert!(!panel.gray, "{panel:?}");
    }
    #[test]
    fn compression_and_grain_are_noise() {
        let clean = picture(1000, 1000, |x, y| {
            let wave = ((x as f32 / 37.).sin() * (y as f32 / 29.).cos() * 70. + 140.) as i32;
            let v = wave + noise(x, y) / 8;
            [v as u8, (v * 3 / 4) as u8, (255 - v) as u8]
        });
        let (good, bad) = (analyse(&jpeg(&clean, 92)), analyse(&jpeg(&clean, 12)));
        assert!(!good.noisy, "{good:?}");
        assert!(bad.blocking > good.blocking && bad.noisy, "{bad:?}");
        let grainy = analyse(&picture(1000, 1000, |x, y| {
            let v = (140 + noise(x, y) / 2) as u8;
            [v, v / 2, 200]
        }));
        assert!(grainy.noisy && grainy.grain > 0.3, "{grainy:?}");
    }
    #[test]
    fn screentones_and_blur() {
        let tone = |x: u32, y: u32| {
            let (dx, dy) = (x % 6, y % 6);
            if dx < 3 && dy < 3 {
                [30u8; 3]
            } else {
                [245; 3]
            }
        };
        let dots = analyse(&picture(900, 1300, tone));
        let pitch = dots.screentone.unwrap();
        assert!((pitch - 6.).abs() < 0.5, "{pitch}");
        let lines = analyse(&picture(900, 1300, |x, y| [ink(x, y); 3]));
        assert!(lines.screentone.is_none(), "{lines:?}");
        assert!(lines.sharpness > 0.8);
        let soft = analyse(&picture(900, 1300, |x, _| {
            let edge = (x % 100) as f32;
            [(255. / (1. + (-(edge - 50.) / 2.5).exp())) as u8; 3]
        }));
        assert!(soft.sharpness < 0.4, "{soft:?}");
    }
    #[test]
    fn any_size_is_fine() {
        for (w, h) in [
            (1, 1),
            (1, 9000),
            (9000, 1),
            (63, 65),
            (800, 12_000),
            (7, 7),
        ] {
            let p = picture(w, h, |x, y| [ink(x, y); 3]);
            let a = analyse(&p);
            assert!(a.gray && places(w as usize, h as usize).len() <= PATCHES * 2);
        }
    }
}
