//! The library, and the shelf of a single collection: the same titles, the same tools.
pub mod act;
pub mod assign;
mod bar;
mod duplicates;
pub mod filters;
pub mod plan;
mod preview;
pub mod tiles;

use super::Ctx;
use crate::{Route, Ui, kit::*, overlay, state::Screen};
use filters::{Filters, Panel};
use plan::{Line, Plan, Selection, Step, TypeAhead};
use rune::{DragPayload, GrowthSpec, Key, KeyEvent, TextEdit};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};
use sumiya_core::{
    CancellationToken, Collection, CollectionId, Error, Event, GroupBy, LibraryQuery, LibraryView,
    MangaId, MangaSummary, Publication, ReadingState, SortKey, text::fold,
};
use sumiya_i18n::{Named, language_name, number, t};
use sumiya_services::lists::{Shelf, Shelves};
use tiles::Titles;

const PANEL: f32 = 292.;
const HEAD: f32 = 44.;
const SCROLL: &str = "shelf-scroll";

/// How the titles are ordered. The library remembers it in the settings, a collection
/// only while its page is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Order {
    sort: SortKey,
    descending: bool,
    group: GroupBy,
}
/// Sizes of the cells for the width there is.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shape {
    cols: usize,
    cell: f32,
    line: f32,
    gap: f32,
    row_gap: f32,
}
type PlanKey = (u64, usize);

pub struct LibraryScreen {
    ctx: Ctx,
    collection: Option<CollectionId>,
    /// The collection itself, once it is known.
    about: Option<Collection>,
    /// The order last requested here, independent of changes in another window.
    order: Option<Order>,
    shelf: Option<Shelf>,
    /// Titles of the whole library: tells an empty library from a narrow filter.
    kept: u32,
    failed: Option<Error>,
    filters_failed: Option<Error>,
    filters_asked: u64,
    filters_stale: bool,
    filters_last: Instant,
    busy: bool,
    /// Counts the questions asked: only the last answer matters.
    asked: u64,
    /// Something changed since the titles were asked for.
    stale: bool,
    /// Coalesce changes while a batch of tiles is being refreshed.
    dirty: HashSet<MangaId>,
    touching: bool,
    last: Instant,
    search: TextEdit,
    filters: Filters,
    pub(super) panel: Panel,
    shelves: Shelves,
    /// Places that match the text, in order, and the same by place.
    found: Vec<u32>,
    /// All titles in groups, before the text narrows them.
    groups: Vec<(String, String, Vec<u32>)>,
    folded: HashSet<String>,
    /// Goes up whenever the plan has to be made again.
    version: u64,
    plan: RefCell<(PlanKey, Rc<Plan>)>,
    pub(super) selection: Selection,
    cursor: Option<usize>,
    ahead: TypeAhead,
    /// Folded titles by place, for type-ahead.
    names: Vec<String>,
    synopses: HashMap<MangaId, String>,
    /// Rows on screen.
    visible: Cell<(usize, usize)>,
    /// Rows not cut by the edges of the viewport or a sticky heading.
    whole: std::ops::Range<usize>,
    place: Place,
    /// Other titles are coming: show them from the first one.
    rewind: bool,
    preview: preview::Preview,
    /// In a collection ordered by hand: the cell a dragged title would land before.
    landing: Option<usize>,
    /// Successive drops must be written in the order they were made.
    last_move: Option<CancellationToken>,
    /// The rubber band being drawn over the grid, and what was chosen before it.
    band: Option<([f32; 4], Selection)>,
}

impl LibraryScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx, collection: Option<CollectionId>) -> Self {
        let mut screen = Self {
            ctx,
            collection,
            about: None,
            order: None,
            shelf: None,
            kept: 0,
            failed: None,
            filters_failed: None,
            filters_asked: 0,
            filters_stale: false,
            filters_last: Instant::now(),
            busy: false,
            asked: 0,
            stale: false,
            dirty: HashSet::new(),
            touching: false,
            last: Instant::now(),
            search: TextEdit::new(""),
            filters: Filters::default(),
            panel: Panel::default(),
            shelves: Shelves::default(),
            found: Vec::new(),
            groups: Vec::new(),
            folded: HashSet::new(),
            version: 1,
            plan: RefCell::default(),
            selection: Selection::default(),
            cursor: None,
            ahead: TypeAhead::default(),
            names: Vec::new(),
            synopses: HashMap::new(),
            visible: Cell::new((0, 0)),
            whole: 0..0,
            place: Place::default(),
            rewind: false,
            preview: preview::Preview::default(),
            landing: None,
            last_move: None,
            band: None,
        };
        if collection.is_none() {
            screen.filters = std::mem::take(
                &mut *PRESET
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
        }
        screen.load_filters(ui);
        // A collection says how it wants to be ordered before its titles are asked for.
        if collection.is_none() {
            screen.load(ui);
        }
        screen
    }

    fn order(&self, ui: &Ui) -> Order {
        let library = &ui.settings().library;
        match self.collection {
            None => Order {
                sort: library.sort,
                descending: library.descending,
                group: library.group,
            },
            Some(_) => self.order.unwrap_or_else(|| {
                let by_hand = self.about.as_ref().is_some_and(|c| c.rule.is_none());
                Order {
                    sort: if by_hand {
                        SortKey::Manual
                    } else {
                        SortKey::Title
                    },
                    descending: false,
                    group: GroupBy::None,
                }
            }),
        }
    }
    fn set_order(&mut self, ui: &mut Ui, edit: impl FnOnce(&mut Order)) {
        let mut order = self.order(ui);
        let before = order;
        edit(&mut order);
        self.order = Some(order);
        if self.collection.is_none() {
            ui.change(|s| {
                s.library.sort = order.sort;
                s.library.descending = order.descending;
                s.library.group = order.group;
            });
        }
        if (order.sort, order.descending) != (before.sort, before.descending)
            || order.sort == SortKey::Random
        {
            self.rewind = true;
            self.load(ui);
        } else {
            self.regroup(ui);
        }
    }
    /// Can titles be moved about by hand here?
    fn by_hand(&self, ui: &Ui) -> bool {
        let order = self.order(ui);
        self.about.as_ref().is_some_and(|c| c.rule.is_none())
            && order.sort == SortKey::Manual
            && !order.descending
            && order.group == GroupBy::None
            && self.search.text.trim().is_empty()
            && self.filters.is_empty()
    }

