//! Where pages go on the screen. Nothing here reads files or knows about windows: the
//! interface draws what this says, and the prefetcher loads what this says comes next.
use crate::info::ComicInfo;
use std::ops::Range;
use sumiya_core::{ContentKind, Fit, Mode, Preferences};

/// Pixels of a page as it is shown.
pub type Size = (u32, u32);

/// Pages this much taller than wide are pieces of a strip.
const STRIP_RATIO: f32 = 2.;

/// A page wide enough to be two facing pages drawn as one.
pub fn is_wide((w, h): Size) -> bool {
    u64::from(w) * 10 > u64::from(h) * 11
}

/// The size a page takes in `bounds`. With `Page` it is never cut; the other modes let
/// it grow past one side.
pub fn fit(page: Size, bounds: (f32, f32), fit: Fit, zoom: f32) -> (f32, f32) {
    let (w, h) = (page.0.max(1) as f32, page.1.max(1) as f32);
    let (x, y) = (bounds.0.max(1.) / w, bounds.1.max(1.) / h);
    let scale = match fit {
        Fit::Page => x.min(y),
        Fit::Width => x,
        Fit::Height => y,
        Fit::Original => 1.,
        Fit::Smart if h > STRIP_RATIO * w => x,
        Fit::Smart if w > h => y.min(x * 1.25),
        Fit::Smart => x.min(y),
    } * zoom;
    (w * scale, h * scale)
}

/// Two facing pages at one height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PairSize {
    pub first: f32,
    pub second: f32,
    pub height: f32,
}
pub fn fit_pair(first: Size, second: Size, bounds: (f32, f32), mode: Fit, zoom: f32) -> PairSize {
    let ratio = |(w, h): Size| w.max(1) as f32 / h.max(1) as f32;
    let (a, b) = (ratio(first), ratio(second));
    // As one picture, tall as the taller of the two so that `Original` means what it says.
    let height = first.1.max(second.1).max(1);
    let whole = (((a + b) * height as f32).ceil() as u32, height);
    let (_, height) = fit(whole, bounds, mode, zoom);
    PairSize {
        first: a * height,
        second: b * height,
        height,
    }
}

/// Half of a wide page, in the order they are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Half {
    First,
    Second,
}
impl Half {
    /// The columns of the page this half covers: start and width.
    pub fn columns(self, width: u32, rtl: bool) -> (u32, u32) {
        let left = width / 2;
        if (self == Self::First) == rtl {
            (left, width - left)
        } else {
            (0, left)
        }
    }
}

/// What is on the screen at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Unit {
    Page(u32),
    /// Two facing pages, in the order they are read.
    Pair(u32, u32),
    Half(u32, Half),
}
impl Unit {
    pub fn first(self) -> u32 {
        match self {
            Self::Page(p) | Self::Pair(p, _) | Self::Half(p, _) => p,
        }
    }
    pub fn last(self) -> u32 {
        match self {
            Self::Page(p) | Self::Pair(_, p) | Self::Half(p, _) => p,
        }
    }
    pub fn contains(self, page: u32) -> bool {
        (self.first()..=self.last()).contains(&page)
    }
    pub fn pages(self) -> impl Iterator<Item = u32> {
        self.first()..=self.last()
    }
    /// The pages from left to right.
    pub fn on_screen(self, rtl: bool) -> (u32, Option<u32>) {
        match self {
            Self::Pair(a, b) if rtl => (b, Some(a)),
            Self::Pair(a, b) => (a, Some(b)),
            Self::Page(p) | Self::Half(p, _) => (p, None),
        }
    }
}

/// What is known about a page before it is decoded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageShape {
    pub size: Option<Size>,
    /// The book itself says that this page is drawn across two.
    pub double: bool,
}
impl PageShape {
    pub fn is_spread(self) -> bool {
        self.double || self.size.is_some_and(is_wide)
    }
}
impl From<Size> for PageShape {
    fn from(size: Size) -> Self {
        Self {
            size: Some(size),
            double: false,
        }
    }
}

