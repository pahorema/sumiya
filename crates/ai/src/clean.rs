//! Taking the text off a page.
use crate::{geometry::Rect, raster::Rgb, read::Region, vision};
use std::{path::PathBuf, sync::Arc};
use sumiya_core::{Ctl, Picture, Result, ensure};
use sumiya_inference::{Engine, Network, Tensor};
use tokio::sync::OnceCell;

/// Side of the square the network fills in.
const SIDE: u32 = 512;
/// Difference in one colour that still counts as the same paper.
const NEAR: u8 = 26;

/// A piece of the page without its text. Transparent where nothing changed.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub area: Rect,
    pub picture: Picture,
}

/// What is behind a text.
#[derive(Clone, Debug, PartialEq)]
pub struct Ground {
    pub colour: [u8; 3],
    /// Colour of the letters.
    pub ink: [u8; 3],
    /// One colour, so that painting over is enough.
    pub flat: bool,
    /// Area looked at, in whole pixels, and the pixels of it that belong to the text.
    pub area: Rect,
    pub mask: Vec<bool>,
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= NEAR)
}
/// Height of the lines, which is a little more than that of the letters.
pub fn thickness(region: &Region) -> f32 {
    let mut sizes: Vec<f32> = region
        .lines
        .iter()
        .map(|l| if region.vertical { l.area.w } else { l.area.h })
        .collect();
    sizes.sort_by(f32::total_cmp);
    sizes.get(sizes.len() / 2).copied().unwrap_or(16.)
}
fn whole(area: Rect, page: &Rgb) -> Rect {
    let r = area.clipped(page.width, page.height);
    Rect::from_corners(
        r.x.floor(),
        r.y.floor(),
        r.right().ceil(),
        r.bottom().ceil(),
    )
}

