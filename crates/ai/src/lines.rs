//! Finding lines of text on a page.
use crate::{
    geometry::{Leaning, Rect, tightest},
    raster::{Colours, Rgb},
    vision,
};
use std::path::Path;
use sumiya_core::{Ctl, Result, ensure};
use sumiya_inference::{Engine, Network, Tensor};

/// Size of the look, in the proportions of a page.
pub const LOOK: (u32, u32) = (704, 960);
/// Likelihood that a pixel is text, and least average over a line.
const PIXEL: f32 = 0.15;
const LINE: f32 = 0.25;
/// The network marks the core of a line; this gives back its edge.
const EDGE: f32 = 1.5;
/// More lines than any page has.
const MOST: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    pub place: Leaning,
    pub sure: f32,
}

/// Parts of a page to look at one by one. Long strips and double pages are too large
/// for one look; the parts overlap so that no line is cut in all of them.
pub fn windows(width: u32, height: u32, look: (u32, u32)) -> Vec<Rect> {
    let (w, h) = (width as f32, height as f32);
    let shape = look.1 as f32 / look.0 as f32;
    let spread = |length: f32, part: f32| -> Vec<f32> {
        if length <= part * 1.25 {
            return vec![0.];
        }
        let count = ((length - part) / (part * 0.75)).ceil().max(1.) as usize;
        (0..=count)
            .map(|i| (length - part) * i as f32 / count as f32)
            .collect()
    };
    if h > w * shape * 1.25 {
        // A thin spacer should not cost thousands of passes through each detector.
        // Keep the overlap and cover the whole strip in at most 120 looks.
        let part = (w * shape).max(h / 90.);
        spread(h, part)
            .into_iter()
            .map(|y| Rect::new(0., y, w, part))
            .collect()
    } else if w > h {
        let part = (h / shape).max(w * 0.55);
        spread(w, part)
            .into_iter()
            .map(|x| Rect::new(x, 0., part, h))
            .collect()
    } else {
        vec![Rect::new(0., 0., w, h)]
    }
}

pub struct Lines {
    network: Network,
}
impl Lines {
    pub async fn open(engine: &Engine, file: &Path, ctl: &Ctl) -> Result<Self> {
        let sizes = [
            ("DynamicDimension.0", 1),
            ("DynamicDimension.1", i64::from(LOOK.1)),
            ("DynamicDimension.2", i64::from(LOOK.0)),
        ];
        Ok(Self {
            network: vision::open(engine, file, &sizes, ctl).await?,
        })
    }
    pub async fn find(
        &self,
        engine: &Engine,
        page: &std::sync::Arc<Rgb>,
        ctl: &Ctl,
    ) -> Result<Vec<Found>> {
        let (width, height) = (page.width, page.height);
        let mut all: Vec<(Found, bool)> = Vec::new();
        for window in windows(width, height, LOOK) {
            ctl.check()?;
            let source = page.clone();
            let (planes, scale, valid) = engine
                .exec()
                .cpu(ctl, move || {
                    let part = source.crop(window);
                    let scale =
                        (LOOK.0 as f32 / part.width as f32).min(LOOK.1 as f32 / part.height as f32);
                    let fit = |side: u32, most: u32| {
                        ((side as f32 * scale).round() as u32).clamp(1, most)
                    };
                    let small = part.resized(fit(part.width, LOOK.0), fit(part.height, LOOK.1))?;
                    let (w, h) = (LOOK.0 as usize, LOOK.1 as usize);
                    let mut planes = vec![0f32; 3 * w * h];
                    Colours::PHOTO
                        .blue_first()
                        .fill(&small, &mut planes, w, h, |v| v);
                    Ok((planes, scale, (small.width as usize, small.height as usize)))
                })
                .await?;
            let input = Tensor::f32([1, 3, i64::from(LOOK.1), i64::from(LOOK.0)], planes);
            let out = self.network.run(vec![("x".to_owned(), input)], ctl).await?;
            let [map] = out.as_slice() else {
                sumiya_core::bail!(Gpu, "the line detector gave {} answers", out.len())
            };
            ensure!(
                map.shape == [1, 1, i64::from(LOOK.1), i64::from(LOOK.0)],
                Gpu,
                "the map of lines has shape {:?}",
                map.shape
            );
            let map = map.to_f32()?;
            let found = engine
                .exec()
                .cpu(ctl, move || Ok(shapes(&map, LOOK.0 as usize, valid)))
                .await?;
            // A line that touches the border of a look inside the page goes on beyond it.
            let inner = |edge: f32, side: f32| edge > 1. && edge < side - 1.;
            for f in found {
                let to = |v: f32, from: f32| v / scale + from;
                let place = Leaning {
                    center: (
                        to(f.place.center.0, window.x),
                        to(f.place.center.1, window.y),
                    ),
                    half: (f.place.half.0 / scale, f.place.half.1 / scale),
                    along: f.place.along,
                };
                let b = place.bounds();
                let near = 4. / scale;
                let cut = inner(window.y, height as f32) && b.y - window.y < near
                    || inner(window.bottom(), height as f32) && window.bottom() - b.bottom() < near
                    || inner(window.x, width as f32) && b.x - window.x < near
                    || inner(window.right(), width as f32) && window.right() - b.right() < near;
                all.push((
                    Found {
                        place,
                        sure: f.sure,
                    },
                    cut,
                ));
            }
        }
        Ok(once(all))
    }
}