    fn load(&mut self, ui: &mut Ui) {
        if self.collection.is_some() && self.about.is_none() {
            return;
        }
        self.busy = true;
        self.stale = false;
        self.dirty.clear();
        self.last = Instant::now();
        self.asked += 1;
        let asked = self.asked;
        let order = self.order(ui);
        if self.collection.is_none() {
            self.order = Some(order);
        }
        let query = LibraryQuery {
            rule: self.filters.rule(),
            collection: self.collection,
            sort: order.sort,
            descending: order.descending,
            ..LibraryQuery::default()
        };
        let app = ui.app.clone();
        let work = async move {
            let shelf = app.shelf(query).await?;
            let kept = app
                .query(|library| library.count(&LibraryQuery::default()))
                .await?;
            Ok((shelf, kept))
        };
        let page = self.ctx.page;
        ui.work(
            &self.ctx.scope,
            work,
            move |ui, result: sumiya_core::Result<_>, tx| {
                ui.with_page::<Self, _>(page, |s, ui| {
                    if s.asked != asked {
                        return;
                    }
                    s.busy = false;
                    match result {
                        Ok((shelf, kept)) => {
                            s.kept = kept;
                            s.failed = None;
                            s.arrived(ui, shelf);
                            s.rewind(tx);
                        }
                        Err(e) => s.failed = Some(e),
                    }
                    tx.request_poll();
                });
            },
        );
    }
    fn arrived(&mut self, ui: &Ui, shelf: Shelf) {
        self.names = shelf.titles.iter().map(|m| fold(&m.title)).collect();
        self.shelf = Some(shelf);
        self.regroup(ui);
    }
    fn load_filters(&mut self, ui: &mut Ui) {
        self.filters_stale = false;
        self.filters_last = Instant::now();
        self.filters_asked += 1;
        let asked = self.filters_asked;
        let app = ui.app.clone();
        let page = self.ctx.page;
        ui.work(
            &self.ctx.scope,
            async move { app.filters().await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, ui| {
                    if asked != s.filters_asked {
                        return;
                    }
                    match result {
                        Ok((facets, shelves)) => {
                            s.panel.fill(facets, &shelves);
                            s.shelves_arrived(ui, shelves);
                        }
                        Err(e) if s.collection.is_some() => s.filters_failed = Some(e),
                        Err(e) => tracing::warn!("filters: {e:#}"),
                    }
                });
            },
        );
    }

    fn shelves_arrived(&mut self, ui: &mut Ui, shelves: Shelves) {
        self.filters_failed = None;
        if let Some(id) = self.collection {
            let first = self.about.is_none();
            self.about = shelves.collections.iter().find(|c| c.id == id).cloned();
            if self.about.is_none() {
                self.filters_failed = Some(Error::new(
                    sumiya_core::ErrorKind::NotFound,
                    "no such collection",
                ));
            } else if first {
                self.load(ui);
            }
        }
        let regroup = self.order(ui).group == GroupBy::Category
            && self.shelves.categories != shelves.categories;
        self.shelves = shelves;
        if regroup {
            self.regroup(ui);
        }
    }
    /// Put the titles into the groups the reader wants.
    fn regroup(&mut self, ui: &Ui) {
        let Some(shelf) = &self.shelf else { return };
        let by = self.order(ui).group;
        self.groups = if by == GroupBy::None {
            vec![(
                String::new(),
                String::new(),
                (0..shelf.titles.len() as u32).collect(),
            )]
        } else {
            let places: HashMap<MangaId, u32> = shelf
                .titles
                .iter()
                .enumerate()
                .map(|(i, m)| (m.id, i as u32))
                .collect();
            let names = if by == GroupBy::Category {
                self.shelves
                    .categories
                    .iter()
                    .map(|c| c.name.clone())
                    .collect()
            } else {
                Vec::new()
            };
            sumiya_library::group(&shelf.titles, by, &names)
                .into_iter()
                .map(|g| {
                    let title = heading(by, &g.key, &g.title);
                    (
                        g.key,
                        title,
                        g.ids
                            .iter()
                            .filter_map(|id| places.get(id).copied())
                            .collect(),
                    )
                })
                .collect()
        };
        self.refilter();
    }
    fn rewind(&mut self, tx: &mut Tx) {
        if std::mem::take(&mut self.rewind) {
            tx.scroll_to_instant(SCROLL, 0., 0.);
        }
    }
    /// Apply the text that was typed. Runs at every keystroke.
    fn refilter(&mut self) {
        let Some(shelf) = &self.shelf else { return };
        let _timer = sumiya_diagnostics::Metric::LibraryFilter.timer();
        self.found = shelf
            .find(&self.search.text)
            .into_iter()
            .map(|i| i as u32)
            .collect();
        self.selection
            .restrict(self.found.iter().map(|i| shelf.titles[*i as usize].id));
        self.band = None;
        self.preview.close();
        self.version += 1;
        self.cursor = None;
    }
    pub(super) fn narrow(&mut self, ui: &mut Ui, edit: impl FnOnce(&mut Filters)) {
        edit(&mut self.filters);
        self.rewind = true;
        self.load(ui);
    }

    /// The arrangement for this many columns, made again only when something changed.
    fn plan(&self, headed: bool, cols: usize) -> Rc<Plan> {
        let key = (self.version, cols);
        if self.plan.borrow().0 != key {
            let total = self.shelf.as_ref().map_or(0, |s| s.titles.len());
            let groups = if self.found.len() == total {
                self.groups.clone()
            } else {
                let mut shown = vec![false; total];
                for i in &self.found {
                    shown[*i as usize] = true;
                }
                let keep = |(key, title, places): &(String, String, Vec<u32>)| {
                    let places = places
                        .iter()
                        .copied()
                        .filter(|i| shown[*i as usize])
                        .collect();
                    (key.clone(), title.clone(), places)
                };
                self.groups.iter().map(keep).collect()
            };
            let plan = Plan::new(groups, headed, &self.folded, cols);
            *self.plan.borrow_mut() = (key, Rc::new(plan));
        }
        self.plan.borrow().1.clone()
    }
    /// Poll can replace the shelf before Rune delivers input from the previous frame.
    /// No cells from that frame are safe to use until the new shelf is drawn.
    fn drawn(&self) -> Rc<Plan> {
        let ((version, _), plan) = &*self.plan.borrow();
        if *version == self.version {
            plan.clone()
        } else {
            Rc::default()
        }
    }
    fn title_at(&self, plan: &Plan, cell: usize) -> Option<&MangaSummary> {
        self.shelf
            .as_ref()?
            .titles
            .get(*plan.cells.get(cell)? as usize)
    }
    fn ids(&self, plan: &Plan) -> Vec<MangaId> {
        let Some(shelf) = &self.shelf else {
            return Vec::new();
        };
        plan.cells
            .iter()
            .map(|i| shelf.titles[*i as usize].id)
            .collect()
    }
    /// Select what the text and the filters leave, in folded groups too.
    fn select_all(&mut self) {
        self.preview.close();
        if let Some(shelf) = &self.shelf {
            self.selection
                .all(self.found.iter().map(|i| shelf.titles[*i as usize].id));
        }
    }
    pub(super) fn chosen(&self) -> Vec<MangaId> {
        let Some(shelf) = &self.shelf else {
            return Vec::new();
        };
        self.found
            .iter()
            .map(|i| shelf.titles[*i as usize].id)
            .filter(|id| self.selection.has(*id))
            .collect()
    }
    /// The same title can be under two headings, and keys must differ.
    fn cell_key(&self, plan: &Plan, cell: usize) -> String {
        let Some(m) = self.title_at(plan, cell) else {
            return String::new();
        };
        if plan.sections.len() < 2 {
            return format!("title-{}", m.id);
        }
        let section = plan
            .sections
            .iter()
            .position(|s| (s.from..s.to).contains(&cell))
            .unwrap_or(0);
        format!("title-{section}-{}", m.id)
    }
    fn cell_named(&self, plan: &Plan, key: &str) -> Option<usize> {
        let key = key.rsplit('/').next()?;
        if let Some(cell) = self.cursor.filter(|cell| self.cell_key(plan, *cell) == key) {
            return Some(cell);
        }
        let rest = key.strip_prefix("title-")?;
        let (section, id) = rest
            .split_once('-')
            .map_or((None, rest), |(s, id)| (s.parse::<usize>().ok(), id));
        let id = MangaId(id.parse().ok()?);
        let within = section
            .and_then(|s| plan.sections.get(s))
            .map_or(0..plan.count(), |s| s.from..s.to);
        within
            .into_iter()
            .find(|cell| self.title_at(plan, *cell).is_some_and(|m| m.id == id))
    }

    fn shape(&self, ui: &Ui, width: f32) -> Shape {
        let look = &ui.settings().appearance;
        let wanted = f32::from(look.cover_width);
        match ui.settings().library.view {
            LibraryView::Grid => {
                let gap = dense(26., 20., 14.);
                // On a small window two covers side by side are better than one and a half.
                let (cols, cell) = columns(width, wanted.min((width - gap) / 2.), gap);
                let row_gap = dense(28., 22., 14.);
                let line =
                    tiles::cover_height(cell) + tiles::caption_height(LibraryView::Grid) + row_gap;
                Shape {
                    cols,
                    cell,
                    line,
                    gap,
                    row_gap,
                }
            }
            LibraryView::Compact => {
                let gap = dense(16., 12., 8.);
                let (cols, cell) = columns(width, (wanted * 0.7).max(72.), gap);
                let row_gap = dense(18., 14., 9.);
                let line = tiles::cover_height(cell)
                    + tiles::caption_height(LibraryView::Compact)
                    + row_gap;
                Shape {
                    cols,
                    cell,
                    line,
                    gap,
                    row_gap,
                }
            }
            LibraryView::List => Shape {
                cols: 1,
                cell: width,
                line: tiles::row_height(),
                gap: 0.,
                row_gap: 0.,
            },
            LibraryView::Detailed => {
                let gap = 32.;
                let cols = ((width + gap) / (440. * frame().text.min(1.2) + gap))
                    .floor()
                    .max(1.);
                let cell = ((width - gap * (cols - 1.)) / cols).floor();
                Shape {
                    cols: cols as usize,
                    cell,
                    line: tiles::detail_height(),
                    gap,
                    row_gap: 0.,
                }
            }
        }
    }

    // ── Moving about ─────────────────────────────────────────────────────────────────
    fn go_to(&mut self, tx: &mut Tx, cell: usize) {
        let plan = self.drawn();
        let Some(line) = plan.line_of(cell) else {
            return;
        };
        self.cursor = Some(cell);
        self.preview.close();
        tx.scroll_into_view(line_key(plan.cols, line));
        tx.focus_when_shown(self.cell_key(&plan, cell), true);
    }
    /// Keys over the titles. `here` is the title that has the focus.
    fn keys(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let plan = self.drawn();
        if plan.count() == 0 {
            return false;
        }
        let here = tx.focused().and_then(|key| self.cell_named(&plan, key));
        if e.mods.alt {
            return false;
        }
        let rows = {
            let (from, to) = self.visible.get();
            (to.saturating_sub(from + 1)).max(1) as isize
        };
        let step = match e.key {
            Key::Left => Step::Left,
            Key::Right => Step::Right,
            Key::Up => Step::Up,
            Key::Down => Step::Down,
            Key::PageUp => Step::Rows(-rows),
            Key::PageDown => Step::Rows(rows),
            Key::Home => Step::Start,
            Key::End => Step::End,
            _ => return self.other_keys(ui, e, tx, &plan, here),
        };
        // The first arrow shows where the keyboard is; the next ones move.
        let first = plan.lines[self.visible.get().0.min(plan.lines.len() - 1)..]
            .iter()
            .find_map(|l| match l {
                Line::Cells(from, _) => Some(*from),
                Line::Head(_) => None,
            });
        let to = match (here.or(self.cursor), step) {
            (Some(cell), _) => plan.step(cell, step),
            (None, Step::Start | Step::End) => plan.step(0, step),
            (None, _) => first.unwrap_or(0),
        };
        if e.mods.shift {
            let order = self.ids(&plan);
            if self.selection.is_empty()
                && let Some(cell) = here
            {
                self.selection.toggle(order[cell]);
            }
            self.selection.extend(&order, to, e.mods.cmd);
        }
        self.go_to(tx, to);
        true
    }
    fn other_keys(
        &mut self,
        ui: &mut Ui,
        e: &KeyEvent,
        tx: &mut Tx,
        plan: &Plan,
        here: Option<usize>,
    ) -> bool {
        let id = here
            .and_then(|cell| self.title_at(plan, cell))
            .map(|m| m.id);
        match &e.key {
            Key::Text(s) if s == " " && !self.ahead.is_typing(Instant::now()) => {
                let Some(id) = id else { return false };
                self.selection.toggle(id);
                self.preview.close();
            }
            Key::Enter if e.mods.cmd => {
                let Some(id) = id else { return false };
                ui.open_tab(Route::Manga(id), false);
            }
            Key::Delete => {
                let ids = if self.selection.is_empty() {
                    id.into_iter().collect()
                } else {
                    self.chosen()
                };
                match self
                    .collection
                    .filter(|_| self.about.as_ref().is_some_and(|c| c.rule.is_none()))
                {
                    Some(from) => {
                        act::change(ui, ids, sumiya_services::Change::Collection(from, false))
                    }
                    None => act::remove(ui, ids),
                }
            }
            Key::Function(2) => {
                let ids = if self.selection.is_empty() {
                    id.into_iter().collect()
                } else {
                    self.chosen()
                };
                crate::screens::title::edit::open(ui, ids);
            }
            Key::Text(s) if !e.mods.cmd && !e.mods.ctrl && s.chars().all(char::is_alphanumeric) => {
                let from = here.or(self.cursor);
                let name = |cell: usize| self.names[plan.cells[cell] as usize].as_str();
                let Some(to) = self
                    .ahead
                    .press(&fold(s), Instant::now(), from, name, plan.count())
                else {
                    return true;
                };
                self.go_to(tx, to);
            }
            _ => return false,
        }
        true
    }

    fn resize_covers(&mut self, ui: &mut Ui, by: f32) {
        let now = f32::from(ui.settings().appearance.cover_width);
        let next = (now * by).round().clamp(96., 320.) as u16;
        if f32::from(next) != now {
            self.preview.close();
            ui.change(|s| s.appearance.cover_width = next);
        }
    }

    fn random(&mut self, ui: &mut Ui) {
        let Some(shelf) = &self.shelf else { return };
        if self.found.is_empty() {
            return;
        }
        // Any fast clock is dice enough for this.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let pick = &shelf.titles[self.found[now as usize / 100 % self.found.len()] as usize];
        tiles::open(ui, pick);
    }

    fn want_synopses(&mut self, ui: &mut Ui, ids: Vec<MangaId>) {
        let ids: Vec<MangaId> = ids
            .into_iter()
            .filter(|id| !self.synopses.contains_key(id))
            .collect();
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            self.synopses.insert(*id, String::new());
        }
        let app = ui.app.clone();
        let page = self.ctx.page;
        ui.work(
            &self.ctx.scope,
            async move { app.synopses(ids).await },
            move |ui, found, _| {
                ui.with_page::<Self, _>(page, |s, _| match found {
                    Ok(found) => s.synopses.extend(found),
                    Err(e) => tracing::warn!("synopses: {e:#}"),
                });
            },
        );
    }

    // ── Drawing ──────────────────────────────────────────────────────────────────────
    fn body(&self, ui: &Ui, width: f32, g: f32) -> El {
        let c = p();
        if let Some(e) = self.filters_failed.as_ref().or(self.failed.as_ref()) {
            return trouble(e, g, |ui, _| {
                ui.with::<Self, _>(|s, ui| {
                    s.failed = None;
                    s.filters_failed = None;
                    s.load_filters(ui);
                    s.load(ui);
                });
            });
        }
        if self.shelf.is_none() {
            return col().w_full().px(g).child(skeleton());
        }
        let order = self.order(ui);
        let view = ui.settings().library.view;
        let shape = self.shape(ui, width);
        let headed = order.group != GroupBy::None;
        // Rune anchors a row when its height changes. A different column count
        // changes the rows themselves, so follow a title into its new row instead.
        let (version, cols) = self.plan.borrow().0;
        let anchor = if version == self.version && cols != shape.cols && self.place.offset() > 8. {
            let (start, end) = self.visible.get();
            self.drawn()
                .anchor(start..end, self.whole.clone(), self.cursor)
        } else {
            None
        };
        let plan = self.plan(headed, shape.cols);
        if plan.is_empty() {
            return el()
                .w_full()
                .grow(1.)
                .px(g)
                .pb(g.min(36.))
                .child(self.nothing())
                .h_full();
        }
        let columns = if view == LibraryView::List {
            tiles::columns_for(width)
        } else {
            Vec::new()
        };
        let columns: Rc<[tiles::Column]> = columns.into();
        let (count, cols) = (plan.lines.len(), shape.cols);
        let head = (HEAD * frame().text).round();
        let heights = plan.clone();
        let pins = Pins::new(headed);
        let list = pins.group(col());
        let build = {
            let (plan, columns) = (plan.clone(), columns.clone());
            move |ui: &Ui, i: usize| match plan.lines.get(i) {
                Some(Line::Head(section)) => pins.pin(section_head(&plan, *section, head), 0.),
                Some(Line::Cells(from, to)) => {
                    let Some(s) = ui.screen::<Self>() else {
                        return el();
                    };
                    let cells =
                        (*from..*to).map(|cell| s.cell(ui, &plan, cell, shape, view, &columns));
                    pins.row(
                        row()
                            .w_full()
                            .h(shape.line)
                            .gap(shape.gap)
                            .items_start()
                            .children(cells),
                    )
                }
                None => el(),
            }
        };
        let mut list = list
            .key("shelf")
            .role("list")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                count,
                shape.line,
                move |_: &Ui, i| Cow::Owned(line_key(cols, i)),
                build,
            )
            .virtual_rows_version((self.version, cols, count, view == LibraryView::Detailed))
            .virtual_row_heights(move |_: &Ui, i| match heights.lines.get(i) {
                Some(Line::Head(_)) => head,
                _ => shape.line,
            })
            .virtual_row_heights_version((self.version, cols, shape.line.to_bits(), head.to_bits()))
            .virtual_sticky_headers(plan.heads())
            .on_visible_rows_detail(move |ui: &mut Ui, rows| {
                ui.with::<Self, _>(|s, ui| {
                    let r = rows.overlapping;
                    s.visible.set((r.start, r.end));
                    s.whole = rows.fully_visible;
                    if view == LibraryView::Detailed {
                        let plan = s.drawn();
                        let cells = plan.lines
                            [r.start.min(plan.lines.len())..r.end.min(plan.lines.len())]
                            .iter()
                            .flat_map(|l| {
                                if let Line::Cells(a, b) = l {
                                    *a..*b
                                } else {
                                    0..0
                                }
                            });
                        let ids = cells
                            .filter_map(|cell| s.title_at(&plan, cell).map(|m| m.id))
                            .collect();
                        s.want_synopses(ui, ids);
                    }
                });
                false
            });
        if let Some(line) = anchor.and_then(|cell| plan.line_of(cell)) {
            list = list.on_layout_any(move |_, tx| {
                tx.scroll_key_to(line_key(cols, line), if headed { head } else { 0. });
            });
        }
        let mut content = col()
            .w_full()
            .px(g)
            .pt(2.)
            .pb(if self.selection.is_active() { 96. } else { 40. })
            .child(list);
        if !frame().mobile && matches!(view, LibraryView::Grid | LibraryView::Compact) {
            if let Some(([x0, y0, x1, y1], _)) = &self.band {
                content = content.child(
                    el().absolute(x0.min(*x1), y0.min(*y1))
                        .size((x1 - x0).abs(), (y1 - y0).abs())
                        .radius(2.)
                        .fill(c.accent.alpha(0.12))
                        .border(1., c.accent_ink)
                        .inert()
                        .a11y_hidden(),
                );
            }
            // Starts on the space between covers; a finger still scrolls.
            content = content
                .touch_drag_axis(true)
                .on_drag(move |ui: &mut Ui, d, tx| {
                    let keep = d.press_mods.cmd || d.press_mods.shift;
                    let rect = [d.start_x, d.start_y, d.x, d.y];
                    tx.instant();
                    ui.with::<Self, _>(|s, _| {
                        if d.cancelled {
                            if let Some((_, before)) = s.band.take() {
                                s.selection = before;
                            }
                        } else {
                            s.stretch(rect, (g, 2.), shape, head, keep, d.phase == rune::Phase::Up);
                        }
                    });
                });
        }
        // Keep the variable-height description outside the band's coordinate space.
        if let Some(about) = self.about.as_ref().filter(|c| !c.description.is_empty()) {
            content = col()
                .w_full()
                .child(
                    label(
                        about.description.clone(),
                        body(13.5, 450.).lh((20. * frame().text).round()),
                        c.ink2,
                    )
                    .w_full()
                    .max_w(760. + 2. * g)
                    .px(g)
                    .wrap()
                    .pb(18.),
                )
                .child(content);
        }
        let scroll = page_scroll(SCROLL, &self.place, content, if headed { head } else { 0. })
            .on_key(|ui: &mut Ui, e, tx| {
                ui.with::<Self, _>(|s, ui| s.keys(ui, e, tx))
                    .unwrap_or(false)
            })
            .on_wheel(|ui: &mut Ui, e, _| {
                if !e.mods.cmd && !e.mods.ctrl {
                    return false;
                }
                let grid = matches!(
                    ui.settings().library.view,
                    LibraryView::Grid | LibraryView::Compact
                );
                if grid && e.dy != 0. {
                    ui.with::<Self, _>(|s, ui| {
                        s.resize_covers(ui, (e.dy * 0.0022).exp().clamp(0.8, 1.25))
                    });
                }
                true
            });
        if view == LibraryView::List {
            return col()
                .w_full()
                .grow(1.)
                .shrink()
                .min_h(0.)
                .child(under_heading(self.columns_head(ui, &columns, g)))
                .child(scroll);
        }
        scroll
    }

    fn cell(
        &self,
        ui: &Ui,
        plan: &Plan,
        i: usize,
        shape: Shape,
        view: LibraryView,
        columns: &[tiles::Column],
    ) -> El {
        let Some(m) = self.title_at(plan, i) else {
            return el();
        };
        let c = p();
        let id = m.id;
        let key = self.cell_key(plan, i);
        let active = self.selection.is_active();
        let chosen = active.then(|| self.selection.has(id));
        let w = shape.cell;
        let mut face = match view {
            LibraryView::Grid | LibraryView::Compact => {
                tiles::tile(ui, key.clone(), m, w, view, chosen)
            }
            LibraryView::List => tiles::list_row(ui, key.clone(), m, columns),
            LibraryView::Detailed => tiles::detailed(
                ui,
                key.clone(),
                m,
                w,
                self.synopses.get(&id).map(String::as_str),
            ),
        };
        if let Some(selected) = chosen {
            face = face.checked(selected);
        }
        if chosen == Some(true) && matches!(view, LibraryView::List | LibraryView::Detailed) {
            face = face.fill(c.accent_soft);
        }
        let box_at = match view {
            LibraryView::Grid | LibraryView::Compact => (w - 27., 7.),
            LibraryView::List => (12., (shape.line - 20.) / 2.),
            LibraryView::Detailed => (7., 7.),
        };
        if active && frame().mobile {
            // The whole tile toggles selection, including its corner.
            let mark = tick_mark(chosen.filter(|on| *on))
                .size(20., 20.)
                .absolute(box_at.0, box_at.1)
                .inert();
            face = face.child(if chosen == Some(true) {
                mark
            } else {
                mark.fill(c.bg.alpha(0.82))
            });
        } else if active || frame().hover {
            face = face.child(
                tick(
                    format!("{key}-tick"),
                    t("select"),
                    chosen == Some(true),
                    move |ui, _| {
                        ui.with::<Self, _>(|s, _| {
                            s.cursor = Some(i);
                            s.selection.toggle(id);
                            s.preview.close();
                        });
                    },
                )
                .absolute(box_at.0, box_at.1)
                .focusable(false)
                .fill(if chosen == Some(true) {
                    c.accent
                } else {
                    c.bg.alpha(0.82)
                })
                .group_opacity(if active { 1. } else { 0. }, 1.)
                .group_focus_within(key.clone()),
            );
        }
        if self.landing == Some(i) {
            face = face.child(
                el().absolute(-shape.gap / 2. - 1.5, 0.)
                    .size(3., (shape.line - 24.).max(20.))
                    .radius(1.5)
                    .fill(c.accent)
                    .inert(),
            );
        }
        face = tiles::ready(face, m)
            .on_press(move |ui: &mut Ui, tx: &mut Tx| press(ui, tx, i))
            .on_middle_press(move |ui: &mut Ui| ui.open_tab(Route::Manga(id), false))
            .on_secondary_press(move |ui: &mut Ui, at, _| {
                ui.with::<Self, _>(|s, ui| {
                    s.preview.close();
                    s.cursor = Some(i);
                    // Over a selection the menu is about all of it.
                    let ids = if s.selection.has(id) {
                        s.chosen()
                    } else {
                        vec![id]
                    };
                    let from = match (s.collection, s.about.as_ref()) {
                        (Some(id), Some(c)) if c.rule.is_none() => act::From::Collection(id),
                        _ => act::From::Anywhere,
                    };
                    act::menu(ui, ids, (at.x, at.y), from);
                });
            });
        if frame().mobile && !self.by_hand(ui) {
            return face;
        }
        let name = m.title.clone();
        face = face
            .draggable(move |ui: &Ui| {
                let s = ui.screen::<Self>()?;
                let ids = if s.selection.has(id) {
                    s.chosen()
                } else {
                    vec![id]
                };
                Some(DragPayload::new(Titles(ids)))
            })
            .drag_preview(move |ui: &Ui| {
                let n = ui
                    .screen::<Self>()
                    .filter(|s| s.selection.has(id))
                    .map_or(1, |s| s.selection.len());
                carried(ui, id, &name, n)
            })
            .on_payload_drag_start(|ui: &mut Ui, _, _| {
                ui.with::<Self, _>(|s, _| s.preview.close());
            })
            .on_payload_drag_end(|ui: &mut Ui, _, _| {
                ui.with::<Self, _>(|s, _| s.landing = None);
            });
        if self.by_hand(ui) {
            face = face
                .accepts_payload(|_: &Ui, payload| payload.is::<Titles>())
                .on_payload_hover(move |ui: &mut Ui, hover, _| {
                    ui.with::<Self, _>(|s, _| {
                        s.landing = (hover.phase() != rune::PayloadHoverPhase::Leave).then_some(i);
                    });
                })
                .on_payload_drop_as(move |ui: &mut Ui, titles: &Titles, _, _| {
                    ui.with::<Self, _>(|s, ui| s.move_before(ui, &titles.0, id));
                });
        }
        if ui.settings().appearance.hover_preview
            && frame().hover
            && !active
            && view != LibraryView::Detailed
        {
            face = preview::watch(face, id, key);
        }
        face
    }

    /// The rubber band reaches from one corner to the other. `origin` is where the first
    /// cell is.
    fn stretch(
        &mut self,
        rect: [f32; 4],
        origin: (f32, f32),
        shape: Shape,
        head: f32,
        keep: bool,
        end: bool,
    ) {
        let [x0, y0, x1, y1] = rect;
        if self.band.is_none() {
            if (x1 - x0).abs() + (y1 - y0).abs() < 6. {
                return;
            }
            self.preview.close();
            let before = std::mem::take(&mut self.selection);
            self.selection.mode = before.mode;
            self.band = Some((rect, before));
        }
        let plan = self.drawn();
        let inside = plan.within(
            (
                x0.min(x1) - origin.0,
                y0.min(y1) - origin.1,
                x0.max(x1) - origin.0,
                y0.max(y1) - origin.1,
            ),
            (shape.cell, shape.gap),
            (shape.line, shape.row_gap, head),
        );
        if let (Some((band, before)), Some(shelf)) = (&mut self.band, &self.shelf) {
            *band = rect;
            let ids = inside
                .into_iter()
                .map(|cell| shelf.titles[plan.cells[cell] as usize].id);
            self.selection.band(ids, keep.then_some(before));
        }
        if end {
            self.band = None;
        }
    }

    /// Put titles before another one, in a collection ordered by hand.
    fn move_before(&mut self, ui: &mut Ui, ids: &[MangaId], target: MangaId) {
        self.landing = None;
        let Some(collection) = self.collection else {
            return;
        };
        if ids.contains(&target) {
            return;
        }
        let done = CancellationToken::new();
        let previous = self.last_move.replace(done.clone());
        let (app, ids) = (ui.app.clone(), ids.to_vec());
        ui.act(
            async move {
                let _finished = done.drop_guard();
                if let Some(previous) = previous {
                    previous.cancelled().await;
                }
                app.query(move |library| library.move_in_collection(collection, &ids, target))
                    .await
            },
            move |ui, before, _| {
                let Some(before) = before else { return };
                let undo = sumiya_services::Undo::new(move |library| {
                    library.reorder_collection(collection, &before)
                });
                act::done(ui, t("notice-order-changed"), undo);
            },
        );
    }

    fn nothing(&self) -> El {
        let narrowed = !self.filters.is_empty() || !self.search.text.trim().is_empty();
        if narrowed {
            return empty(
                t("empty-library-filter"),
                "",
                vec![button("clear-filters", t("filter-clear")).on(|ui, _| {
                    ui.with::<Self, _>(|s, ui| s.clear(ui));
                })],
                false,
            );
        }
        if self.collection.is_some() {
            let by_hand = self.about.as_ref().is_some_and(|c| c.rule.is_none());
            return empty(
                t("empty-collection"),
                t(if by_hand {
                    "empty-collection-hint"
                } else {
                    "empty-collection-smart-hint"
                }),
                vec![
                    button("to-library", t("nav-library"))
                        .glyph(&icons::LIBRARY)
                        .on(|ui, _| ui.go(Route::Library)),
                ],
                false,
            );
        }
        let ways = vec![
            button("add-folder", t("library-folder-add"))
                .primary()
                .glyph(&icons::FOLDER_PLUS)
                .on(crate::files::follow),
            button("open-file", t("open-file"))
                .glyph(&icons::FILE)
                .on(|ui, tx| crate::files::open(ui, tx, false)),
            button("to-sources", t("nav-discover"))
                .quiet()
                .glyph(&icons::EXPLORE)
                .on(|ui, _| ui.start(Route::Discover)),
        ];
        empty(
            t("empty-library"),
            t("empty-library-hint"),
            ways,
            !frame().mobile,
        )
    }
    fn clear(&mut self, ui: &mut Ui) {
        self.search = TextEdit::new("");
        self.filters.clear();
        self.rewind = true;
        self.load(ui);
    }
}

