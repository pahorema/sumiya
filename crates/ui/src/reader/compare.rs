//! Two versions of a page, or two pages, seen together.
//!
//! With the divider both versions lie on the same spot of the stage and a line moves
//! between them. Side by side every page has a pane of its own; one zoom and one place
//! govern all of them.
use super::{
    Book, Panel, Reader,
    camera::{Xy, ZOOM_MAX, ZOOM_MIN},
    spread::USUAL,
    stage::Room,
};
use rune::{Drag, Phase};
use std::collections::HashMap;
use sumiya_core::{CancellationToken, ChapterId, Ctl, Fit, PageId, Priority};
use sumiya_reader::layout::{Size, fit};
use sumiya_renderer::PageTexture;
use sumiya_services::reading::{BAND, Want};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Divider,
    /// Versions of one page, beside each other.
    Side,
    /// Different pages, or the same page of two editions.
    Pages,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Version {
    Original,
    Better,
    /// Made by a network chosen by hand.
    Model(String),
}
#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    pub page: PageId,
    pub version: Version,
}
/// A pane laid out: where it is in the area, and where the page is in the pane. Pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub corner: Xy,
    pub size: Xy,
    pub page: [f64; 4],
}

pub struct Compare {
    pub kind: Kind,
    pub panes: Vec<Pane>,
    /// Where the divider is, 0 to 1.
    pub at: f64,
    zoom: f64,
    /// The point of the pages in the middle of the panes, in fractions.
    middle: Xy,
    /// Where the drag began: the middle then, or nothing for the divider.
    grabbed: Option<Option<Xy>>,
    /// Sizes of the pages, as far as they are known.
    sizes: HashMap<PageId, Size>,
    pub made: HashMap<(PageId, String), Rendition>,
}

/// A texture for the lens or a comparison, and the work that makes it.
pub(super) struct Rendition {
    pub size: Size,
    pub trim: bool,
    pub factor: Option<u8>,
    pub image: Option<PageTexture>,
    pub cancel: CancellationToken,
}
impl Drop for Rendition {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

const MOST: usize = 4;
/// Points on both sides of the divider that take hold of it.
const GRIP: f64 = 16.;

/// How many panes go beside each other: whatever leaves the pages largest.
fn columns(count: usize, area: Xy, shape: Size) -> usize {
    let height = |cols: usize| {
        let rows = count.div_ceil(cols);
        let (w, h) = (area[0] / cols as f64, area[1] / rows as f64);
        (w * f64::from(shape.1) / f64::from(shape.0.max(1))).min(h)
    };
    (1..=count)
        .max_by(|a, b| height(*a).total_cmp(&height(*b)))
        .unwrap_or(1)
}

impl Compare {
    fn new(kind: Kind, panes: Vec<Pane>) -> Self {
        Self {
            kind,
            panes,
            at: 0.5,
            zoom: 1.,
            middle: [0.5; 2],
            grabbed: None,
            sizes: HashMap::new(),
            made: HashMap::new(),
        }
    }
    pub fn versions(kind: Kind, pages: Vec<PageId>) -> Self {
        let panes = match kind {
            Kind::Divider => {
                let page = pages
                    .first()
                    .copied()
                    .unwrap_or(PageId::new(ChapterId(0), 0));
                vec![
                    Pane {
                        page,
                        version: Version::Better,
                    },
                    Pane {
                        page,
                        version: Version::Original,
                    },
                ]
            }
            _ => pages
                .into_iter()
                .take(1)
                .flat_map(|page| {
                    [Version::Original, Version::Better].map(|version| Pane { page, version })
                })
                .collect(),
        };
        Self::new(kind, panes)
    }
    pub fn pages(pages: Vec<PageId>) -> Self {
        let panes = pages
            .into_iter()
            .take(MOST)
            .map(|page| Pane {
                page,
                version: Version::Original,
            })
            .collect();
        Self::new(Kind::Pages, panes)
    }
    /// The panes have the stage to themselves.
    pub fn covers(&self) -> bool {
        self.kind != Kind::Divider
    }
    pub fn pages_shown(&self) -> impl Iterator<Item = PageId> + '_ {
        self.panes.iter().map(|p| p.page)
    }
    pub fn learn(&mut self, page: PageId, size: Size) {
        self.sizes.insert(page, size);
    }
    fn size(&self, page: PageId) -> Size {
        self.sizes.get(&page).copied().unwrap_or(USUAL)
    }

