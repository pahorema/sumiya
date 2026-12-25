//! Empty borders around a page.
use std::ops::Range;
use std::sync::Arc;
use sumiya_core::{Picture, Result};

/// Pixels that can be cut from each side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Margins {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}
impl Margins {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
    /// What every page of a strip can lose, so that they stay aligned.
    pub fn common(pages: impl IntoIterator<Item = Self>) -> Self {
        pages
            .into_iter()
            .reduce(|a, b| Self {
                left: a.left.min(b.left),
                top: a.top.min(b.top),
                right: a.right.min(b.right),
                bottom: a.bottom.min(b.bottom),
            })
            .unwrap_or_default()
    }
}

/// How far a pixel may be from the colour of the border: compression leaves traces.
const TOLERANCE: u8 = 22;
/// Pixels in a line that may stand out, in thousandths: dust, not drawing.
const DUST: u32 = 4;

#[derive(Clone, Copy, PartialEq)]
enum Paper {
    White,
    Black,
}
impl Paper {
    fn covers(self, p: &[u8; 4]) -> bool {
        let paper = match self {
            Self::White => p[0].min(p[1]).min(p[2]) >= 255 - TOLERANCE,
            Self::Black => p[0].max(p[1]).max(p[2]) <= TOLERANCE,
        };
        // Clear pixels show whatever is behind: they are never drawing.
        p[3] < 16 || paper
    }

    fn stains(self, line: &[[u8; 4]]) -> u32 {
        line.iter().map(|p| u32::from(!self.covers(p))).sum()
    }
}
fn empty(len: u32, stains: u32) -> bool {
    stains * 1000 <= len * DUST
}

/// How many lines from the start of `lines` are all of one paper.
fn uniform(lines: impl Iterator<Item = u32>, blank: impl Fn(Paper, u32) -> bool) -> u32 {
    let mut lines = lines.peekable();
    let Some(first) = lines.peek().copied() else {
        return 0;
    };
    // Each side decides for itself: scans are often black on one side only.
    let Some(paper) = [Paper::White, Paper::Black]
        .into_iter()
        .find(|paper| blank(*paper, first))
    else {
        return 0;
    };
    lines.take_while(|line| blank(paper, *line)).count() as u32
}

/// Empty rows at the top and at the bottom of some columns.
fn rows_in(picture: &Picture, columns: &Range<u32>) -> Range<u32> {
    let blank = |paper: Paper, y: u32| {
        let line = &picture.row(y).as_chunks::<4>().0[columns.start as usize..columns.end as usize];
        empty(line.len() as u32, paper.stains(line))
    };
    let h = picture.height();
    let top = uniform(0..h, blank);
    let bottom = uniform((top..h).rev(), blank);
    top..h - bottom
}

/// Count neighbouring columns together for row-local reads, stopping at the
/// first band with drawing instead of counting the whole middle of the page.
fn column_border(picture: &Picture, rows: &Range<u32>, limit: u32, right: bool) -> (u32, Paper) {
    const BAND: usize = 128;
    let seen = (rows.end - rows.start).div_ceil(2);
    let mut paper = Paper::White;
    let mut cut = 0;
    while cut < limit {
        let len = BAND.min((limit - cut) as usize);
        let start = if right {
            (picture.width() - cut) as usize - len
        } else {
            cut as usize
        };
        let mut counts = [0u32; BAND];
        for y in rows.clone().step_by(2) {
            let line = &picture.row(y).as_chunks::<4>().0[start..start + len];
            for (p, count) in line.iter().zip(&mut counts) {
                *count += u32::from(!paper.covers(p));
            }
        }
        let mut band = counts[..len].iter();
        let ink = |&n| !empty(seen, n);
        let first = if right {
            band.rev().position(ink)
        } else {
            band.position(ink)
        };
        match first {
            // Only the outermost column can choose the paper for this side.
            Some(0) if cut == 0 && paper == Paper::White => paper = Paper::Black,
            Some(i) => return (cut + i as u32, paper),
            None => cut += len as u32,
        }
    }
    (cut, paper)
}