/// How the pages of a chapter are grouped for showing, and how to move among them.
/// Made again when preferences change or more sizes are known; pages keep their
/// numbers, so the place of the reader survives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    units: Vec<Unit>,
    /// For each page, the first unit that shows it.
    at: Vec<u32>,
}
impl Plan {
    pub fn new(pages: &[PageShape], prefs: &Preferences) -> Self {
        let units = match prefs.layout {
            Mode::Double => pairs(pages, prefs.cover, prefs.smart_pairs),
            Mode::Single | Mode::Vertical if prefs.split => {
                let mut units = Vec::with_capacity(pages.len());
                for (n, shape) in (0..).zip(pages) {
                    if shape.is_spread() {
                        units.extend([Unit::Half(n, Half::First), Unit::Half(n, Half::Second)]);
                    } else {
                        units.push(Unit::Page(n));
                    }
                }
                units
            }
            _ => (0..pages.len() as u32).map(Unit::Page).collect(),
        };
        let mut at = vec![0; pages.len()];
        for (i, unit) in units.iter().enumerate().rev() {
            for page in unit.pages() {
                at[page as usize] = i as u32;
            }
        }
        Self { units, at }
    }
    pub fn units(&self) -> &[Unit] {
        &self.units
    }
    pub fn len(&self) -> u32 {
        self.units.len() as u32
    }
    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }
    pub fn get(&self, unit: u32) -> Option<Unit> {
        self.units.get(unit as usize).copied()
    }
    /// The unit that shows a page; its first half when the page is split. Pages past
    /// the end give the last unit.
    pub fn unit_of(&self, page: u32) -> u32 {
        let last = self.at.len().saturating_sub(1);
        self.at
            .get((page as usize).min(last))
            .copied()
            .unwrap_or_default()
    }
    /// The place of a unit of an older plan in this one.
    pub fn find(&self, unit: Unit) -> u32 {
        let at = self.unit_of(unit.first());
        match (unit, self.get(at + 1)) {
            (Unit::Half(p, Half::Second), Some(Unit::Half(q, Half::Second))) if p == q => at + 1,
            _ => at,
        }
    }
    /// Nothing after the last unit: that is where the next chapter starts.
    pub fn next(&self, unit: u32) -> Option<u32> {
        unit.checked_add(1).filter(|n| *n < self.len())
    }
    pub fn previous(&self, unit: u32) -> Option<u32> {
        unit.checked_sub(1)
            .map(|p| p.min(self.len().saturating_sub(1)))
            .filter(|_| !self.is_empty())
    }
    /// Pages worth loading, the most urgent first: those on screen, then the ones
    /// ahead mixed with a few behind.
    pub fn around(&self, unit: u32, ahead: u32, behind: u32) -> Vec<u32> {
        let mut out: Vec<u32> = Vec::new();
        let mut add = |n: Option<u32>| {
            for page in n
                .and_then(|n| self.get(n))
                .into_iter()
                .flat_map(Unit::pages)
            {
                if !out.contains(&page) {
                    out.push(page);
                }
            }
        };
        add(Some(unit));
        for step in 1..=ahead.max(behind) {
            add(unit.checked_add(step).filter(|_| step <= ahead));
            add(unit.checked_sub(step).filter(|_| step <= behind));
        }
        out
    }
}