    pub fn cells(&self, room: &Room) -> Vec<Cell> {
        if self.panes.is_empty() {
            return Vec::new();
        }
        let gap = (6. * room.scale).round();
        let shape = self.size(self.panes[0].page);
        let cols = columns(self.panes.len(), room.area, shape);
        let rows = self.panes.len().div_ceil(cols);
        let size: Xy = [
            ((room.area[0] - gap * (cols - 1) as f64) / cols as f64).floor(),
            ((room.area[1] - gap * (rows - 1) as f64) / rows as f64).floor(),
        ];
        self.panes
            .iter()
            .enumerate()
            .map(|(i, pane)| {
                let (w, h) = self.size(pane.page);
                // A strip page shown whole would be a thread.
                let mode = if h > w * 5 / 2 { Fit::Width } else { Fit::Page };
                let (pw, ph) = fit(
                    (w, h),
                    (size[0] as f32, size[1] as f32),
                    mode,
                    self.zoom as f32,
                );
                let page = [f64::from(pw).round().max(1.), f64::from(ph).round().max(1.)];
                let at: Xy = std::array::from_fn(|k| {
                    if page[k] <= size[k] {
                        ((size[k] - page[k]) / 2.).floor()
                    } else {
                        (size[k] / 2. - self.middle[k] * page[k])
                            .round()
                            .clamp(size[k] - page[k], 0.)
                    }
                });
                Cell {
                    corner: [
                        (i % cols) as f64 * (size[0] + gap),
                        (i / cols) as f64 * (size[1] + gap),
                    ],
                    size,
                    page: [at[0], at[1], page[0], page[1]],
                }
            })
            .collect()
    }
    /// What the panes need. A factor stands for "enhanced, if possible".
    pub fn wants(&self, room: &Room, trim: bool) -> Vec<Want> {
        if !self.covers() {
            return Vec::new();
        }
        let mut out: Vec<Want> = Vec::new();
        for (pane, cell) in self.panes.iter().zip(self.cells(room)) {
            let [_, y, w, h] = cell.page;
            let factor = (pane.version == Version::Better).then_some(2);
            if let Some(same) = out.iter_mut().find(|o| o.page == pane.page) {
                same.factor = same.factor.or(factor);
                continue;
            }
            let from = (-y).max(0.) as u32;
            let to = (cell.size[1] - y).min(h).max(0.) as u32;
            out.push(Want {
                page: pane.page,
                priority: Priority::Visible,
                trim,
                target: self
                    .sizes
                    .contains_key(&pane.page)
                    .then_some((w as u32, h as u32)),
                rows: Some((from / BAND * BAND, to.div_ceil(BAND) * BAND)),
                full: false,
                factor,
            });
        }
        out
    }