/// Empty columns at the left and at the right of some rows. Estimate the borders
/// on alternate rows, then check only those borders at full resolution.
fn columns_in(picture: &Picture, rows: &Range<u32>) -> Range<u32> {
    let w = picture.width();
    let (left, left_paper) = column_border(picture, rows, w, false);
    let (right, right_paper) = column_border(picture, rows, w - left, true);
    // On a long strip even a complete page number can look like dust when
    // counted down a column. Don't cut anything that stands out across a row.
    let protect = |mut cut: u32, paper: Paper, right: bool| {
        for y in rows.clone() {
            if cut == 0 {
                break;
            }
            let line = picture.row(y).as_chunks::<4>().0;
            let band = if right {
                &line[(w - cut) as usize..]
            } else {
                &line[..cut as usize]
            };
            if !empty(w, paper.stains(band)) {
                cut = if right {
                    band.iter().rev().take_while(|p| paper.covers(p)).count()
                } else {
                    band.iter().take_while(|p| paper.covers(p)).count()
                } as u32;
            }
        }
        cut
    };
    protect(left, left_paper, false)..w - protect(right, right_paper, true)
}

/// Find uniform white or black borders. Finds nothing when the page is blank, or when
/// so little is left that cutting would blow a detail up to the size of the window.
pub fn margins(picture: &Picture) -> Margins {
    let (w, h) = picture.size();
    if w < 64 || h < 64 {
        return Margins::default();
    }
    let rows = rows_in(picture, &(0..w));
    if rows.is_empty() {
        return Margins::default();
    }
    // A black band on one side hides a white one above, and the other way round: once
    // the sides are gone the rows are looked at again.
    let columns = columns_in(picture, &rows);
    if columns.is_empty() {
        return Margins::default();
    }
    let inner = rows_in(picture, &columns);
    if inner.is_empty() {
        return Margins::default();
    }
    let columns = if inner == rows {
        columns
    } else {
        columns_in(picture, &inner)
    };
    let rows = inner;
    let (left, right) = (columns.start, w - columns.end);
    let (top, bottom) = (rows.start, h - rows.end);

    // Keep a little air around the drawing.
    let air = (w.min(h) / 250).max(2);
    let found = Margins {
        left: left.saturating_sub(air),
        top: top.saturating_sub(air),
        right: right.saturating_sub(air),
        bottom: bottom.saturating_sub(air),
    };
    if columns.is_empty() {
        return Margins::default();
    }
    let (kept_w, kept_h) = (w - found.left - found.right, h - found.top - found.bottom);
    if kept_w * 5 < w * 2 || kept_h * 5 < h * 2 {
        return Margins::default();
    }
    found
}

/// The page without its empty borders; the page itself when there is nothing to cut.
pub fn trimmed(picture: &Picture) -> Result<Picture> {
    let m = margins(picture);
    if m.is_empty() {
        return Ok(picture.clone());
    }
    picture.crop(
        m.left,
        m.top,
        picture.width() - m.left - m.right,
        picture.height() - m.top - m.bottom,
    )
}

