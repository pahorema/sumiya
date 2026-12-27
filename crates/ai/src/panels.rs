//! Panels, margins and double pages.
use crate::{
    geometry::Rect,
    lines::windows,
    raster::{Colours, Rgb},
    regions::order,
    vision,
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};
use sumiya_core::{Ctl, Result, ensure};
use sumiya_inference::{Engine, Network, Tensor};
use tokio::sync::OnceCell;

pub const ENGINE: &str = "rfdetr-manga-1";
const SIDE: u32 = 576;
/// The threshold its authors measured with.
const LEAST: f32 = 0.4;
/// Class of the panels; the others are text and figures.
const PANEL: usize = 1;

/// How a page is put together, in pixels of the original picture.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// In reading order. Empty when the page is best shown whole.
    pub panels: Vec<Rect>,
    /// What is left without the blank border.
    pub content: Rect,
    /// Where a scan of two pages can be cut.
    pub fold: Option<f32>,
}

pub struct Panels {
    file: PathBuf,
    network: OnceCell<Network>,
}
impl Panels {
    pub fn new(file: PathBuf) -> Self {
        Self {
            file,
            network: OnceCell::new(),
        }
    }
    pub async fn find(
        &self,
        engine: &Engine,
        page: &Arc<Rgb>,
        rtl: bool,
        ctl: &Ctl,
    ) -> Result<Layout> {
        let network = self
            .network
            .get_or_try_init(|| async { vision::open(engine, &self.file, &[], ctl).await })
            .await?;
        let mut all: Vec<Seen> = Vec::new();
        for window in windows(page.width, page.height, (100, 145)) {
            ctl.check()?;
            let source = page.clone();
            let planes = engine
                .exec()
                .cpu(ctl, move || {
                    let side = SIDE as usize;
                    let mut planes = vec![0f32; 3 * side * side];
                    let small = source.crop(window).resized(SIDE, SIDE)?;
                    Colours::PHOTO.fill(&small, &mut planes, side, side, |v| v);
                    Ok(planes)
                })
                .await?;
            let side = i64::from(SIDE);
            let input = Tensor::f32([1, 3, side, side], planes);
            let out = network.run(vec![("input".to_owned(), input)], ctl).await?;
            ensure!(
                out.len() == 2,
                Gpu,
                "the panel detector gave {} answers",
                out.len()
            );
            let (boxes, scores) = (out[0].to_f32()?, out[1].to_f32()?);
            let classes = scores.len() / (boxes.len() / 4).max(1);
            ensure!(
                classes > PANEL,
                Gpu,
                "the panel detector knows {classes} classes"
            );
            for (b, scores) in boxes
                .as_chunks::<4>()
                .0
                .iter()
                .zip(scores.chunks_exact(classes))
            {
                let sure = 1. / (1. + (-scores[PANEL]).exp());
                if sure < LEAST {
                    continue;
                }
                let (w, h) = (b[2] * window.w, b[3] * window.h);
                let area = Rect::new(b[0] * window.w - w / 2., b[1] * window.h - h / 2., w, h);
                // What reaches the border of a look inside the page goes on beyond it.
                let (right, bottom) = (page.width as f32 - 1., page.height as f32 - 1.);
                let near = window.w.min(window.h) * 0.012;
                let cut = window.x > 1. && area.x < near
                    || window.y > 1. && area.y < near
                    || window.right() < right && area.right() > window.w - near
                    || window.bottom() < bottom && area.bottom() > window.h - near;
                all.push(Seen {
                    area: area
                        .moved(window.x, window.y)
                        .clipped(page.width, page.height),
                    sure,
                    cut,
                });
            }
        }
        let source = page.clone();
        engine
            .exec()
            .cpu(ctl, move || Ok(layout(&source, all, rtl)))
            .await
    }
}

/// A panel in one of the looks at a page.
struct Seen {
    area: Rect,
    sure: f32,
    /// Only a part of it was in sight.
    cut: bool,
}