fn line_key(cols: usize, line: usize) -> String {
    format!("line-{cols}-{line}")
}
/// The name of a group for the reader.
fn heading(by: GroupBy, key: &str, title: &str) -> String {
    let code = || key.parse::<i64>().unwrap_or_default();
    match by {
        GroupBy::Source if key.is_empty() => t("sources-local").into_owned(),
        _ if key.is_empty() => t("group-rest").into_owned(),
        GroupBy::State => ReadingState::from_code(code()).name().into_owned(),
        GroupBy::Publication => Publication::from_code(code()).name().into_owned(),
        GroupBy::Language => language_name(key),
        _ if title.is_empty() => key.to_owned(),
        _ => title.to_owned(),
    }
}
/// A heading that folds what is under it, and stays while its titles pass.
fn section_head(plan: &Plan, i: usize, height: f32) -> El {
    let c = p();
    let Some(section) = plan.sections.get(i) else {
        return el();
    };
    let key = section.key.clone();
    row()
        .key(format!("section-{i}"))
        .role("button")
        .label(format!("{}, {}", section.title, section.count))
        .expanded(!section.folded)
        .focusable(true)
        .w_full()
        .h(height)
        .gap(9.)
        .center_y()
        .fill(c.bg)
        .border_sides(
            [0., 0., 1., 0.],
            if section.folded {
                c.line
            } else {
                Color::TRANSPARENT
            },
        )
        .cursor(Cursor::Pointer)
        .child(
            icon(&icons::DOWN, 14.)
                .color(c.ink3)
                .icon_rotation(if section.folded {
                    -std::f32::consts::FRAC_PI_2
                } else {
                    0.
                }),
        )
        .child(
            label(section.title.clone(), display(18., 620.), c.ink)
                .truncate()
                .shrink(),
        )
        .child(label(
            number(section.count as f64),
            figures(14., 500.),
            c.ink3,
        ))
        .on_press(move |ui: &mut Ui| {
            let key = key.clone();
            ui.with::<LibraryScreen, _>(|s, _| {
                if !s.folded.remove(&key) {
                    s.folded.insert(key);
                }
                s.version += 1;
                s.cursor = None;
            });
        })
        .on_secondary_press(move |ui: &mut Ui, at, _| {
            let items = vec![
                overlay::Item::new("fold-all", t("groups-fold"), |ui, _| fold_all(ui, true)),
                overlay::Item::new("unfold-all", t("groups-unfold"), |ui, _| {
                    fold_all(ui, false)
                }),
                overlay::Item::new("choose-group", t("group-select"), move |ui, _| {
                    ui.with::<LibraryScreen, _>(|s, _| {
                        let plan = s.drawn();
                        let Some(section) = plan.sections.get(i) else {
                            return;
                        };
                        let Some(shelf) = &s.shelf else { return };
                        // Includes folded titles, but never titles hidden by the search.
                        let ids = s
                            .groups
                            .iter()
                            .find(|g| g.0 == section.key)
                            .into_iter()
                            .flat_map(|g| &g.2)
                            .filter(|i| {
                                s.found.len() == shelf.titles.len()
                                    || s.found.binary_search(i).is_ok()
                            })
                            .map(|i| shelf.titles[*i as usize].id);
                        s.selection.all(ids);
                        s.preview.close();
                    });
                })
                .glyph(&icons::SELECT),
            ];
            ui.overlays().context_menu(at.x, at.y, items);
        })
}
fn fold_all(ui: &mut Ui, shut: bool) {
    ui.with::<LibraryScreen, _>(|s, _| {
        s.folded = if shut {
            s.groups.iter().map(|g| g.0.clone()).collect()
        } else {
            HashSet::new()
        };
        s.version += 1;
        s.cursor = None;
    });
}