    // ── Hands ────────────────────────────────────────────────────────────────────────
    /// A drag. False when it is meant for the page underneath.
    pub fn dragged(&mut self, d: &Drag, room: Room) -> bool {
        let x = f64::from(d.x) * room.scale;
        if self.kind == Kind::Divider {
            if d.phase == Phase::Down {
                let grip = GRIP * room.scale;
                self.grabbed = ((x - self.at * room.area[0]).abs() < grip).then_some(None);
            }
            if self.grabbed.is_none() {
                return false;
            }
            self.at = (x / room.area[0].max(1.)).clamp(0.02, 0.98);
            if d.phase == Phase::Up {
                self.grabbed = None;
            }
            return true;
        }
        match d.phase {
            Phase::Down => self.grabbed = Some(Some(self.middle)),
            _ => {
                let from = self.grabbed.flatten().unwrap_or(self.middle);
                let by = [f64::from(d.dx) * room.scale, f64::from(d.dy) * room.scale];
                self.middle = from;
                self.pan(by, &room);
                if d.phase == Phase::Up {
                    self.grabbed = None;
                }
            }
        }
        true
    }
    fn pan(&mut self, by: Xy, room: &Room) {
        // The first page that is larger than its pane sets the pace.
        let Some(cell) = self.cells(room).into_iter().next() else {
            return;
        };
        for k in 0..2 {
            let page = cell.page[2 + k];
            if page > cell.size[k] {
                let half = cell.size[k] / 2. / page;
                self.middle[k] = (self.middle[k] - by[k] / page).clamp(half, 1. - half);
            } else {
                self.middle[k] = 0.5;
            }
        }
    }
    pub fn moved(&mut self, by: Xy, room: &Room) -> bool {
        if !self.covers() {
            return false;
        }
        self.pan(by, room);
        true
    }
    pub fn zoomed(&mut self, factor: f64) -> bool {
        if !self.covers() {
            return false;
        }
        self.zoom = (self.zoom * factor).clamp(ZOOM_MIN.max(1.), ZOOM_MAX);
        true
    }
    /// Move every pane by a page. False when pages turn under the comparison instead.
    pub fn turn(&mut self, books: &HashMap<ChapterId, Book>, forward: bool) -> bool {
        if !self.covers() {
            return false;
        }
        let moved: Option<Vec<Pane>> = self
            .panes
            .iter()
            .map(|p| beside(books, p, if forward { 1 } else { -1 }))
            .collect();
        if let Some(moved) = moved {
            self.panes = moved;
            self.made.clear();
        }
        true
    }
    /// Move one pane alone, to put two editions in step.
    pub fn nudge(&mut self, books: &HashMap<ChapterId, Book>, pane: usize, forward: bool) {
        if let Some(p) = self.panes.get(pane)
            && let Some(next) = beside(books, p, if forward { 1 } else { -1 })
        {
            self.panes[pane] = next;
        }
    }
}
fn beside(books: &HashMap<ChapterId, Book>, pane: &Pane, by: i64) -> Option<Pane> {
    let pages = books.get(&pane.page.chapter)?.pages();
    let index = u32::try_from(i64::from(pane.page.index) + by)
        .ok()
        .filter(|i| *i < pages)?;
    Some(Pane {
        page: PageId::new(pane.page.chapter, index),
        version: pane.version.clone(),
    })
}