fn layout(page: &Rgb, found: Vec<Seen>, rtl: bool) -> Layout {
    let panels = tidy(found, page.width as f32 * page.height as f32);
    let order = order(&panels, rtl);
    Layout {
        panels: order.into_iter().map(|i| panels[i]).collect(),
        content: content(page),
        fold: fold(page),
    }
}
/// One rectangle for each panel. Pieces that two looks saw of one panel are joined.
fn tidy(mut found: Vec<Seen>, page: f32) -> Vec<Rect> {
    found.sort_by(|a, b| a.cut.cmp(&b.cut).then(b.sure.total_cmp(&a.sure)));
    let mut kept: Vec<Rect> = Vec::new();
    for Seen { area, cut, .. } in found {
        // Another look saw all of it.
        if cut && kept.iter().any(|k| area.inside(k) > 0.7) {
            continue;
        }
        if area.area() < page.min(area.w * area.w * 40.) * 0.004 {
            continue;
        }
        // A panel set into a larger one stays; the same panel seen twice does not.
        let same = |k: &Rect| {
            k.likeness(&area) > 0.55
                || (k.w - area.w).abs() < area.w * 0.08
                    && (k.x - area.x).abs() < area.w * 0.08
                    && k.shared(&area) > 0.1 * area.area().min(k.area())
        };
        match kept.iter_mut().find(|k| same(k)) {
            Some(k) => {
                *k = if k.likeness(&area) > 0.55 {
                    *k
                } else {
                    k.joined(&area)
                }
            }
            None => kept.push(area),
        }
    }
    if kept.len() == 1 && kept[0].area() > page * 0.75 {
        Vec::new()
    } else {
        kept
    }
}