fn press(ui: &mut Ui, tx: &mut Tx, cell: usize) {
    ui.with::<LibraryScreen, _>(|s, ui| {
        let plan = s.drawn();
        s.cursor = Some(cell);
        s.preview.close();
        let Some(m) = s.title_at(&plan, cell) else {
            return;
        };
        let mods = tx.mods();
        if mods.shift {
            let order = s.ids(&plan);
            s.selection.extend(&order, cell, mods.cmd);
        } else if mods.cmd || s.selection.is_active() {
            let id = m.id;
            s.selection.toggle(id);
        } else {
            tiles::open(ui, m);
        }
    });
}
/// What follows the pointer while titles are dragged.
fn carried(ui: &Ui, id: MangaId, name: &str, n: usize) -> El {
    let c = p();
    let revision = ui
        .screen::<LibraryScreen>()
        .and_then(|s| s.shelf.as_ref()?.titles.iter().find(|m| m.id == id))
        .map_or(0, |m| m.cover_revision);
    let mut stack = el().size(84., 126.);
    if n > 1 {
        stack = stack.child(
            el().absolute(8., 6.)
                .size(76., 114.)
                .radius(3.)
                .fill(c.raised)
                .border(1., c.line_strong),
        );
    }
    stack = stack.child(cover(ui.covers.get(id, revision, 76.), name, 76., 114.));
    if n > 1 {
        stack = stack.child(badge(number(n as f64)).absolute(52., 100.));
    }
    stack
}

