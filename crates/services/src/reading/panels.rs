//! Where the panels of a page are, for reading them one at a time.
use async_trait::async_trait;
use std::time::Duration;
use sumiya_core::{Context, Ctl, ErrorKind, PageId, Picture, Result};

/// A rectangle of a page, in fractions of its sides.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Area {
    pub const WHOLE: Self = Self {
        x: 0.,
        y: 0.,
        w: 1.,
        h: 1.,
    };
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn size(&self) -> f32 {
        self.w * self.h
    }
    /// A little larger on every side, without leaving the page.
    pub fn grown(&self, by: f32) -> Self {
        let (x, y) = ((self.x - by).max(0.), (self.y - by).max(0.));
        Self {
            x,
            y,
            w: (self.right() + by).min(1.) - x,
            h: (self.bottom() + by).min(1.) - y,
        }
    }
    fn shared(&self, other: &Self) -> f32 {
        let w = self.right().min(other.right()) - self.x.max(other.x);
        let h = self.bottom().min(other.bottom()) - self.y.max(other.y);
        w.max(0.) * h.max(0.)
    }
    fn joined(&self, other: &Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self {
            x,
            y,
            w: self.right().max(other.right()) - x,
            h: self.bottom().max(other.bottom()) - y,
        }
    }
}

/// Something that finds panels by looking at the drawing. The order does not matter:
/// [`reading_order`] sorts them afterwards.
#[async_trait]
pub trait FindPanels: Send + Sync + 'static {
    async fn panels(&self, page: PageId, picture: &Picture, ctl: &Ctl) -> Result<Vec<Area>>;
}

/// Side of the small copy of the page that is examined.
const LOOK: u32 = 480;
/// A blank run this long, as a fraction of the page, separates two panels.
const GAP: f32 = 0.006;
/// Anything smaller is a page number or a stray balloon.
const LEAST: f32 = 0.012;