/// Put facing pages together.
///
/// A spread takes both sides, so in a printed book the pages before it are in even
/// number. When they are not, one of them has to stand alone: the first of its
/// stretch, so that the pages right before the spread face each other as they were
/// drawn. After a spread the count starts again.
fn pairs(pages: &[PageShape], cover: bool, smart: bool) -> Vec<Unit> {
    let mut units = Vec::with_capacity(pages.len() / 2 + 2);
    let couple = |range: Range<u32>, units: &mut Vec<Unit>| {
        let mut page = range.start;
        while page < range.end {
            if page + 1 < range.end {
                units.push(Unit::Pair(page, page + 1));
            } else {
                units.push(Unit::Page(page));
            }
            page += 2;
        }
    };
    let count = pages.len() as u32;
    let mut from = 0;
    if cover && count > 0 {
        units.push(Unit::Page(0));
        from = 1;
    }
    if !smart {
        couple(from..count, &mut units);
        return units;
    }
    let mut opening = true;
    while from < count {
        let spread = (from..count).find(|p| pages[*p as usize].is_spread());
        let end = spread.unwrap_or(count);
        // Only the opening is adjusted from the front: between two spreads there is no
        // telling which page is extra, and the last one reads more naturally alone.
        if opening && spread.is_some() && (end - from) % 2 == 1 {
            units.push(Unit::Page(from));
            from += 1;
        }
        couple(from..end, &mut units);
        if let Some(spread) = spread {
            units.push(Unit::Page(spread));
        }
        opening = false;
        from = end + 1;
    }
    units
}

/// A piece of a continuous strip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cell {
    /// A page as wide as the strip; its size, when known.
    Page(Option<Size>),
    /// Something with a height of its own, such as the card between two chapters.
    Fixed(f32),
}

/// A place in a strip that means the same thing whatever the sizes around it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Anchor {
    pub cell: u32,
    /// How far down, from 0 to 1.
    pub fraction: f32,
}

/// Pages joined one under the other. Offsets are double precision: a long chapter has
/// more pixels than a single precision number can count.
#[derive(Clone, Debug, PartialEq)]
pub struct StripLayout {
    cells: Vec<Cell>,
    width: f32,
    gap: f32,
    /// Height over width given to pages of unknown size.
    guess: f32,
    /// Where each cell starts, and at the end the total height.
    tops: Vec<f64>,
}
impl StripLayout {
    pub fn new(cells: Vec<Cell>, width: f32, gap: f32) -> Self {
        let mut strip = Self {
            cells,
            width: width.max(1.),
            gap: gap.max(0.),
            guess: 1.5,
            tops: Vec::new(),
        };
        strip.arrange();
        strip
    }
    pub fn from_sizes(sizes: &[Option<Size>], width: f32, gap: f32) -> Self {
        Self::new(sizes.iter().copied().map(Cell::Page).collect(), width, gap)
    }

    fn arrange(&mut self) {
        // Pages not seen yet are taken to be like the others, so the strip moves as
        // little as possible when they turn up.
        let mut known: Vec<f32> = self
            .cells
            .iter()
            .filter_map(|c| match c {
                Cell::Page(Some(size)) => Some(ratio(*size)),
                _ => None,
            })
            .collect();
        if !known.is_empty() {
            let middle = known.len() / 2;
            self.guess = *known.select_nth_unstable_by(middle, f32::total_cmp).1;
        }
        self.tops.clear();
        self.tops.reserve(self.cells.len() + 1);
        let mut top = 0.;
        for i in 0..self.cells.len() {
            self.tops.push(top);
            top += f64::from(self.cell_height(i));
            if i + 1 < self.cells.len() {
                top += f64::from(self.gap);
            }
        }
        self.tops.push(top);
    }
    fn cell_height(&self, i: usize) -> f32 {
        match self.cells[i] {
            // Whole numbers: with a whole width and gap, every page starts on a pixel.
            Cell::Page(size) => (self.width * size.map_or(self.guess, ratio))
                .round()
                .max(1.),
            Cell::Fixed(height) => height.round().max(0.),
        }
    }