/// A page that could not load: what went wrong and a way to try again.
pub fn trouble(e: &Error, g: f32, retry: impl Fn(&mut Ui, &mut Tx) + 'static) -> El {
    el().w_full().grow(1.).h_full().px(g).child(empty(
        t("error-title"),
        sumiya_i18n::error(e),
        vec![button("retry", t("retry")).glyph(&icons::REFRESH).on(retry)],
        false,
    ))
}

/// Conditions the next library page starts with: a genre pressed on a title's page.
static PRESET: std::sync::Mutex<Filters> = std::sync::Mutex::new(Filters {
    picks: Vec::new(),
    every: false,
});
/// Open the library narrowed to one value.
pub fn show(ui: &mut Ui, tx: &Tx, pick: filters::Pick) {
    let filters = Filters {
        picks: vec![pick],
        every: false,
    };
    *PRESET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = filters.clone();
    if tx.mods().cmd {
        ui.open_tab(Route::Library, false);
    } else {
        ui.go(Route::Library);
    }
}

impl Screen for LibraryScreen {
    fn is_loaded(&self) -> bool {
        self.shelf.is_some() || self.failed.is_some() || self.filters_failed.is_some()
    }
    fn title(&self, _: &Ui) -> String {
        match &self.about {
            Some(c) => c.name.clone(),
            None if self.collection.is_some() => t("nav-collections").into_owned(),
            None => t("nav-library").into_owned(),
        }
    }