/// Look at what is behind a region and find the pixels of its letters.
pub fn ground(page: &Rgb, region: &Region) -> Ground {
    let size = thickness(region);
    let places: Vec<Rect> = region
        .lines
        .iter()
        .map(|l| l.area)
        .chain(region.ruby.iter().copied())
        .collect();
    let text = Rect::around(places.iter().copied()).unwrap_or(region.area);
    let area = whole(text.grown(size * 0.45 + 2.), page);
    let (w, h) = (area.w as usize, area.h as usize);
    if w == 0 || h == 0 {
        return Ground {
            colour: [255; 3],
            ink: [0; 3],
            flat: false,
            area,
            mask: Vec::new(),
        };
    }
    let pixel = |x: usize, y: usize| page.at(area.x as u32 + x as u32, area.y as u32 + y as u32);
    // The most common colour, sixteen steps to a channel.
    let mut counts = vec![0u32; 4096];
    let bin = |p: [u8; 3]| {
        usize::from(p[0] >> 4) << 8 | usize::from(p[1] >> 4) << 4 | usize::from(p[2] >> 4)
    };
    for y in 0..h {
        for x in 0..w {
            counts[bin(pixel(x, y))] += 1;
        }
    }
    let most = (0..4096).max_by_key(|i| counts[*i]).unwrap_or(0);
    let mut sum = [0u64; 3];
    let mut count = 0u64;
    for y in 0..h {
        for x in 0..w {
            let p = pixel(x, y);
            if bin(p) == most {
                (0..3).for_each(|i| sum[i] += u64::from(p[i]));
                count += 1;
            }
        }
    }
    let colour = sum.map(|s| (s / count.max(1)) as u8);
    let inside = covered(&places, size * 0.06 + 1., area);
    let strange: Vec<bool> = (0..w * h)
        .map(|i| !near(pixel(i % w, i / w), colour))
        .collect();
    // Right around the letters there should be paper and nothing else. A little further
    // away the balloon may already end.
    let close = covered(&places, size * 0.13 + 2., area);
    let around = (0..w * h).filter(|i| close[*i] && !inside[*i]);
    let (all, off) = around.fold((0u32, 0u32), |(n, o), i| (n + 1, o + u32::from(strange[i])));
    let paper = (0..w * h).filter(|i| inside[*i] && !strange[*i]).count() * 100
        > inside.iter().filter(|i| **i).count() * 35;
    let flat = paper && off * 100 <= all * 18;

    let mut mask = vec![false; w * h];
    if flat {
        // Letters lie apart from the border; the outline of the balloon reaches it.
        let mut seen = vec![false; w * h];
        for start in 0..w * h {
            if seen[start] || !strange[start] {
                continue;
            }
            seen[start] = true;
            let mut part = vec![start];
            let mut at = 0;
            let mut edge = false;
            while at < part.len() {
                let (x, y) = (part[at] % w, part[at] / w);
                at += 1;
                edge |= x == 0 || y == 0 || x == w - 1 || y == h - 1;
                for ny in y.saturating_sub(1)..(y + 2).min(h) {
                    for nx in x.saturating_sub(1)..(x + 2).min(w) {
                        let next = ny * w + nx;
                        if strange[next] && !seen[next] {
                            seen[next] = true;
                            part.push(next);
                        }
                    }
                }
            }
            for i in part {
                mask[i] = !edge || inside[i];
            }
        }
    } else {
        mask.copy_from_slice(&inside);
    }
    let ink = {
        let mut sum = [0u64; 3];
        let mut count = 0;
        for i in (0..w * h).filter(|i| inside[*i] && strange[*i]) {
            let p = pixel(i % w, i / w);
            let far = p
                .iter()
                .zip(colour)
                .map(|(a, b)| u32::from(a.abs_diff(b)))
                .max()
                .unwrap_or(0);
            if far > 90 {
                (0..3).for_each(|c| sum[c] += u64::from(p[c]));
                count += 1;
            }
        }
        if count == 0 {
            [0; 3]
        } else {
            sum.map(|s| (s / count) as u8)
        }
    };
    Ground {
        colour,
        ink,
        flat,
        area,
        mask: wider(&mask, w, if flat { 2 } else { 1 }),
    }
}
/// The pixels of an area that lie in one of some places, each a little larger.
fn covered(places: &[Rect], by: f32, area: Rect) -> Vec<bool> {
    let (w, h) = (area.w as usize, area.h as usize);
    let mut out = vec![false; w * h];
    for place in places {
        let r = place
            .grown(by)
            .moved(-area.x, -area.y)
            .clipped(w as u32, h as u32);
        for y in r.y.round() as usize..r.bottom().round() as usize {
            out[y * w + r.x.round() as usize..y * w + r.right().round() as usize].fill(true);
        }
    }
    out
}
/// Letters end in a blurred edge.
fn wider(mask: &[bool], w: usize, by: usize) -> Vec<bool> {
    let h = mask.len() / w.max(1);
    let mut out = mask.to_vec();
    for i in (0..mask.len()).filter(|i| mask[*i]) {
        let (x, y) = (i % w, i / w);
        for ny in y.saturating_sub(by)..(y + by + 1).min(h) {
            out[ny * w + x.saturating_sub(by)..ny * w + (x + by + 1).min(w)].fill(true);
        }
    }
    out
}