    pub fn len(&self) -> u32 {
        self.cells.len() as u32
    }
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
    pub fn width(&self) -> f32 {
        self.width
    }
    pub fn total(&self) -> f64 {
        self.tops.last().copied().unwrap_or_default()
    }
    pub fn top(&self, cell: u32) -> f64 {
        self.tops
            .get(cell as usize)
            .copied()
            .unwrap_or_else(|| self.total())
    }
    pub fn height(&self, cell: u32) -> f32 {
        if cell < self.len() {
            self.cell_height(cell as usize)
        } else {
            0.
        }
    }
    /// Keep the place with [`StripLayout::anchor_at`] first, and go back to it with
    /// [`StripLayout::offset_of`] after. Returns whether anything moved.
    /// All the headers of a book can arrive together. Recompute the median and offsets
    /// once, not once per header on the window thread.
    pub fn set_sizes(&mut self, sizes: impl IntoIterator<Item = (u32, Size)>) -> bool {
        let mut changed = false;
        for (cell, size) in sizes {
            if let Some(Cell::Page(known)) = self.cells.get_mut(cell as usize)
                && *known != Some(size)
            {
                *known = Some(size);
                changed = true;
            }
        }
        if changed {
            self.arrange();
        }
        changed
    }
    pub fn resize(&mut self, width: f32, gap: f32) {
        self.width = width.max(1.);
        self.gap = gap.max(0.);
        self.arrange();
    }

    /// What is at an offset. In the gap under a cell, the end of that cell.
    pub fn anchor_at(&self, offset: f64) -> Anchor {
        if self.cells.is_empty() {
            return Anchor::default();
        }
        let offset = if offset.is_finite() { offset } else { 0. };
        let cell = self.tops[..self.cells.len()]
            .partition_point(|top| *top <= offset)
            .saturating_sub(1);
        let height = f64::from(self.cell_height(cell));
        let fraction = if height > 0. {
            ((offset - self.tops[cell]) / height).clamp(0., 1.)
        } else {
            0.
        };
        Anchor {
            cell: cell as u32,
            fraction: fraction as f32,
        }
    }
    pub fn offset_of(&self, anchor: Anchor) -> f64 {
        let Some(last) = self.len().checked_sub(1) else {
            return 0.;
        };
        if anchor.cell > last {
            return self.total();
        }
        self.top(anchor.cell)
            + f64::from(anchor.fraction.clamp(0., 1.)) * f64::from(self.height(anchor.cell))
    }
    /// Cells that show at least one pixel in a window `view` tall.
    pub fn visible(&self, offset: f64, view: f32) -> Range<u32> {
        let tops = &self.tops[..self.cells.len()];
        let end = tops.partition_point(|top| *top < offset + f64::from(view.max(0.)));
        let mut start = tops.partition_point(|top| *top <= offset).saturating_sub(1);
        while start < end && self.tops[start] + f64::from(self.cell_height(start)) <= offset {
            start += 1;
        }
        (start.min(end)) as u32..end as u32
    }
    /// The furthest the strip can scroll in a window `view` tall.
    pub fn max_offset(&self, view: f32) -> f64 {
        (self.total() - f64::from(view)).max(0.)
    }
}
fn ratio((w, h): Size) -> f32 {
    h.max(1) as f32 / w.max(1) as f32
}