    fn view(&self, ui: &Ui, cx: &mut Cx<Ui>) -> El {
        let docked = self.panel.open && room() >= 900.;
        let g = gutter(4000.);
        let wide = room() - if docked { PANEL } else { 0. };
        let width = (wide - 2. * g).floor();
        let mut sheet = Sheet::new(self.title(ui), el())
            .max(4000.)
            .busy(self.busy && self.shelf.is_some());
        if self.shelf.is_some() {
            let shown = self.found.len();
            sheet = sheet.count(shown);
        }
        let carrying = cx
            .active_app_drag()
            .is_some_and(|d| d.payload().is::<Titles>());
        sheet = sheet.tools(self.tools(ui)).bar(self.controls(ui));
        let mut main = col().key("shelf-main").w(wide).h_full().min_h(0.);
        let chips = filters::chips(&self.filters);
        if !chips.is_empty() {
            main = main.child(under_heading(self.active(chips, g)));
        }
        main = main.child(self.body(ui, width, g));
        if self.selection.is_active() && !carrying {
            main = main.child(self.bulk(ui, wide));
        }
        if carrying {
            main = main.child(self.shore(wide));
        }
        let mut body = row()
            .key("shelf-body")
            .w_full()
            .grow(1.)
            .shrink()
            .min_h(0.)
            .child(main);
        if self.panel.open {
            let panel = self.panel.view(&self.filters, PANEL.min(room()), self.kept);
            body = body.child(if docked {
                panel
            } else {
                panel
                    .role("dialog")
                    .modal(true, |ui: &mut Ui| {
                        ui.with::<Self, _>(|s, _| s.panel.open = false);
                    })
                    .modal_scope("shelf-body")
                    .focus_return("filters-toggle")
                    .pin(None, Some(0.), Some(0.), Some(0.))
                    .shadow(0., 40., p().shadow)
                    .transition(from_side())
            });
        }
        sheet.body = body;
        if !self.panel.open || docked {
            self.preview.show(ui, self);
        }
        sheet.build()
    }