impl Reader {
    /// The page as it came against the better one.
    pub(super) fn compare_versions(&mut self, kind: Kind) {
        if self.compare.as_ref().is_some_and(|c| c.kind == kind) {
            self.compare = None;
        } else if let Some((first, _)) = self.pages_on_screen() {
            let page = PageId::new(self.chapter, first);
            if crate::theme::is_mobile() {
                // A comparison is an explicit request for this page, not prefetch.
                self.asked.insert(page, true);
            }
            let mut compare = Compare::versions(kind, vec![page]);
            self.teach(&mut compare);
            self.compare = Some(compare);
            self.original = false;
        }
        self.stale = true;
    }
    /// The page on screen beside the one after it.
    pub(super) fn compare_with_next(&mut self) {
        if self.compare.take().is_none()
            && let Some((first, last)) = self.pages_on_screen()
            && let Some(book) = self.book()
        {
            let other = if last > first {
                last
            } else if first + 1 < book.pages() {
                first + 1
            } else {
                first.saturating_sub(1)
            };
            let pages = vec![
                PageId::new(self.chapter, first),
                PageId::new(self.chapter, other),
            ];
            self.compare_pages(pages);
        }
        self.stale = true;
    }
    pub(super) fn compare_pages(&mut self, pages: Vec<PageId>) {
        let mut compare = Compare::pages(pages);
        self.teach(&mut compare);
        self.compare = Some(compare);
        if self.chrome.panel == Some(Panel::Pages) {
            self.chrome.panel = None;
        }
        self.stale = true;
    }
    /// Give the comparison the sizes that are known.
    pub(super) fn teach(&self, compare: &mut Compare) {
        let pages: Vec<PageId> = compare.pages_shown().collect();
        for page in pages {
            if let Some(size) = self
                .books
                .get(&page.chapter)
                .and_then(|b| b.size(page.index))
            {
                compare.learn(page, size);
            }
        }
    }
    /// Pages made by a network chosen by hand are asked for one at a time.
    pub(super) fn make_renditions(&mut self, ui: &crate::Ui) {
        let room = self.laid_for.get();
        let Some(compare) = &mut self.compare else {
            return;
        };
        let (trim, id) = (self.prefs.style.crop, self.ctx.page);
        compare.made.retain(|(page, model), made| {
            made.trim == trim
                && compare.panes.iter().any(|p| {
                    p.page == *page && matches!(&p.version, Version::Model(m) if m == model)
                })
        });
        if compare.made.values().any(|m| m.image.is_none()) {
            return;
        }
        let cells = compare.cells(&room);
        for (pane, cell) in compare.panes.iter().zip(cells) {
            let Version::Model(model) = &pane.version else {
                continue;
            };
            if !compare.sizes.contains_key(&pane.page)
                || compare
                    .made
                    .keys()
                    .any(|(page, m)| *page == pane.page && m == model)
            {
                continue;
            }
            let key = (pane.page, model.clone());
            let engine = self.engine.clone();
            let size = (cell.page[2] as u32, cell.page[3] as u32);
            let cancel = self.ctx.scope.child_token();
            let ctl = Ctl::new(Priority::Visible).cancel_with(cancel.clone());
            compare.made.insert(
                key.clone(),
                Rendition {
                    size,
                    trim,
                    factor: None,
                    image: None,
                    cancel: cancel.clone(),
                },
            );
            ui.work(
                &cancel.clone(),
                async move {
                    let result = engine.rendition(key.0, trim, &key.1, size, &ctl).await;
                    (key, result)
                },
                move |ui, (key, made), _| {
                    if cancel.is_cancelled() {
                        return;
                    }
                    ui.with_page::<Self, _>(id, |r, ui| {
                        let Some(compare) = &mut r.compare else {
                            return;
                        };
                        r.stale = true;
                        match made {
                            Ok(image) => {
                                if let Some(slot) = compare.made.get_mut(&key) {
                                    slot.image = Some(image);
                                }
                            }
                            Err(e) => {
                                compare.made.remove(&key);
                                for pane in &mut compare.panes {
                                    if pane.page == key.0
                                        && matches!(&pane.version, Version::Model(m) if *m == key.1)
                                    {
                                        pane.version = Version::Original;
                                    }
                                }
                                ui.report(&e);
                            }
                        }
                    });
                },
            );
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(i: u32) -> PageId {
        PageId::new(ChapterId(1), i)
    }
    fn room(w: f32, h: f32) -> Room {
        Room::new(w, h, 1., 46., 52.)
    }

    #[test]
    fn panes_use_the_window_well() {
        let shape = (1000, 1500);
        assert_eq!(columns(2, [1920., 980.], shape), 2);
        assert_eq!(columns(2, [700., 1820.], shape), 1);
        assert_eq!(columns(4, [3440., 1340.], shape), 4);
        assert_eq!(columns(4, [1000., 1500.], shape), 2);
        let c = Compare::pages(vec![page(0), page(1), page(2)]);
        for (w, h) in [(1920., 1080.), (720., 520.), (1080., 1920.)] {
            let room = room(w, h);
            let cells = c.cells(&room);
            assert_eq!(cells.len(), 3);
            for cell in cells {
                assert!(cell.corner[0] + cell.size[0] <= room.area[0]);
                assert!(cell.corner[1] + cell.size[1] <= room.area[1]);
                assert!(cell.page[0] >= 0. && cell.page[2] <= cell.size[0] + 1.);
            }
        }
    }
    #[test]
    fn panes_move_together() {
        let mut c = Compare::versions(Kind::Side, vec![page(3)]);
        c.learn(page(3), (1000, 1500));
        let room = room(1600., 1000.);
        assert!(c.zoomed(3.) && c.moved([-200., -300.], &room));
        let cells = c.cells(&room);
        assert_eq!(cells[0].page, cells[1].page);
        assert!(cells[0].page[1] < 0.);
        // The edge of the page is the end of the way.
        c.moved([-1e6, -1e6], &room);
        let cell = c.cells(&room)[0];
        assert_eq!(cell.page[1] + cell.page[3], cell.size[1]);
        let wants = c.wants(&room, false);
        assert_eq!((wants.len(), wants[0].factor), (1, Some(2)));
        assert!(wants[0].target.is_some());
        let mut d = Compare::versions(Kind::Divider, vec![page(3)]);
        assert!(!d.moved([5., 5.], &room) && !d.zoomed(2.) && d.wants(&room, false).is_empty());
    }
}