/// What kind of work these pages look like. Only strips and landscape albums can be
/// told by shape: for anything else ask [`guess_kind_with`], or the reader.
pub fn guess_kind(sizes: &[Size]) -> ContentKind {
    let mut ratios: Vec<f32> = sizes
        .iter()
        .filter(|(w, h)| *w > 0 && *h > 0)
        .map(|s| ratio(*s))
        .collect();
    if ratios.is_empty() {
        return ContentKind::Unknown;
    }
    let count = ratios.len();
    let tall = ratios.iter().filter(|r| **r > STRIP_RATIO).count();
    let wide = ratios.iter().filter(|r| **r < 0.95).count();
    let middle = *ratios.select_nth_unstable_by(count / 2, f32::total_cmp).1;
    if middle > STRIP_RATIO || tall * 3 > count {
        ContentKind::Manhwa
    } else if wide * 5 > count * 3 {
        ContentKind::Artbook
    } else {
        ContentKind::Unknown
    }
}
/// As [`guess_kind`], with what the book says about itself: its direction, its language.
pub fn guess_kind_with(sizes: &[Size], info: Option<&ComicInfo>) -> ContentKind {
    let shape = guess_kind(sizes);
    let Some(info) = info else {
        return shape;
    };
    let says = |word: &str| {
        let is = |s: &String| s.to_lowercase().contains(word);
        info.genres.iter().chain(&info.tags).any(is) || info.format.as_ref().is_some_and(is)
    };
    if says("manhwa") || says("webtoon") {
        ContentKind::Manhwa
    } else if says("manhua") {
        ContentKind::Manhua
    } else if says("artbook") || says("art book") || says("illustration") {
        ContentKind::Artbook
    } else if shape == ContentKind::Manhwa {
        match info.language.as_deref() {
            Some(l) if l.starts_with("zh") => ContentKind::Manhua,
            _ => shape,
        }
    } else if info.right_to_left() == Some(true) || says("manga") {
        ContentKind::Manga
    } else {
        match info.manga {
            crate::MangaFlag::Yes => ContentKind::Manga,
            crate::MangaFlag::No => ContentKind::Comic,
            _ => shape,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const TALL: PageShape = PageShape {
        size: Some((800, 1200)),
        double: false,
    };
    const WIDE: PageShape = PageShape {
        size: Some((1600, 1200)),
        double: false,
    };
    fn double(pages: &str, cover: bool) -> Vec<Unit> {
        let shapes: Vec<_> = pages
            .chars()
            .map(|c| if c == 'W' { WIDE } else { TALL })
            .collect();
        let prefs = Preferences {
            layout: Mode::Double,
            cover,
            ..Preferences::default()
        };
        Plan::new(&shapes, &prefs).units
    }
    use Unit::{Page, Pair};

    #[test]
    fn covers_and_spreads() {
        assert_eq!(double("....", true), [Page(0), Pair(1, 2), Page(3)]);
        assert_eq!(double("....", false), [Pair(0, 1), Pair(2, 3)]);
        assert_eq!(
            double("...W..", true),
            [Page(0), Pair(1, 2), Page(3), Pair(4, 5)]
        );
        // One page too many before the spread: the pages next to it still face each other.
        assert_eq!(
            double("....W...", true),
            [Page(0), Page(1), Pair(2, 3), Page(4), Pair(5, 6), Page(7)]
        );
        assert_eq!(double("...W", false), [Page(0), Pair(1, 2), Page(3)]);
        assert_eq!(double("WW.W", false), [Page(0), Page(1), Page(2), Page(3)]);
        assert_eq!(double("W...", true), [Page(0), Pair(1, 2), Page(3)]);
        assert_eq!(double("", true), []);
        let marked = PageShape {
            double: true,
            ..TALL
        };
        let prefs = Preferences {
            layout: Mode::Double,
            cover: false,
            ..Preferences::default()
        };
        assert_eq!(
            Plan::new(&[marked, TALL, TALL], &prefs).units,
            [Page(0), Pair(1, 2)]
        );
        let plain = Preferences {
            smart_pairs: false,
            ..prefs
        };
        assert_eq!(
            Plan::new(&[TALL, WIDE, TALL], &plain).units,
            [Pair(0, 1), Page(2)]
        );
    }

    #[test]
    fn halves_follow_the_direction() {
        let prefs = Preferences {
            split: true,
            ..Preferences::default()
        };
        let plan = Plan::new(&[TALL, WIDE, TALL], &prefs);
        assert_eq!(
            plan.units,
            [
                Page(0),
                Unit::Half(1, Half::First),
                Unit::Half(1, Half::Second),
                Page(2)
            ]
        );
        assert_eq!(
            (plan.unit_of(1), plan.unit_of(2), plan.unit_of(99)),
            (1, 3, 3)
        );
        assert_eq!(plan.find(Unit::Half(1, Half::Second)), 2);
        assert_eq!(Half::First.columns(1601, true), (800, 801));
        assert_eq!(Half::Second.columns(1601, true), (0, 800));
        assert_eq!(Half::First.columns(1601, false), (0, 800));
        assert_eq!(Pair(3, 4).on_screen(true), (4, Some(3)));
        assert_eq!(plan.around(1, 2, 1), [1, 0, 2]);
        assert_eq!(
            (plan.next(3), plan.previous(0), plan.next(0)),
            (None, None, Some(1))
        );
    }

    #[test]
    fn strip_with_a_card_between_chapters() {
        let cells = vec![
            Cell::Page(Some((800, 1600))),
            Cell::Fixed(100.),
            Cell::Page(None),
        ];
        let mut strip = StripLayout::new(cells, 400., 10.);
        assert_eq!(
            (strip.top(1), strip.top(2), strip.total()),
            (810., 920., 1720.)
        );
        assert_eq!(strip.visible(0., 810.), 0..1);
        assert!(strip.visible(800., 5.).is_empty());
        assert_eq!(strip.visible(805., 200.), 1..3);
        assert_eq!(
            strip.anchor_at(805.),
            Anchor {
                cell: 0,
                fraction: 1.
            }
        );
        assert!(!strip.set_sizes([(1, (1, 1))]) && strip.set_sizes([(2, (800, 800))]));
        assert_eq!(strip.total(), 1320.);
        assert_eq!(StripLayout::new(vec![], 10., 0.).visible(0., 100.), 0..0);
    }

    #[test]
    fn kinds() {
        assert_eq!(guess_kind(&[(800, 1200); 5]), ContentKind::Unknown);
        assert_eq!(
            guess_kind(&[(800, 12_000), (800, 1200), (800, 9000)]),
            ContentKind::Manhwa
        );
        assert_eq!(guess_kind(&[(1600, 1200); 4]), ContentKind::Artbook);
        assert_eq!(guess_kind(&[]), ContentKind::Unknown);
        let info = |xml: &str| {
            ComicInfo::parse(format!("<ComicInfo>{xml}</ComicInfo>").as_bytes()).unwrap()
        };
        let kind = |xml: &str| guess_kind_with(&[(800, 1200)], Some(&info(xml)));
        assert_eq!(kind("<Manga>YesAndRightToLeft</Manga>"), ContentKind::Manga);
        assert_eq!(kind("<Manga>No</Manga>"), ContentKind::Comic);
        assert_eq!(kind("<Genre>Webtoon, Action</Genre>"), ContentKind::Manhwa);
        assert_eq!(
            guess_kind_with(&[(800, 9000)], Some(&info("<LanguageISO>zh</LanguageISO>"))),
            ContentKind::Manhua
        );
    }

    fn sizes() -> impl Strategy<Value = Vec<Option<Size>>> {
        proptest::collection::vec(
            proptest::option::weighted(0.7, (100..3000u32, 100..20_000u32)),
            1..60,
        )
    }
    proptest! {
        #[test]
        fn pages_fit(w in 1..24_000u32, h in 1..48_000u32, x in 1..4000u32, y in 1..4000u32) {
            let (x, y) = (x as f32, y as f32);
            let (a, b) = fit((w, h), (x, y), Fit::Page, 1.);
            prop_assert!(a <= x * 1.0001 && b <= y * 1.0001);
            prop_assert!((a / b - w as f32 / h as f32).abs() <= 0.01 * (a / b));
            prop_assert!((fit((w, h), (x, y), Fit::Width, 1.).0 - x).abs() < x * 0.001);
            prop_assert!((fit((w, h), (x, y), Fit::Height, 1.).1 - y).abs() < y * 0.001);
        }
        #[test]
        fn pairs_fit_and_keep_their_shapes(
            a in 10..5000u32, b in 10..5000u32, h in 10..6000u32, k in 10..6000u32,
        ) {
            let p = fit_pair((a, h), (b, k), (1000., 650.), Fit::Page, 1.);
            prop_assert!(p.first + p.second <= 1000.01 && p.height <= 650.01 && p.height > 0.);
            prop_assert!((p.first / p.height - a as f32 / h as f32).abs() < 0.001 * (a as f32 / h as f32).max(1.));
        }
        #[test]
        fn every_page_is_shown_once_and_in_order(
            shapes in proptest::collection::vec((any::<bool>(), any::<bool>(), 0..10u8), 0..80),
            layout in 0..4usize, split: bool, cover: bool, smart_pairs: bool, rtl: bool,
        ) {
            let pages: Vec<PageShape> = shapes.iter().map(|(known, double, wide)| PageShape {
                size: known.then_some(if *wide == 0 { (1600, 1200) } else { (800, 1200) }),
                double: *double && *wide == 1,
            }).collect();
            let prefs = Preferences {
                layout: Mode::ALL[layout], split, cover, smart_pairs, rtl, ..Preferences::default()
            };
            let plan = Plan::new(&pages, &prefs);
            let shown: Vec<u32> = plan.units().iter()
                .filter(|u| !matches!(u, Unit::Half(_, Half::Second)))
                .flat_map(|u| u.pages()).collect();
            prop_assert_eq!(shown, (0..pages.len() as u32).collect::<Vec<_>>());
            for page in 0..pages.len() as u32 {
                prop_assert!(plan.get(plan.unit_of(page)).unwrap().contains(page));
            }
            for (i, unit) in (0..).zip(plan.units()) {
                prop_assert_eq!(plan.find(*unit), i);
                if let Unit::Pair(a, b) = unit
                    && smart_pairs {
                    prop_assert!(!pages[*a as usize].is_spread() && !pages[*b as usize].is_spread());
                }
            }
            // Walking forwards visits every unit once.
            let mut at = 0;
            let mut steps = 1;
            while let Some(next) = plan.next(at) { prop_assert_eq!(plan.previous(next), Some(at)); at = next; steps += 1; }
            prop_assert_eq!(steps, plan.len().max(1));
        }
        #[test]
        fn anchors_survive_new_sizes(
            sizes in sizes(), width in 50..3000u32, gap in 0..60u32, at in 0.0..1.0f64,
            learned in proptest::collection::vec((0..60usize, 100..3000u32, 100..20_000u32), 0..20),
        ) {
            let mut strip = StripLayout::from_sizes(&sizes, width as f32, gap as f32);
            let anchor = strip.anchor_at(strip.total() * at);
            let same = strip.anchor_at(strip.offset_of(anchor));
            prop_assert!(same.cell == anchor.cell || (anchor.fraction == 1. && same.cell == anchor.cell + 1));
            for (page, w, h) in learned {
                strip.set_sizes([(page as u32, (w, h))]);
                let offset = strip.offset_of(anchor);
                let top = strip.top(anchor.cell);
                let height = f64::from(strip.height(anchor.cell));
                prop_assert!((offset - top - height * f64::from(anchor.fraction)).abs() < 0.01);
                prop_assert!(offset <= strip.total() + 0.01);
            }
        }
        #[test]
        fn visible_cells_are_exactly_those_in_the_window(
            sizes in sizes(), gap in 0..60u32, at in -0.1..1.1f64, view in 1..5000u32,
        ) {
            let strip = StripLayout::from_sizes(&sizes, 700., gap as f32);
            let offset = strip.total() * at;
            let seen = strip.visible(offset, view as f32);
            for cell in 0..strip.len() {
                let (top, bottom) = (strip.top(cell), strip.top(cell) + f64::from(strip.height(cell)));
                let inside = top < offset + f64::from(view) && bottom > offset;
                prop_assert_eq!(seen.contains(&cell), inside, "{} {:?}", cell, seen);
            }
            prop_assert!(strip.offset_of(strip.anchor_at(offset)) <= strip.total());
        }
    }
}