/// Paint the paper over the letters. Over a drawing this only blurs what is around
/// them, for computers without the network that fills in drawings.
pub fn painted(page: &Rgb, ground: &Ground) -> Result<Patch> {
    let (w, h) = (ground.area.w as usize, ground.area.h as usize);
    let mut pixels = vec![0u8; w * h * 4];
    let (left, top) = (ground.area.x as u32, ground.area.y as u32);
    for (i, out) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        if !ground.mask[i] {
            continue;
        }
        let (x, y) = (i % w, i / w);
        // The nearest paper on each side, so that a gentle gradient goes on.
        let look = |dx: isize, dy: isize| {
            let (mut px, mut py) = (x as isize, y as isize);
            for step in 1..=48isize {
                px += dx;
                py += dy;
                if px < 0 || py < 0 || px >= w as isize || py >= h as isize {
                    return None;
                }
                let j = py as usize * w + px as usize;
                let p = page.at(left + px as u32, top + py as u32);
                if !ground.mask[j] && (!ground.flat || near(p, ground.colour)) {
                    return Some((p, 1. / step as f32));
                }
            }
            None
        };
        let mut sum = ground.colour.map(|c| f32::from(c) * 0.05);
        let mut weight = 0.05;
        for (p, share) in [look(1, 0), look(-1, 0), look(0, 1), look(0, -1)]
            .into_iter()
            .flatten()
        {
            (0..3).for_each(|c| sum[c] += f32::from(p[c]) * share);
            weight += share;
        }
        *out = [0, 1, 2, 3].map(|c| {
            if c == 3 {
                255
            } else {
                (sum[c] / weight).round() as u8
            }
        });
    }
    Ok(Patch {
        area: ground.area,
        picture: Picture::new(w as u32, h as u32, pixels, false, false)?,
    })
}