/// The page reduced to paper and ink.
struct Sheet {
    w: usize,
    h: usize,
    ink: Vec<bool>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Region {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}
impl Region {
    fn size(&self) -> usize {
        (self.x1 - self.x0) * (self.y1 - self.y0)
    }
}

impl Sheet {
    fn new(picture: &Picture) -> Self {
        let (w, h) = picture.size();
        let step = (w.max(h) as f32 / LOOK as f32).max(1.);
        let (sw, sh) = (
            ((w as f32 / step) as usize).max(1),
            ((h as f32 / step) as usize).max(1),
        );
        let light = |x: usize, y: usize| -> i32 {
            // The darkest and the lightest of a few samples say more about thin lines
            // than their average does; the one further from the paper is chosen later.
            let [r, g, b, a] = picture.pixel((x as u32).min(w - 1), (y as u32).min(h - 1));
            if a < 128 {
                255
            } else {
                (i32::from(r) * 3 + i32::from(g) * 6 + i32::from(b)) / 10
            }
        };
        let paper = {
            let c = crate::palette::edge_color(picture);
            (((c >> 16 & 255) * 3 + (c >> 8 & 255) * 6 + (c & 255)) / 10) as i32
        };
        let mut ink = Vec::with_capacity(sw * sh);
        for y in 0..sh {
            for x in 0..sw {
                let (px, py) = (x as f32 * step, y as f32 * step);
                let mut far = 0;
                for (dx, dy) in [
                    (0.15, 0.15),
                    (0.5, 0.5),
                    (0.85, 0.15),
                    (0.15, 0.85),
                    (0.85, 0.85),
                ] {
                    let v = light((px + dx * step) as usize, (py + dy * step) as usize);
                    far = far.max((v - paper).abs());
                }
                ink.push(far > 42);
            }
        }
        Self { w: sw, h: sh, ink }
    }
    fn whole(&self) -> Region {
        Region {
            x0: 0,
            y0: 0,
            x1: self.w,
            y1: self.h,
        }
    }
    fn at(&self, x: usize, y: usize) -> bool {
        self.ink[y * self.w + x]
    }
    /// Ink in each row, or in each column, of a region.
    fn profile(&self, r: Region, rows: bool) -> Vec<usize> {
        let (n, m) = if rows {
            (r.y1 - r.y0, r.x1 - r.x0)
        } else {
            (r.x1 - r.x0, r.y1 - r.y0)
        };
        (0..n)
            .map(|i| {
                (0..m)
                    .filter(|j| {
                        if rows {
                            self.at(r.x0 + j, r.y0 + i)
                        } else {
                            self.at(r.x0 + i, r.y0 + j)
                        }
                    })
                    .count()
            })
            .collect()
    }
    /// The region without its blank borders.
    fn trimmed(&self, r: Region) -> Option<Region> {
        let bounds = |profile: Vec<usize>| {
            let first = profile.iter().position(|n| *n > 0)?;
            let last = profile.iter().rposition(|n| *n > 0)?;
            Some((first, last + 1))
        };
        let (top, bottom) = bounds(self.profile(r, true))?;
        let (left, right) = bounds(self.profile(r, false))?;
        Some(Region {
            x0: r.x0 + left,
            y0: r.y0 + top,
            x1: r.x0 + right,
            y1: r.y0 + bottom,
        })
    }
    /// Split along blank rows and columns until nothing splits any more.
    fn cut(&self, region: Region, depth: u8, out: &mut Vec<Region>) {
        let Some(region) = self.trimmed(region) else {
            return;
        };
        if depth < 8 {
            for rows in [true, false] {
                let pieces = self.pieces(region, rows);
                if pieces.len() > 1 {
                    for piece in pieces {
                        self.cut(piece, depth + 1, out);
                    }
                    return;
                }
            }
        }
        out.push(region);
    }
    fn pieces(&self, r: Region, rows: bool) -> Vec<Region> {
        let profile = self.profile(r, rows);
        let across = if rows { r.x1 - r.x0 } else { r.y1 - r.y0 };
        // A speck of dust or the tail of a balloon does not close a gutter.
        let blank = across / 160;
        let page = if rows { self.h } else { self.w };
        let gap = ((page as f32 * GAP).round() as usize).max(2);
        let mut pieces = Vec::new();
        let mut start = 0;
        let mut run = 0;
        let mut piece = |from: usize, to: usize| {
            pieces.push(if rows {
                Region {
                    y0: r.y0 + from,
                    y1: r.y0 + to,
                    ..r
                }
            } else {
                Region {
                    x0: r.x0 + from,
                    x1: r.x0 + to,
                    ..r
                }
            });
        };
        for (i, n) in profile.iter().enumerate() {
            if *n <= blank {
                run += 1;
                continue;
            }
            if run >= gap && i > run {
                piece(start, i - run);
                start = i;
            }
            run = 0;
        }
        piece(start, profile.len());
        pieces
    }
    /// Slanted gutters never give a blank row. Pour water in from the outside: what stays
    /// dry are the panels, white parts included, because their borders keep it out.
    fn islands(&self, r: Region) -> Vec<Region> {
        let (w, h) = (r.x1 - r.x0 + 2, r.y1 - r.y0 + 2);
        let ink = |x: usize, y: usize| {
            x > 0 && y > 0 && x < w - 1 && y < h - 1 && self.at(r.x0 + x - 1, r.y0 + y - 1)
        };
        // 0 unknown, 1 water, 2 and above islands.
        let mut mark = vec![0u16; w * h];
        flood(&mut mark, w, (0, 0), 1, |x, y| !ink(x, y));
        let mut out = Vec::new();
        let mut id = 1u16;
        for start in 0..w * h {
            if mark[start] != 0 {
                continue;
            }
            let Some(next) = id.checked_add(1) else { break };
            id = next;
            let found = flood(&mut mark, w, (start % w, start / w), id, |_, _| true);
            out.push(Region {
                x0: r.x0 + found.x0 - 1,
                y0: r.y0 + found.y0 - 1,
                x1: r.x0 + found.x1 - 1,
                y1: r.y0 + found.y1 - 1,
            });
        }
        out
    }
}
/// Mark everything unmarked that can be reached from a point, and say how far it goes.
fn flood(
    mark: &mut [u16],
    w: usize,
    start: (usize, usize),
    id: u16,
    open: impl Fn(usize, usize) -> bool,
) -> Region {
    let h = mark.len() / w;
    let mut found = Region {
        x0: w,
        y0: h,
        x1: 0,
        y1: 0,
    };
    let mut stack = vec![start];
    mark[start.1 * w + start.0] = id;
    while let Some((x, y)) = stack.pop() {
        found.x0 = found.x0.min(x);
        found.y0 = found.y0.min(y);
        found.x1 = found.x1.max(x + 1);
        found.y1 = found.y1.max(y + 1);
        let around = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for (nx, ny) in around {
            if nx < w && ny < h && mark[ny * w + nx] == 0 && open(nx, ny) {
                mark[ny * w + nx] = id;
                stack.push((nx, ny));
            }
        }
    }
    found
}

/// Panels found from the blank space between them. Knows nothing of drawings: it works
/// for pages laid out in boxes, and gives nothing for a page that is one picture.
pub fn gutters(picture: &Picture) -> Vec<Area> {
    let sheet = Sheet::new(picture);
    let mut regions = Vec::new();
    sheet.cut(sheet.whole(), 0, &mut regions);
    let page = sheet.whole().size();
    let mut areas: Vec<Area> = Vec::new();
    for region in regions {
        let mut parts = vec![region];
        // Large and in one piece: perhaps the gutters are slanted.
        if region.size() * 5 > page * 2 {
            let islands: Vec<Region> = sheet
                .islands(region)
                .into_iter()
                .filter(|i| i.size() * 25 > page)
                .collect();
            let covered: usize = islands.iter().map(Region::size).sum();
            if islands.len() > 1 && covered * 2 > region.size() {
                parts = islands;
            }
        }
        areas.extend(parts.iter().map(|r| Area {
            x: r.x0 as f32 / sheet.w as f32,
            y: r.y0 as f32 / sheet.h as f32,
            w: (r.x1 - r.x0) as f32 / sheet.w as f32,
            h: (r.y1 - r.y0) as f32 / sheet.h as f32,
        }));
    }
    tidy(areas)
}

/// Drop crumbs, join what lies on top of each other, and give up on pages that are a
/// single picture.
fn tidy(mut areas: Vec<Area>) -> Vec<Area> {
    areas.retain(|a| a.size() >= LEAST && a.w > 0.05 && a.h > 0.03);
    let mut i = 0;
    while i < areas.len() {
        let mut j = i + 1;
        let mut joined = false;
        while j < areas.len() {
            if areas[i].shared(&areas[j]) > 0.5 * areas[i].size().min(areas[j].size()) {
                areas[i] = areas[i].joined(&areas[j]);
                areas.remove(j);
                joined = true;
            } else {
                j += 1;
            }
        }
        if !joined {
            i += 1;
        }
    }
    if areas.len() < 2 {
        return Vec::new();
    }
    areas.iter().map(|a| a.grown(0.008)).collect()
}

/// Put panels in the order they are read: rows from the top, and within a row from the
/// side the book is read from. A tall panel beside two short ones is read before or after
/// both, not between them.
pub fn reading_order(panels: &mut Vec<Area>, rtl: bool) {
    let sorted = order(std::mem::take(panels), rtl);
    *panels = sorted;
}
fn order(mut panels: Vec<Area>, rtl: bool) -> Vec<Area> {
    if panels.len() < 2 {
        return panels;
    }
    // Panels may overlap a little, more so when their edges are slanted.
    const SLACK: f32 = 0.03;
    for rows in [true, false] {
        let span = |a: &Area| {
            if rows {
                (a.y, a.bottom())
            } else {
                (a.x, a.right())
            }
        };
        panels.sort_by(|a, b| span(a).0.total_cmp(&span(b).0));
        let mut end = f32::MIN;
        for i in 0..panels.len() {
            if i > 0 && span(&panels[i]).0 >= end - SLACK {
                let rest = panels.split_off(i);
                let (first, second) = if rows || !rtl {
                    (panels, rest)
                } else {
                    (rest, panels)
                };
                let mut out = order(first, rtl);
                out.extend(order(second, rtl));
                return out;
            }
            end = end.max(span(&panels[i]).1);
        }
    }
    let side = |a: &Area| if rtl { -a.right() } else { a.x };
    panels.sort_by(|a, b| (a.y + side(a) * 0.5).total_cmp(&(b.y + side(b) * 0.5)));
    panels
}

/// How long the page on screen waits for a network. Opening one can take many seconds,
/// more so behind another that is being compiled.
const PATIENCE: Duration = Duration::from_millis(600);

impl crate::App {
    /// The panels of a page in reading order; none when it is best shown whole.
    pub async fn panels(
        &self,
        page: PageId,
        picture: Picture,
        rtl: bool,
        ctl: &Ctl,
    ) -> Result<Vec<Area>> {
        let seen = match self.panel_finder() {
            Some(finder) => {
                // On its own, so that what it learns is kept even when it comes too late.
                let (picture, ctl) = (picture.clone(), ctl.clone());
                let look = async move { finder.panels(page, &picture, &ctl).await };
                let look = self.exec().spawn(look);
                match tokio::time::timeout(PATIENCE, look).await {
                    Ok(answer) => Some(answer.or_kind(ErrorKind::Internal, "looking for panels")??),
                    Err(_) => None,
                }
            }
            None => None,
        };
        let found = match seen {
            Some(found) => found,
            None => self.exec().cpu(ctl, move || Ok(gutters(&picture))).await?,
        };
        let mut found = tidy_order(found);
        reading_order(&mut found, rtl);
        Ok(found)
    }
}
fn tidy_order(mut areas: Vec<Area>) -> Vec<Area> {
    areas.retain(|a| a.w > 0. && a.h > 0. && a.x.is_finite() && a.y.is_finite());
    areas.truncate(64);
    areas
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A page with framed boxes, given in pixels, on paper of a certain grey. Each box
    /// holds some drawing and plenty of white.
    fn page(boxes: &[(u32, u32, u32, u32)], paper: u8) -> Picture {
        let (w, h) = (900u32, 1300u32);
        let mut raw = vec![paper; (w * h * 4) as usize];
        raw.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        let mut put = |x: u32, y: u32, v: u8| {
            let i = ((y * w + x) * 4) as usize;
            raw[i..i + 3].fill(v);
        };
        let ink = if paper > 128 { 10 } else { 240 };
        for &(x, y, bw, bh) in boxes {
            for i in x..x + bw {
                for j in y..y + bh {
                    let border = i < x + 4 || j < y + 4 || i + 4 >= x + bw || j + 4 >= y + bh;
                    let figure = (i / 7 + j / 11) % 5 == 0 && i > x + bw / 4 && i < x + bw * 3 / 4;
                    if border || figure {
                        put(i, j, ink);
                    }
                }
            }
        }
        Picture::inspect(w, h, raw).unwrap()
    }
    fn centres(areas: &[Area]) -> Vec<(u32, u32)> {
        areas
            .iter()
            .map(|a| {
                (
                    ((a.x + a.w / 2.) * 10.) as u32,
                    ((a.y + a.h / 2.) * 10.) as u32,
                )
            })
            .collect()
    }
    const FOUR: [(u32, u32, u32, u32); 4] = [
        (40, 40, 400, 380),
        (460, 40, 400, 380),
        (40, 440, 820, 300),
        (40, 760, 820, 500),
    ];

    #[test]
    fn boxes_on_paper_of_any_colour() {
        for paper in [255, 246, 12] {
            let mut found = gutters(&page(&FOUR, paper));
            assert_eq!(found.len(), 4, "paper {paper}: {found:?}");
            reading_order(&mut found, true);
            assert_eq!(
                centres(&found),
                [(7, 1), (2, 1), (5, 4), (5, 7)],
                "paper {paper}"
            );
            reading_order(&mut found, false);
            assert_eq!(centres(&found), [(2, 1), (7, 1), (5, 4), (5, 7)]);
        }
    }
    #[test]
    fn a_tall_panel_beside_two() {
        let boxes = [
            (40, 40, 400, 600),
            (460, 40, 400, 290),
            (460, 350, 400, 290),
            (40, 680, 820, 560),
        ];
        let mut found = gutters(&page(&boxes, 255));
        reading_order(&mut found, true);
        assert_eq!(centres(&found), [(7, 1), (7, 3), (2, 2), (5, 7)]);
        reading_order(&mut found, false);
        assert_eq!(centres(&found), [(2, 2), (7, 1), (7, 3), (5, 7)]);
    }
    #[test]
    fn slanted_gutters() {
        // Two frames separated by a gutter that leans: no blank row crosses the page.
        let (w, h) = (900u32, 1200u32);
        let raw: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = ((i % w) as i32, (i / w) as i32);
                let cut = 500 + x / 4;
                let outside = !(40..860).contains(&x) || !(40..1160).contains(&y);
                let gutter = (cut - 14..cut + 14).contains(&y);
                let line = [40, 859].iter().any(|e| (x - e).abs() < 5)
                    || [40, 1159].iter().any(|e| (y - e).abs() < 5)
                    || ((cut - 20..cut + 20).contains(&y) && !gutter);
                let v = if gutter || outside {
                    255
                } else if line || (x / 9 + y / 13) % 6 == 0 {
                    0
                } else {
                    255
                };
                [v, v, v, 255]
            })
            .collect();
        let mut found = gutters(&Picture::inspect(w, h, raw).unwrap());
        assert_eq!(found.len(), 2, "{found:?}");
        reading_order(&mut found, true);
        assert!(found[0].y < found[1].y && found[0].bottom() < 0.65);
    }
    #[test]
    fn one_picture_is_not_a_panel() {
        assert!(gutters(&page(&[(0, 0, 900, 1300)], 255)).is_empty());
        assert!(gutters(&Picture::solid(300, 400, [255; 4]).unwrap()).is_empty());
        assert!(gutters(&Picture::solid(1, 1, [0, 0, 0, 255]).unwrap()).is_empty());
    }
    proptest! {
        #[test]
        fn order_keeps_every_panel(
            raw in proptest::collection::vec((0..90u32, 0..90u32, 5..60u32, 5..60u32), 0..12), rtl: bool,
        ) {
            let mut panels: Vec<Area> = raw.iter().map(|(x, y, w, h)| Area {
                x: *x as f32 / 100., y: *y as f32 / 100.,
                w: *w as f32 / 100., h: *h as f32 / 100.,
            }).collect();
            let key = |a: &Area| format!("{a:?}");
            let mut before: Vec<_> = panels.iter().map(key).collect();
            reading_order(&mut panels, rtl);
            let mut after: Vec<_> = panels.iter().map(key).collect();
            before.sort();
            after.sort();
            prop_assert_eq!(before, after);
        }
        #[test]
        fn grids_read_row_by_row(cols in 1..4usize, rows in 1..5usize, rtl: bool) {
            let mut panels: Vec<Area> = (0..rows * cols).map(|i| Area {
                x: (i % cols) as f32 / cols as f32 + 0.01, y: (i / cols) as f32 / rows as f32 + 0.01,
                w: 1. / cols as f32 - 0.02, h: 1. / rows as f32 - 0.02,
            }).collect();
            panels.reverse();
            reading_order(&mut panels, rtl);
            for pair in panels.windows(2) {
                let next_row = pair[1].y > pair[0].y + 0.05;
                let beside = if rtl { pair[1].x < pair[0].x } else { pair[1].x > pair[0].x };
                prop_assert!(next_row || beside);
            }
        }
    }
}