/// Some rows of a picture, sharing its pixels: a strip can be uploaded in pieces
/// without copying it.
#[derive(Clone, Debug)]
pub struct Rows {
    pixels: Arc<[u8]>,
    range: Range<usize>,
    width: u32,
    height: u32,
}
impl Rows {
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
}
impl std::ops::Deref for Rows {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.pixels[self.range.clone()]
    }
}
/// Rows outside the picture are left out.
pub fn rows(picture: &Picture, range: Range<u32>) -> Rows {
    let to = range.end.min(picture.height());
    let from = range.start.min(to);
    let stride = picture.width() as usize * 4;
    Rows {
        pixels: picture.pixels().clone(),
        range: from as usize * stride..to as usize * stride,
        width: picture.width(),
        height: to - from,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn page(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Picture {
        let raw: Vec<u8> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .flat_map(|(x, y)| f(x, y))
            .collect();
        Picture::inspect(w, h, raw).unwrap()
    }
    const WHITE: [u8; 4] = [250, 250, 248, 255];
    const BLACK: [u8; 4] = [6, 4, 5, 255];
    fn ink(x: u32, y: u32) -> [u8; 4] {
        let v = ((x * 31 + y * 17) % 200) as u8 + 25;
        [v, v / 2 + 40, v, 255]
    }

    #[test]
    fn white_black_and_mixed_borders() {
        let p = page(500, 700, |x, y| match (x, y) {
            (0..40, _) => BLACK,
            (460.., _) | (_, 0..50) | (_, 630..) => WHITE,
            _ => ink(x, y),
        });
        let m = margins(&p);
        assert_eq!((m.left, m.right, m.top, m.bottom), (38, 38, 48, 68));
        assert_eq!(trimmed(&p).unwrap().size(), (500 - 76, 700 - 116));
    }
    #[test]
    fn dust_is_ignored_and_drawing_is_not() {
        let dusty = page(500, 700, |x, y| match (x, y) {
            (20, 300) | (21, 301) => BLACK,
            (0..40, _) => WHITE,
            _ => ink(x, y),
        });
        assert_eq!(margins(&dusty).left, 38);
        let number = page(500, 700, |x, y| match (x, y) {
            (200..220, 660..680) => BLACK,
            (_, 600..) => WHITE,
            _ => ink(x, y),
        });
        assert_eq!(margins(&number).bottom, 18);
    }
    #[test]
    fn small_lettering_and_single_row_strokes_survive_on_long_strips() {
        let strip = page(160, 4000, |x, y| match (x, y) {
            (7..17, 120..130) | (141..153, 3301) => BLACK,
            (40..120, _) => ink(x, y),
            _ => WHITE,
        });
        let kept = trimmed(&strip).unwrap();
        assert_eq!(kept.size(), (150, 4000));
        assert_eq!(kept.pixel(2, 120), BLACK);
        assert_eq!(kept.pixel(147, 3301), BLACK);
    }
    #[test]
    fn thin_strokes_survive_wide_mixed_borders() {
        let p = page(700, 500, |x, y| match (x, y) {
            (144..155, 127) => BLACK,
            (540..549, 271) => WHITE,
            (0..180, _) => WHITE,
            (520.., _) => BLACK,
            _ => ink(x, y),
        });
        let m = margins(&p);
        assert_eq!((m.left, m.right), (142, 149));
    }
    #[test]
    fn blank_pages_and_small_details_stay_whole() {
        assert!(margins(&Picture::solid(400, 600, WHITE).unwrap()).is_empty());
        assert!(margins(&Picture::solid(400, 600, BLACK).unwrap()).is_empty());
        let lonely = page(400, 600, |x, y| {
            if (180..230).contains(&x) && (280..320).contains(&y) {
                ink(x, y)
            } else {
                WHITE
            }
        });
        assert!(margins(&lonely).is_empty());
        assert_eq!(trimmed(&lonely).unwrap(), lonely);
    }
    #[test]
    fn shared_rows() {
        let p = page(80, 90, ink);
        let part = rows(&p, 30..200);
        assert_eq!((part.width(), part.height()), (80, 60));
        assert_eq!(&part[..320], p.row(30));
        assert!(rows(&p, 95..99).is_empty());
        assert_eq!(
            Margins::common([
                Margins {
                    left: 5,
                    top: 9,
                    right: 0,
                    bottom: 2
                },
                Margins {
                    left: 3,
                    top: 10,
                    right: 4,
                    bottom: 2
                }
            ]),
            Margins {
                left: 3,
                top: 9,
                right: 0,
                bottom: 2
            }
        );
    }
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(40))]
        #[test]
        fn never_cuts_the_drawing(l in 0..90u32, t in 0..90u32, r in 0..90u32, b in 0..90u32, dark: bool) {
            let (w, h) = (300, 320);
            let paper = if dark { BLACK } else { WHITE };
            let p = page(w, h, |x, y| if x < l || y < t || x >= w - r || y >= h - b { paper } else { [120, 90, 60, 255] });
            let m = margins(&p);
            prop_assert!(m.left <= l && m.top <= t && m.right <= r && m.bottom <= b);
            let kept = trimmed(&p).unwrap();
            prop_assert!(kept.width() >= w - l - r && kept.height() >= h - t - b);
        }
    }
}