/// Fills in drawings where text was.
pub struct Filler {
    file: PathBuf,
    network: OnceCell<Network>,
}
impl Filler {
    pub fn new(file: PathBuf) -> Self {
        Self {
            file,
            network: OnceCell::new(),
        }
    }
    pub async fn fill(
        &self,
        engine: &Engine,
        page: &Arc<Rgb>,
        ground: Ground,
        ctl: &Ctl,
    ) -> Result<Patch> {
        let network = self
            .network
            .get_or_try_init(|| async {
                let side = i64::from(SIDE);
                vision::open(
                    engine,
                    &self.file,
                    &[("batch", 1), ("h", side), ("w", side)],
                    ctl,
                )
                .await
            })
            .await?;
        // As much drawing around the text as the text takes, for the network to go on from.
        let most = page.width.min(page.height) as f32;
        let side = (ground.area.w.max(ground.area.h) * 2.).clamp(256f32.min(most), most.max(1.));
        let start = |middle: f32, length: u32| {
            (middle - side / 2.)
                .clamp(0., (length as f32 - side).max(0.))
                .floor()
        };
        let (cx, cy) = ground.area.center();
        let mut window = Rect::new(
            start(cx, page.width),
            start(cy, page.height),
            side.floor(),
            side.floor(),
        );
        if ground.area.inside(&window) < 0.999 {
            // Longer than the page is wide.
            window = whole(window.joined(&ground.area), page);
        }
        let (source, area, mask) = (page.clone(), ground.area, ground.mask.clone());
        let (picture, holes) = engine
            .exec()
            .cpu(ctl, move || {
                let n = SIDE as usize;
                let part = source.crop(window);
                let scale = (
                    part.width as f32 / SIDE as f32,
                    part.height as f32 / SIDE as f32,
                );
                let small = part.resized(SIDE, SIDE)?;
                let mut holes = vec![0f32; n * n];
                for (i, hole) in holes.iter_mut().enumerate() {
                    let x = window.x + ((i % n) as f32 + 0.5) * scale.0 - area.x;
                    let y = window.y + ((i / n) as f32 + 0.5) * scale.1 - area.y;
                    if x >= 0. && y >= 0. && x < area.w && y < area.h {
                        *hole =
                            f32::from(u8::from(mask[y as usize * area.w as usize + x as usize]));
                    }
                }
                let mut planes = vec![0f32; 3 * n * n];
                for (i, p) in small.pixels.as_chunks::<3>().0.iter().enumerate() {
                    for c in 0..3 {
                        planes[c * n * n + i] = f32::from(p[c]) / 255.;
                    }
                }
                Ok((planes, holes))
            })
            .await?;
        let side = i64::from(SIDE);
        let inputs = vec![
            ("image".to_owned(), Tensor::f32([1, 3, side, side], picture)),
            ("mask".to_owned(), Tensor::f32([1, 1, side, side], holes)),
        ];
        let out = network.run(inputs, ctl).await?;
        let filled = out[0].to_f32()?;
        let n = SIDE as usize;
        ensure!(
            filled.len() == 3 * n * n,
            Gpu,
            "the filled picture has another size"
        );
        engine
            .exec()
            .cpu(ctl, move || taken(&filled, window, &ground))
            .await
    }
}
/// The filled pixels back at the size of the page.
fn taken(filled: &[f32], window: Rect, ground: &Ground) -> Result<Patch> {
    let n = SIDE as usize;
    // Some exports answer from 0 to 1, others from 0 to 255.
    let scale = if filled.iter().copied().fold(0f32, f32::max) <= 2. {
        255.
    } else {
        1.
    };
    let mut pixels = Vec::with_capacity(n * n * 3);
    for i in 0..n * n {
        pixels.extend(
            [0, 1, 2].map(|c| (filled[c * n * n + i] * scale).round().clamp(0., 255.) as u8),
        );
    }
    let large = Rgb {
        width: SIDE,
        height: SIDE,
        pixels,
    }
    .resized(window.w as u32, window.h as u32)?;
    let (w, h) = (ground.area.w as usize, ground.area.h as usize);
    let mut out = vec![0u8; w * h * 4];
    for (i, o) in out
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
        .filter(|(i, _)| ground.mask[*i])
    {
        let x = (ground.area.x - window.x) as u32 + (i % w) as u32;
        let y = (ground.area.y - window.y) as u32 + (i / w) as u32;
        let p = large.at(x.min(large.width - 1), y.min(large.height - 1));
        *o = [p[0], p[1], p[2], 255];
    }
    Ok(Patch {
        area: ground.area,
        picture: Picture::new(w as u32, h as u32, out, false, false)?,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::read::TextLine;

    pub fn region(area: Rect) -> Region {
        Region {
            id: 0,
            area,
            balloon: None,
            free: false,
            vertical: false,
            text: "TEXT".into(),
            sure: 0.9,
            lines: vec![TextLine {
                area,
                text: "TEXT".into(),
                ..TextLine::default()
            }],
            ruby: Vec::new(),
            translation: None,
            target: None,
            edited: 0,
        }
    }
    /// A page of one colour with black bars for letters.
    fn page(colour: [u8; 3]) -> Rgb {
        let mut pixels = colour.repeat(200 * 120);
        for y in 45..60 {
            for x in (60..140).filter(|x| x % 8 < 3) {
                pixels[(y * 200 + x) * 3..(y * 200 + x) * 3 + 3].fill(0);
            }
        }
        Rgb {
            width: 200,
            height: 120,
            pixels,
        }
    }
    #[test]
    fn letters_disappear_from_paper() {
        let page = page([240, 238, 200]);
        let ground = ground(&page, &region(Rect::new(58., 42., 84., 21.)));
        assert!(ground.flat);
        assert_eq!((ground.colour, ground.ink), ([240, 238, 200], [0, 0, 0]));
        let patch = painted(&page, &ground).unwrap();
        let mut left = 0;
        for y in 0..page.height {
            for x in 0..page.width {
                let inside = patch.area.contains(x as f32 + 0.5, y as f32 + 0.5);
                let over = if inside {
                    patch
                        .picture
                        .pixel(x - patch.area.x as u32, y - patch.area.y as u32)
                } else {
                    [0; 4]
                };
                let p = page.at(x, y);
                let shown = if over[3] == 255 {
                    [over[0], over[1], over[2]]
                } else {
                    p
                };
                left += u32::from(!near(shown, [240, 238, 200]));
            }
        }
        assert_eq!(left, 0);
    }
    #[test]
    fn a_pattern_is_not_paper() {
        let mut page = page([255; 3]);
        for i in 0..200 * 120 {
            if (i % 200 + i / 200) % 4 < 2 {
                page.pixels[i * 3..i * 3 + 3].fill(30);
            }
        }
        assert!(!ground(&page, &region(Rect::new(58., 42., 84., 21.))).flat);
    }
}