/// Keep one of the lines that overlapping looks saw twice, whole ones before cut ones.
fn once(mut all: Vec<(Found, bool)>) -> Vec<Found> {
    let size = |f: &Found| f.place.half.0 * f.place.half.1;
    all.sort_by(|(a, x), (b, y)| x.cmp(y).then(size(b).total_cmp(&size(a))));
    let mut kept: Vec<Found> = Vec::new();
    for (line, _) in all {
        let bounds = line.place.bounds();
        let seen = kept.iter().any(|k| {
            let other = k.place.bounds();
            (bounds.inside(&other) > 0.6
                || other.inside(&bounds) > 0.6 && bounds.likeness(&other) > 0.4)
                && line.place.intersects(&k.place)
        });
        if !seen {
            kept.push(line);
            if kept.len() == MOST {
                break;
            }
        }
    }
    kept
}

/// Lines in the part of the map that contains the picture, not the padding.
fn shapes(map: &[f32], stride: usize, (width, height): (usize, usize)) -> Vec<Found> {
    let mut seen = vec![false; stride * height];
    let mut stack = Vec::new();
    let mut out = Vec::new();
    for start in (0..height).flat_map(|y| y * stride..y * stride + width) {
        if seen[start] || map[start] <= PIXEL {
            continue;
        }
        let (mut count, mut sum) = (0u32, 0f32);
        // First and last pixel of every row, which is all the outline needs.
        let mut rows: std::collections::BTreeMap<usize, (usize, usize)> =
            std::collections::BTreeMap::new();
        seen[start] = true;
        stack.push(start);
        while let Some(at) = stack.pop() {
            let (x, y) = (at % stride, at / stride);
            count += 1;
            sum += map[at];
            let row = rows.entry(y).or_insert((x, x));
            *row = (row.0.min(x), row.1.max(x));
            for ny in y.saturating_sub(1)..(y + 2).min(height) {
                for nx in x.saturating_sub(1)..(x + 2).min(width) {
                    let next = ny * stride + nx;
                    if !seen[next] && map[next] > PIXEL {
                        seen[next] = true;
                        stack.push(next);
                    }
                }
            }
        }
        let sure = sum / count as f32;
        if count < 12 || sure < LINE {
            continue;
        }
        let edge = |y: &usize, x: usize| (x as i32, *y as i32);
        let points = rows.iter().flat_map(|(y, (a, b))| {
            [
                edge(y, *a),
                edge(y, b + 1),
                (*a as i32, *y as i32 + 1),
                (*b as i32 + 1, *y as i32 + 1),
            ]
        });
        let Some(mut place) = tightest(points.collect()) else {
            continue;
        };
        let (a, b) = place.half;
        let by = a * b * EDGE / (a + b).max(0.1);
        place.half = (a + by, b + by);
        if place.half.0.min(place.half.1) >= 2.5 {
            out.push(Found { place, sure });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn two_bars() {
        let mut map = vec![0f32; 100 * 80];
        for y in 0..80 {
            for x in 0..100 {
                if (10..20).contains(&x) && (5..65).contains(&y)
                    || (40..90).contains(&x) && (30..38).contains(&y)
                {
                    map[y * 100 + x] = 0.9;
                }
            }
        }
        map[79 * 100] = 0.9;
        let found = shapes(&map, 100, (100, 80));
        assert_eq!(found.len(), 2);
        let r = found[0].place.bounds();
        assert!(r.contains(10., 5.) && r.contains(19., 64.) && r.w < 30.);
        assert!(shapes(&[0.; 50], 10, (10, 5)).is_empty());
    }
    #[test]
    fn a_line_stops_at_the_padding() {
        let mut map = vec![0.; 20 * 20];
        for y in 0..20 {
            for x in 0..20 {
                if x >= 12 || y >= 12 || x >= 8 && (2..10).contains(&y) {
                    map[y * 20 + x] = 0.9;
                }
            }
        }
        let found = shapes(&map, 20, (12, 12));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].place.center, (10., 6.));
    }
    #[test]
    fn parallel_lines_are_not_duplicates_when_their_bounds_overlap() {
        let line = |y| Found {
            place: Leaning {
                center: (80., y),
                half: (60., 5.),
                along: (0.8, 0.6),
            },
            sure: 0.9,
        };
        let kept = once(vec![
            (line(80.), false),
            (line(98.), false),
            (line(81.), true),
        ]);
        assert_eq!(kept, [line(80.), line(98.)]);
    }
    #[test]
    fn a_thin_strip_is_covered_in_a_bounded_number_of_looks() {
        let looks = windows(8, 48_000, LOOK);
        assert!(looks.len() <= 120);
        assert!(looks.windows(2).all(|p| p[0].bottom() > p[1].y));
        assert_eq!(looks.last().unwrap().bottom(), 48_000.);
    }
    #[test]
    fn one_of_two_looks() {
        let line = |x, y, w, h| Found {
            place: Leaning::upright(Rect::new(x, y, w, h)),
            sure: 0.9,
        };
        let kept = once(vec![
            (line(10., 900., 20., 60.), true),
            (line(10., 880., 20., 140.), false),
            (line(200., 900., 20., 60.), true),
        ]);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].place.bounds().h, 140.);
    }
    proptest! {
        #[test]
        fn looks_cover_the_page(w in 60u32..4000, h in 60u32..30_000) {
            let list = windows(w, h, LOOK);
            prop_assert!(list.len() < 1200);
            let (mut right, mut bottom) = (0f32, 0f32);
            for r in &list {
                prop_assert!(r.x >= 0. && r.y >= 0.);
                prop_assert!(r.x <= right + 0.5 && r.y <= bottom + 0.5 || r.x == 0. && r.y <= bottom + 0.5);
                right = right.max(r.right());
                bottom = bottom.max(r.bottom());
            }
            prop_assert!(right >= w as f32 - 1. && bottom >= h as f32 - 1.);
        }
    }
}