    fn event(&mut self, ui: &mut Ui, event: &Event) {
        match event {
            Event::Settings if self.collection.is_none() && self.order != Some(self.order(ui)) => {
                if self.order.is_some_and(|o| o.group != self.order(ui).group) {
                    self.folded.clear();
                }
                self.rewind = true;
                self.stale = true;
            }
            Event::Library | Event::Categories | Event::Collections => {
                if matches!(event, Event::Library) {
                    self.synopses.clear();
                }
                self.filters_stale = true;
                self.stale = true;
            }
            Event::Manga(ids) => self.changed(ids),
            Event::Chapters(id, _) => self.changed(std::slice::from_ref(id)),
            _ => {}
        }
    }

    fn takes_back(&self) -> bool {
        self.selection.is_active() || self.panel.open
    }

    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let find = matches!(e.key, Key::Command('f')) && !e.mods.shift;
        if find || (!tx.text_focused() && matches!(&e.key, Key::Text(s) if s == "/")) {
            tx.focus("shelf-search", true);
            tx.select_all_text("shelf-search");
            return true;
        }
        if tx.text_focused() {
            let here = tx.focused().is_some_and(|k| k.ends_with("shelf-search"));
            return match e.key {
                Key::Escape if here => {
                    if self.search.text.is_empty() {
                        tx.blur();
                    } else {
                        self.search = TextEdit::new("");
                        self.refilter();
                        self.rewind = true;
                        self.rewind(tx);
                    }
                    true
                }
                Key::Down if here && self.drawn().count() > 0 => {
                    self.go_to(tx, 0);
                    true
                }
                _ => false,
            };
        }
        match e.key {
            Key::Escape if self.selection.is_active() => self.selection.clear(),
            Key::Escape if self.panel.open => self.panel.open = false,
            Key::Command('a') => self.select_all(),
            Key::Command('+' | '=') => self.resize_covers(ui, 1.12),
            Key::Command('-') => self.resize_covers(ui, 1. / 1.12),
            // Anything else belongs to whatever has the focus.
            _ if tx.focused().is_none() => return self.keys(ui, e, tx),
            _ => return false,
        }
        true
    }

    fn tick(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        const REST: Duration = Duration::from_millis(350);
        if self.filters_stale {
            match REST.checked_sub(self.filters_last.elapsed()) {
                Some(wait) if !wait.is_zero() => tx.wake_after(wait),
                _ => self.load_filters(ui),
            }
        }
        if !self.dirty.is_empty() && !self.touching && !self.stale {
            self.touch(ui);
        }
        // During an update of the library changes come one after the other.
        if self.stale && !self.busy && (self.collection.is_none() || self.about.is_some()) {
            match REST.checked_sub(self.last.elapsed()) {
                Some(wait) if !wait.is_zero() => tx.wake_after(wait),
                _ => self.load(ui),
            }
        }
        false
    }
    fn shown(&mut self, _: &mut Ui) {
        // Reading moved titles about: ask again, quietly.
        self.filters_stale = true;
        self.stale = true;
    }
    fn hidden(&mut self, _: &mut Ui) {
        self.preview.close();
    }
}