/// How far each pixel of a small copy is from the paper, which is the colour most of
/// the border has.
fn ink(page: &Rgb) -> (Vec<bool>, usize, usize) {
    let step = (page.width.max(page.height) as f32 / 600.).max(1.);
    let (w, h) = (
        (page.width as f32 / step).max(1.) as usize,
        (page.height as f32 / step).max(1.) as usize,
    );
    let light = |x: usize, y: usize| {
        let p = page.at(
            (((x as f32 + 0.5) * step) as u32).min(page.width - 1),
            (((y as f32 + 0.5) * step) as u32).min(page.height - 1),
        );
        i32::from(p[0]) * 3 / 10 + i32::from(p[1]) * 6 / 10 + i32::from(p[2]) / 10
    };
    let mut border: Vec<i32> = (0..w)
        .flat_map(|x| [(x, 0), (x, h - 1)])
        .chain((0..h).flat_map(|y| [(0, y), (w - 1, y)]))
        .map(|(x, y)| light(x, y))
        .collect();
    border.sort_unstable();
    let paper = border[border.len() / 2];
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            out.push((light(x, y) - paper).abs() > 32);
        }
    }
    (out, w, h)
}
/// The page without its blank border.
fn content(page: &Rgb) -> Rect {
    let whole = Rect::new(0., 0., page.width as f32, page.height as f32);
    let (ink, w, h) = ink(page);
    // Dust and page numbers do not count as drawing.
    let row = |y: usize| ink[y * w..(y + 1) * w].iter().filter(|i| **i).count() * 100 > w;
    let column = |x: usize| (0..h).filter(|y| ink[y * w + x]).count() * 100 > h;
    let (Some(top), Some(bottom)) = ((0..h).find(|y| row(*y)), (0..h).rev().find(|y| row(*y)))
    else {
        return whole;
    };
    let (Some(left), Some(right)) = (
        (0..w).find(|x| column(*x)),
        (0..w).rev().find(|x| column(*x)),
    ) else {
        return whole;
    };
    let (sx, sy) = (page.width as f32 / w as f32, page.height as f32 / h as f32);
    let found = Rect::from_corners(
        left as f32 * sx,
        top as f32 * sy,
        (right + 1) as f32 * sx,
        (bottom + 1) as f32 * sy,
    );
    // Almost nothing left means the page is almost blank, not that its border is large.
    if found.area() < whole.area() * 0.2 {
        whole
    } else {
        found
    }
}
/// The blank column in the middle of a scan of two separate pages. A drawing that runs
/// across both has none.
fn fold(page: &Rgb) -> Option<f32> {
    if (page.width as f32) < page.height as f32 * 1.1 {
        return None;
    }
    let (ink, w, h) = ink(page);
    let blank = |x: usize| (0..h).filter(|y| ink[y * w + x]).count() * 50 < h;
    let (from, to) = (w * 45 / 100, w * 55 / 100);
    // Something on both sides, or it is just an empty page.
    let busy = |r: std::ops::Range<usize>| r.clone().filter(|x| !blank(*x)).count() * 3 > r.len();
    if !busy(0..from) || !busy(to..w) {
        return None;
    }
    let middle = w / 2;
    let near = (from..to)
        .filter(|x| blank(*x))
        .min_by_key(|x| x.abs_diff(middle))?;
    // The middle of the blank run around it.
    let start = (from..=near).rev().take_while(|x| blank(*x)).last()?;
    let end = (near..to).take_while(|x| blank(*x)).last()?;
    Some((start + end + 1) as f32 / 2. * page.width as f32 / w as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn page(w: u32, h: u32, boxes: &[(u32, u32, u32, u32)]) -> Rgb {
        let mut pixels = vec![250; (w * h * 3) as usize];
        for (x, y, bw, bh) in boxes {
            for j in *y..y + bh {
                let row = ((j * w + x) * 3) as usize;
                pixels[row..row + *bw as usize * 3].fill(20);
            }
        }
        Rgb {
            width: w,
            height: h,
            pixels,
        }
    }
    #[test]
    fn narrow_spacers_keep_their_whole_area() {
        for (w, h) in [(1200, 1), (1, 1200), (2400, 2)] {
            let found = layout(&page(w, h, &[]), Vec::new(), false);
            assert_eq!(found.content, Rect::new(0., 0., w as f32, h as f32));
            assert_eq!(found.fold, None);
        }
    }
    #[test]
    fn borders_and_folds() {
        let two = page(1600, 1100, &[(60, 80, 680, 900), (860, 80, 690, 900)]);
        let c = content(&two);
        assert!(
            (c.x - 60.).abs() < 4. && (c.right() - 1550.).abs() < 4. && (c.y - 80.).abs() < 4.,
            "{c:?}"
        );
        assert!((fold(&two).unwrap() - 800.).abs() < 12.);
        let one = page(1600, 1100, &[(60, 80, 1490, 900)]);
        assert_eq!(fold(&one), None);
        assert_eq!(
            fold(&page(800, 1100, &[(10, 10, 300, 900), (420, 10, 300, 900)])),
            None
        );
        assert_eq!(content(&page(300, 300, &[])), Rect::new(0., 0., 300., 300.));
    }
    #[test]
    fn seen_twice() {
        let seen = |area, sure, cut| Seen { area, sure, cut };
        let panels = tidy(
            vec![
                seen(Rect::new(10., 10., 400., 300.), 0.9, false),
                seen(Rect::new(12., 8., 402., 305.), 0.6, false),
                seen(Rect::new(10., 330., 400., 200.), 0.8, true),
                seen(Rect::new(11., 480., 398., 200.), 0.7, true),
                seen(Rect::new(30., 30., 90., 90.), 0.5, false),
                seen(Rect::new(10., 10., 150., 300.), 0.95, true),
            ],
            420. * 700.,
        );
        assert_eq!(panels.len(), 3);
        assert!(panels.iter().any(|p| p.y == 330. && p.bottom() == 680.));
        assert!(
            tidy(
                vec![seen(Rect::new(0., 0., 400., 690.), 0.9, false)],
                420. * 700.
            )
            .is_empty()
        );
    }
}