impl LibraryScreen {
    /// Some titles changed: draw them as they are now, where they are.
    fn changed(&mut self, ids: &[MangaId]) {
        self.filters_stale = true;
        for id in ids {
            self.synopses.remove(id);
        }
        // With a filter on, a title may not belong here any more.
        if self.busy
            || self.stale
            || ids.len() + self.dirty.len() > 200
            || !self.filters.is_empty()
            || self.about.as_ref().is_some_and(|c| c.rule.is_some())
        {
            self.stale = true;
            self.dirty.clear();
            return;
        }
        self.dirty.extend(ids);
    }
    fn touch(&mut self, ui: &mut Ui) {
        let Some(shelf) = &self.shelf else { return };
        let ids: Vec<MangaId> = shelf
            .titles
            .iter()
            .filter(|m| self.dirty.contains(&m.id))
            .map(|m| m.id)
            .collect();
        self.dirty.clear();
        if ids.is_empty() {
            return;
        }
        self.touching = true;
        let asked = self.asked;
        let app = ui.app.clone();
        let page = self.ctx.page;
        let work = async move { app.shelf_updates(ids).await };
        ui.work(&self.ctx.scope, work, move |ui, found, _| {
            ui.with_page::<Self, _>(page, |s, ui| {
                s.touching = false;
                // Never let an older batch overwrite a new shelf.
                if asked == s.asked
                    && let (Ok(mut new), Some(shelf)) = (found, &mut s.shelf)
                {
                    let mut changed = false;
                    for i in 0..shelf.titles.len() {
                        let Some(update) = new.remove(&shelf.titles[i].id) else {
                            continue;
                        };
                        if shelf.titles[i].title != update.title.title {
                            s.names[i] = fold(&update.title.title);
                        }
                        changed |= shelf.replace(i, update);
                    }
                    if s.order(ui).group != GroupBy::None {
                        s.regroup(ui);
                    } else if changed && !s.search.text.trim().is_empty() {
                        s.refilter();
                    } else if ui.settings().library.view == LibraryView::Detailed {
                        s.version += 1;
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::testing::{book, until};

    #[test]
    fn a_phone_collection_tile_has_one_selection_target_and_actions_without_a_drag() {
        crate::test_window(Route::Settings(None), |root| {
            let app = root.state.app.clone();
            let title = book(&app, "Spring");
            let id = app.library().create_collection("Books", "", None).unwrap();
            app.library().add_to_collection(id, &[title]).unwrap();
            let mut window = rune::Runtime::new(
                Ui::new(app, Route::Collection(id), true),
                |ui: &Ui, cx| {
                    crate::theme::set(ui, cx, false);
                    on_phone([0.; 4], || {
                        let s = ui.screen::<LibraryScreen>().unwrap();
                        let shape = s.shape(ui, 380.);
                        let plan = s.plan(false, shape.cols);
                        col()
                            .w_full()
                            .h_full()
                            .child(s.cell(ui, &plan, 0, shape, LibraryView::Grid, &[]))
                            .child(s.bulk(ui, 412.))
                            .children(overlay::layers(ui, cx))
                    })
                },
                (412., 915.),
                rune::Env::new(true, 1.),
            );
            window.poll = Some(crate::poll);
            window
                .state
                .screen_mut::<LibraryScreen>()
                .unwrap()
                .selection
                .mode = true;
            let key = format!("title-{title}");
            until(&mut window, "collection tile", |w| w.find(&key).is_some());
            assert!(window.find_all_by_role("checkbox", &t("select")).is_empty());
            let tile = window
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(&key))
                .unwrap()
                .rect;
            let (x, y) = (tile[0] + tile[2] - 17., tile[1] + 17.);
            window.pointer_down(x, y);
            window.pointer_up(x, y);
            window.frame(0.);
            assert_eq!(
                window.state.screen::<LibraryScreen>().unwrap().chosen(),
                [title]
            );
            window.click("bulk-more");
            until(&mut window, "collection actions", |w| {
                w.find("title-uncollect").is_some()
            });
        });
    }

    #[test]
    fn two_drops_before_the_collection_reloads_keep_both_moves() {
        crate::test_window(Route::Library, |window| {
            let app = window.state.app.clone();
            let [a, b, c, d] = ["A", "B", "C", "D"].map(|name| book(&app, name));
            let id = app.library().create_collection("Books", "", None).unwrap();
            app.library().add_to_collection(id, &[a, b, c, d]).unwrap();
            window.state.replace(Route::Collection(id));
            let order = |ui: &Ui, expected: &[MangaId]| {
                ui.screen::<LibraryScreen>()
                    .and_then(|s| s.shelf.as_ref())
                    .is_some_and(|s| s.titles.iter().map(|m| m.id).eq(expected.iter().copied()))
            };
            until(window, "collection", |w| order(&w.state, &[a, b, c, d]));
            window.state.with::<LibraryScreen, _>(|s, ui| {
                s.move_before(ui, &[c], a);
                s.move_before(ui, &[d], c);
            });
            until(window, "both moves", |w| order(&w.state, &[d, c, a, b]));
        });
    }

    #[test]
    fn a_key_queued_before_the_shelf_shrank_cannot_select_another_title() {
        crate::test_window(Route::Library, |window| {
            let ui = &mut window.state;
            let first = book(&ui.app, "First");
            let last = book(&ui.app, "Last");
            let shelf = || {
                ui.app
                    .exec()
                    .block_on(ui.app.shelf(Default::default()))
                    .unwrap()
            };
            let both = shelf();
            ui.app.library().set_favorite(&[first], false).unwrap();
            let one = shelf();
            ui.with::<LibraryScreen, _>(|s, ui| {
                s.arrived(ui, both);
                s.plan(false, 2);
                s.arrived(ui, one);
                let mut tx = Tx::default();
                for key in [Key::End, Key::Text("Z".into())] {
                    let event = KeyEvent {
                        key,
                        mods: rune::Mods::SHIFT,
                    };
                    assert!(!s.keys(ui, &event, &mut tx));
                }
                assert!(s.selection.is_empty());
                let plan = s.plan(false, 2);
                assert_eq!(s.ids(&plan), [last]);
            })
            .unwrap();
        });
    }

    #[test]
    fn a_collection_can_be_retried_after_its_filters_could_not_be_read() {
        crate::test_window(Route::Settings(None), |window| {
            let app = window.state.app.clone();
            let id = app.library().create_collection("Books", "", None).unwrap();
            app.library().create_category("One").unwrap();
            let position = |value: &str| {
                app.database()
                    .write(|tx| {
                        tx.execute("UPDATE category SET position=?", [value])?;
                        Ok(())
                    })
                    .unwrap();
            };
            position("unknown");
            window.state.replace(Route::Collection(id));
            until(window, "retry", |w| w.find("retry").is_some());
            position("0");
            window.click("retry");
            until(window, "collection", |w| {
                w.state.screen::<LibraryScreen>().unwrap().shelf.is_some()
            });
            assert!(window.find("retry").is_none());
        });
    }

    #[test]
    fn categories_keep_the_readers_order_when_titles_arrive_first() {
        crate::test_window(Route::Library, |window| {
            let ui = &mut window.state;
            let id = book(&ui.app, "Rain");
            for name in ["Winter", "Autumn"] {
                ui.app.library().set_category(&[id], name, true).unwrap();
            }
            ui.change(|s| s.library.group = GroupBy::Category);
            let shelf = ui
                .app
                .exec()
                .block_on(ui.app.shelf(Default::default()))
                .unwrap();
            let shelves = ui.app.exec().block_on(ui.app.shelves()).unwrap();
            ui.with::<LibraryScreen, _>(|s, ui| {
                s.arrived(ui, shelf);
                assert_eq!(s.groups[0].0, "Autumn");
                s.shelves_arrived(ui, shelves);
                assert_eq!(s.groups[0].0, "Winter");
            })
            .unwrap();
        });
    }

    #[test]
    fn the_shelf_follows_an_order_and_grouping_chosen_elsewhere() {
        crate::test_window(Route::Settings(None), |window| {
            let app = window.state.app.clone();
            let a = book(&app, "Apple");
            let z = book(&app, "Zebra");
            app.library().set_category(&[a], "Fruit", true).unwrap();
            app.library().set_rating(&[a], Some(80)).unwrap();
            window.state.poll(&mut Tx::default());
            window.state.replace(Route::Library);
            let first = |ui: &Ui| {
                ui.screen::<LibraryScreen>()?
                    .shelf
                    .as_ref()?
                    .titles
                    .first()
                    .map(|m| m.id)
            };
            until(window, "ascending", |w| first(&w.state) == Some(a));
            app.change_settings(|s| s.library.descending = true);
            until(window, "descending", |w| first(&w.state) == Some(z));
            app.change_settings(|s| s.library.sort = SortKey::Rating);
            until(window, "by rating", |w| first(&w.state) == Some(a));
            app.change_settings(|s| s.library.group = GroupBy::Category);
            until(window, "grouped", |w| {
                w.state.screen::<LibraryScreen>().unwrap().groups.len() == 2
            });
        });
    }
}
