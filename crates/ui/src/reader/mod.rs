//! The reader.
//!
//! [`Reader`] is one open book: which chapters are here, what is on screen, what comes
//! next. [`stage`] turns that into pixels and [`camera`] moves over it; the engine of the
//! services makes the pages. A frame that only moves touches two numbers and rebuilds
//! nothing.
mod bars;
mod camera;
mod commands;
mod compare;
mod draw;
mod flow;
mod gesture;
mod guided;
mod input;
mod marks;
pub mod measure;
mod moves;
mod nav;
mod options;
mod overview;
mod pad;
mod spread;
mod stage;
#[cfg(test)]
mod tests;
mod text;
mod thumbs;

pub(crate) use bars::{cancel_clock, clock_changed};
pub use commands::COMMANDS;

use crate::{
    At, Reading, Route, Ui,
    screens::Ctx,
    state::{Desk, Screen},
    theme::{frame, touch},
};
use flow::Section;
use gesture::{Advance, Wheel};
use nav::{Jumps, Leaf, Sides, Spot};
use rune::{Cx, El, KeyEvent, Live, TextEdit, Tx};
use stage::{Keep, Room, Stage};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use sumiya_core::{
    AutoMode, Chapter, ChapterId, Ctl, Error, ErrorKind, Event, MangaId, Mode, Noise, PageId,
    PreferenceScope, Preferences, Priority, Profile, Provider, Separator, UpscaleSettings,
};
use sumiya_library::{Activity, Progress};
use sumiya_reader::layout::{Plan, Size, Unit};
use sumiya_renderer::{Kernel, PageTexture, Textures, resample_rows};
use sumiya_services::{
    App, OpenChapter,
    reading::{BAND, Engine, Enhanced, Movement, Neighbour, Pace, Situation, View, Want, plan},
};

/// Height of the reader's own band at the top.
pub const TOP: f32 = 46.;
/// The same, with what the system covers of it.
pub fn top() -> f32 {
    let f = frame();
    if f.landscape() {
        46. + f.safe[0]
    } else {
        touch(TOP, 52.) + f.safe[0]
    }
}
/// And of the one at the bottom. A phone has the slider on a line of its own.
pub fn dock() -> f32 {
    let f = frame();
    let height = if f.landscape() {
        0.
    } else if f.phone() {
        104.
    } else {
        touch(52., 60.)
    };
    height + f.safe[2]
}
/// How long a zoom or a new window size has to rest before pages are made for it.
const SETTLE: f64 = 0.12;
/// Pages this close to the one on screen are not let go once they are ready.
const KEPT: u32 = 2;
/// Heights of the cards of a strip, in points.
const CARD: f32 = 168.;
const LINE_CARD: f32 = 57.;
const END_CARD: f32 = 460.;

/// An open chapter.
struct Book {
    open: OpenChapter,
    /// The median is shared by layout, prefetch and previews until another size arrives.
    usual: OnceCell<Option<Size>>,
    /// Pages the reader asked to stand alone, to put facing pages back in step.
    alone: BTreeSet<u32>,
    plan: Plan,
    marks_stale: bool,
    sides_stale: bool,
    refreshing: bool,
}
impl Book {
    fn new(open: OpenChapter, prefs: &Preferences) -> Self {
        Self {
            plan: Plan::new(&open.shapes, prefs),
            open,
            usual: OnceCell::new(),
            alone: BTreeSet::new(),
            marks_stale: false,
            sides_stale: false,
            refreshing: false,
        }
    }
    fn replan(&mut self, prefs: &Preferences) -> bool {
        let plan = if self.alone.is_empty() || prefs.layout != Mode::Double {
            Plan::new(&self.open.shapes, prefs)
        } else {
            let mut shapes = self.open.shapes.clone();
            for &page in &self.alone {
                if let Some(shape) = shapes.get_mut(page as usize) {
                    shape.double = true;
                }
            }
            Plan::new(&shapes, prefs)
        };
        let changed = plan != self.plan;
        self.plan = plan;
        changed
    }
    fn size(&self, page: u32) -> Option<Size> {
        self.open.shapes.get(page as usize).and_then(|s| s.size)
    }
    fn pages(&self) -> u32 {
        self.open.pages
    }
    /// Pages already seen say how large the others probably are.
    fn usual(&self) -> Option<Size> {
        *self.usual.get_or_init(|| {
            let mut sizes: Vec<_> = self.open.shapes.iter().filter_map(|s| s.size).collect();
            let middle = sizes.len() / 2;
            (!sizes.is_empty()).then(|| {
                *sizes
                    .select_nth_unstable_by_key(middle, |s| {
                        u64::from(s.1) * 1000 / u64::from(s.0.max(1))
                    })
                    .1
            })
        })
    }
}

/// Where the reader asked to go. The present page stays until the new one is ready.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Goal {
    chapter: ChapterId,
    aim: Aim,
    since: f64,
    /// Turns made before the destination chapter's page plan arrived.
    turns: i16,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Aim {
    /// Where the chapter was left, or its beginning.
    Resume,
    First,
    /// The last page, seen from its end when the reader comes back into the chapter.
    Last {
        end: bool,
    },
    Page(u32),
    Spot {
        page: u32,
        offset: f32,
    },
    /// The page (or half) being turned to, independent of the current pairings.
    Unit {
        unit: Unit,
        end: bool,
    },
    End,
}

/// What the bars and the panels are doing.
#[derive(Default)]
struct Chrome {
    panel: Option<Panel>,
    /// The pointer is near the top or the bottom edge, and until when that counts.
    near: [bool; 2],
    linger: [f64; 2],
    /// The reader asked for the bars while they are hidden, or the other way round.
    shown: bool,
    /// The page under the pointer on the slider, and whether it is being dragged.
    slider: Option<(u32, bool)>,
    /// Full screen without anything but the page.
    present: bool,
    /// The bars were sent away by a click, until the next one.
    tucked: bool,
    /// When the pointer last moved, to hide it.
    moved: f64,
    cursor_off: bool,
    tab: options::Tab,
    facts: bars::Facts,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Panel {
    Options,
    Chapters,
    Pages,
}

/// The settings that affect the pixels of a cached enhancement, not when it runs.
#[derive(PartialEq)]
struct Recipe {
    profile: Profile,
    noise: Noise,
    provider: Provider,
    tile: u32,
    gray: Option<String>,
    color: Option<String>,
}
impl From<&UpscaleSettings> for Recipe {
    fn from(s: &UpscaleSettings) -> Self {
        Self {
            profile: s.profile,
            noise: s.noise,
            provider: s.provider,
            tile: s.tile,
            gray: s.gray_model.clone(),
            color: s.color_model.clone(),
        }
    }
}

/// Scratch space for a change of bands or pages. A scroll reuses it.
#[derive(Default)]
struct Requests {
    wants: Vec<Want>,
    visible: Vec<PageId>,
    shown: Vec<u32>,
    planned: Vec<(PageId, Priority)>,
}

/// A failed background request can be tried again while scrolling.
struct Backoff {
    after: f64,
    delay: f64,
}

pub struct Reader {
    ctx: Ctx,
    app: App,
    desk: Desk,
    engine: Engine<PageTexture>,
    books: HashMap<ChapterId, Book>,
    loading: HashMap<ChapterId, Ctl>,
    broken: HashMap<ChapterId, Error>,
    deferred: HashMap<ChapterId, Backoff>,
    /// The chapter on screen.
    chapter: ChapterId,
    leaf: Leaf,
    goal: Option<Goal>,
    prefs: Preferences,
    /// Where the preferences in use were saved.
    prefs_from: Option<PreferenceScope>,
    /// Where changes are saved.
    scope: PreferenceScope,
    stage: RefCell<Stage>,
    jumps: Jumps,
    movement: Movement,
    wheel: Wheel,
    chrome: Chrome,
    /// The whole list of chapters, once somebody wants to see it.
    list: Option<Vec<Chapter>>,
    list_stale: bool,
    listing: bool,
    thumbs: thumbs::Thumbs,
    advance: Option<Advance>,
    guided: guided::Guided,
    lens: input::Lens,
    compare: Option<compare::Compare>,
    text: text::Layer,
    /// Tests bring an engine that needs no graphics card.
    own_engine: bool,
    /// What enhanced pages were made with.
    recipe: Recipe,
    pad: pad::Pad,
    /// Pages the reader asked to enhance, or not to.
    asked: HashMap<PageId, bool>,
    /// Show pages as they came although a better version is here.
    original: bool,
    hand: input::Hand,
    /// The page number being typed.
    go_field: Option<TextEdit>,
    /// Size and power of the lens, as last drawn.
    glass: Cell<(f32, f32)>,
    /// The last colour found along the edges of a page.
    edge: Cell<Option<u32>>,
    /// Other editions of the same work: which, and what to call them.
    editions: Vec<(MangaId, String)>,
    /// Pages chosen in the overview, in the order they were.
    picked: Vec<u32>,
    /// What is left of the time of this page, 1 to 0.
    advance_left: Live<f32>,
    /// Bars are hidden by the settings.
    away: bool,
    /// The page that leaves while another comes in.
    turn: Option<moves::Turn>,

    /// Seconds, on the clock of the window.
    clock: f64,
    moving: bool,
    /// When the present size on screen may be made exact.
    settle: Option<f64>,
    version: u64,
    drawn: Vec<u64>,
    wanted: Vec<Want>,
    requests: Requests,
    bands: Vec<(PageId, u32, u32)>,
    stale: bool,
    told: Option<(ChapterId, u32, u32)>,
    noted: Option<Spot>,
    touched: f64,
    /// When the technical figures were last drawn.
    gauged: f64,
    focused: bool,
    /// Another page is on show, or none.
    closed: bool,
    /// The chapter the rest of the application knows about: its marks and its colour are
    /// here, and Discord shows it.
    announced: Option<ChapterId>,
    /// Colour of the cover, for the accent that follows it.
    tint: Option<u32>,
    /// The window was full screen when it was last drawn.
    full: Cell<bool>,
    laid_for: Cell<Room>,
    /// The window the last tick knew about.
    room: Room,
}

pub fn open(ui: &mut Ui, reading: Reading, ctx: Ctx) -> Reader {
    let desk = ui.desk();
    let bell = desk.clone();
    let textures = Textures::new(Arc::new(move || bell.wake()));
    let bell = desk.clone();
    let engine = ui.app.page_engine(
        |picture, w, h, rows| {
            let kernel = Kernel::for_ratio(w as f32 / picture.width() as f32);
            resample_rows(picture, w, h, rows, kernel)
        },
        move |picture| textures.load(picture),
        move || bell.wake(),
    );
    let mut reader = Reader {
        app: ui.app.clone(),
        engine,
        thumbs: thumbs::Thumbs::new(&ui.app, &desk, &ctx.scope),
        desk,
        books: HashMap::new(),
        loading: HashMap::new(),
        broken: HashMap::new(),
        deferred: HashMap::new(),
        chapter: reading.chapter,
        leaf: Leaf::Unit(0),
        goal: Some(Goal {
            chapter: reading.chapter,
            aim: match reading.at {
                At::Resume => Aim::Resume,
                At::Page(page) => Aim::Page(page),
                At::End => Aim::Last { end: false },
            },
            since: 0.,
            turns: 0,
        }),
        prefs: Preferences::default(),
        prefs_from: None,
        scope: PreferenceScope::Global,
        stage: RefCell::default(),
        jumps: Jumps::default(),
        movement: Movement::default(),
        wheel: Wheel::default(),
        chrome: Chrome::default(),
        list: None,
        list_stale: false,
        listing: false,
        advance: None,
        guided: guided::Guided::default(),
        lens: input::Lens::default(),
        compare: None,
        text: text::Layer::default(),
        own_engine: false,
        recipe: Recipe::from(&ui.settings().upscaling),
        pad: pad::Pad::default(),
        asked: HashMap::new(),
        original: false,
        hand: input::Hand::default(),
        go_field: None,
        glass: Cell::new((260., 2.5)),
        edge: Cell::new(None),
        editions: Vec::new(),
        picked: Vec::new(),
        advance_left: Live::new(1.),
        away: false,
        turn: None,
        clock: 0.,
        moving: false,
        settle: None,
        version: 0,
        drawn: Vec::new(),
        wanted: Vec::new(),
        requests: Requests::default(),
        bands: Vec::new(),
        stale: true,
        told: None,
        noted: None,
        touched: 0.,
        gauged: 0.,
        focused: true,
        closed: false,
        announced: None,
        tint: None,
        full: Cell::new(false),
        laid_for: Cell::new(Room::default()),
        room: Room::default(),
        ctx,
    };
    reader.fetch(ui, reading.chapter, Priority::Visible);
    reader
}

/// Run something on the reader on show.
fn act(ui: &mut Ui, f: impl FnOnce(&mut Reader, &mut Ui)) {
    ui.with::<Reader, _>(f);
}
fn showing(ui: &Ui) -> Option<&Reader> {
    ui.screen::<Reader>()
}

// ── Chapters ─────────────────────────────────────────────────────────────────────────
impl Reader {
    fn book(&self) -> Option<&Book> {
        self.books.get(&self.chapter)
    }
    fn is_strip(&self) -> bool {
        self.prefs.layout == Mode::Strip
    }
    /// A copy of the tab or a return on Android opens the chapter now on screen.
    fn show_chapter(&mut self, ui: &mut Ui, chapter: ChapterId) {
        if self.chapter != chapter {
            self.chapter = chapter;
            ui.reroute(
                self.ctx.page,
                Route::Read(Reading {
                    chapter,
                    at: At::Resume,
                }),
            );
        }
    }
    fn can_prefetch(&self, id: ChapterId) -> bool {
        if let Some(retry) = self.deferred.get(&id) {
            return self.clock >= retry.after && !self.app.is_offline();
        }
        let Some(book) = self.book() else { return true };
        book.open.manga.source.is_local()
            || [&book.open.next, &book.open.previous]
                .into_iter()
                .flatten()
                .any(|c| c.id == id && c.offline)
            || !self.app.is_offline()
    }
    /// Get a chapter ready, or hurry a request already on its way.
    fn fetch(&mut self, ui: &Ui, id: ChapterId, priority: Priority) {
        if self.books.contains_key(&id) || self.broken.contains_key(&id) {
            return;
        }
        if let Some(ctl) = self.loading.get(&id) {
            ctl.urgency.raise(priority);
            return;
        }
        if priority != Priority::Visible && !self.can_prefetch(id) {
            return;
        }
        let app = self.app.clone();
        let ctl = Ctl::new(priority).cancel_with(self.ctx.scope.child_token());
        self.loading.insert(id, ctl.clone());
        let cancel = ctl.cancel.clone();
        let page = self.ctx.page;
        ui.work(
            &self.ctx.scope,
            async move { app.open_chapter(id, &ctl).await },
            move |ui, result, tx| {
                // A reply already in the window queue must not replace a later request.
                if !cancel.is_cancelled() {
                    ui.with_page::<Self, _>(page, |r, ui| r.opened(ui, tx, id, result));
                }
            },
        );
    }
    fn opened(
        &mut self,
        ui: &mut Ui,
        tx: &mut Tx,
        id: ChapterId,
        result: sumiya_core::Result<OpenChapter>,
    ) {
        self.loading.remove(&id);
        let open = match result {
            Ok(open) => open,
            Err(e) => {
                if !e.is_cancelled() {
                    tracing::warn!(chapter = id.get(), "opening: {e:#}");
                    if e.kind() == ErrorKind::Challenge
                        && self.goal.is_some_and(|g| g.chapter == id)
                    {
                        ui.report(&e);
                    }
                    if id != self.chapter
                        && self.goal.is_none_or(|g| g.chapter != id)
                        && e.kind().is_transient()
                    {
                        let delay = self
                            .deferred
                            .get(&id)
                            .map_or(5., |r| (r.delay * 2.).min(300.));
                        self.deferred.insert(
                            id,
                            Backoff {
                                after: self.clock.max(tx.clock()) + delay,
                                delay,
                            },
                        );
                    } else {
                        self.deferred.remove(&id);
                        self.broken.insert(id, e);
                    }
                }
                self.stale = true;
                return;
            }
        };
        self.deferred.remove(&id);
        if self.chapter == id {
            self.swap_preferences(open.preferences.clone());
            self.prefs_from = open.preferences_from;
            self.scope = self
                .prefs_from
                .unwrap_or(PreferenceScope::Manga(open.manga.id));
        }
        let pages = open.pages;
        let book = Book::new(open, &self.prefs);
        // Sizes that nobody has looked at yet: the layout is better with all of them.
        if book.open.shapes.iter().any(|s| s.size.is_none()) {
            self.measure(ui, id, pages);
        }
        self.books.insert(id, book);
        self.stale = true;
        if self.is_strip() && self.stage.get_mut().is_strip() {
            self.lay(None);
        }
        self.arrive(ui, tx);
    }
    fn measure(&self, ui: &Ui, id: ChapterId, pages: u32) {
        let app = self.app.clone();
        let ctl = Ctl::new(Priority::Prefetch).cancel_with(self.ctx.scope.child_token());
        let page = self.ctx.page;
        ui.work(
            &self.ctx.scope,
            async move { app.measure_chapter(id, pages, &ctl).await },
            move |ui, shapes, _| {
                let Ok(shapes) = shapes else { return };
                ui.with_page::<Self, _>(page, |r, _| {
                    let sizes: Vec<_> = (0..)
                        .zip(shapes)
                        .filter_map(|(i, s)| s.size.map(|size| (PageId::new(id, i), size)))
                        .collect();
                    // With the margins off only the pages themselves know their size.
                    r.learn(sizes, false);
                });
            },
        );
    }
    /// Sizes of pages became known. True when the visible layout changed.
    fn learn(&mut self, mut sizes: Vec<(PageId, Size)>, sure: bool) -> bool {
        let mut touched = HashSet::new();
        sizes.retain(|&(page, size)| {
            let Some(book) = self.books.get_mut(&page.chapter) else {
                return false;
            };
            let Some(shape) = book.open.shapes.get_mut(page.index as usize) else {
                return false;
            };
            if shape.size == Some(size) || (!sure && shape.size.is_some()) {
                return false;
            }
            shape.size = Some(size);
            book.usual.take();
            touched.insert(page.chapter);
            true
        });
        if sizes.is_empty() {
            return false;
        }
        self.stale = true;
        if self.is_strip() {
            // Strip units are always single pages: sizes only affect their heights.
            let stage = self.stage.get_mut();
            if !stage.learn(&sizes) {
                return false;
            }
            let changed = stage.look();
            stage.publish();
            return changed;
        }
        let mut changed = false;
        for chapter in touched {
            let mine = chapter == self.chapter;
            let mut arrange = mine
                && self
                    .stage
                    .get_mut()
                    .sheet
                    .pages
                    .iter()
                    .any(|p| sizes.iter().any(|(page, _)| p.page == *page));
            let Some(book) = self.books.get_mut(&chapter) else {
                continue;
            };
            let unit = match self.leaf {
                Leaf::Unit(u) if mine => book.plan.get(u),
                _ => None,
            };
            if (self.prefs.layout == Mode::Double || self.prefs.split)
                && book.replan(&self.prefs)
                && let Some(unit) = unit
            {
                let index = book.plan.find(unit);
                self.leaf = Leaf::Unit(index);
                arrange |= book.plan.get(index) != Some(unit);
            }
            // Learning the next page must not stop motion on this one.
            if arrange && self.goal.is_none_or(|g| g.chapter != chapter) {
                self.lay(Some(Keep::Place));
                changed = true;
            }
        }
        changed
    }
    fn sides(&self) -> Sides {
        let Some(book) = self.book() else {
            return Sides::default();
        };
        Sides {
            next: book.open.next.as_ref().map(|c| c.id),
            previous: book.open.previous.as_ref().map(|c| c.id),
            continuous: self.prefs.continuous,
        }
    }
    /// The first page of the plan that is on screen, and the last.
    fn pages_on_screen(&self) -> Option<(u32, u32)> {
        if self.is_strip() {
            let stage = self.stage.borrow();
            let mut mine = stage
                .sheet
                .pages
                .iter()
                .filter(|p| p.page.chapter == self.chapter && stage.is_seen(p))
                .map(|p| p.page.index);
            let first = mine.next()?;
            return Some((first, mine.last().unwrap_or(first)));
        }
        let unit = self.unit()?;
        Some((unit.first(), unit.last()))
    }
    fn unit(&self) -> Option<Unit> {
        let book = self.book()?;
        match self.leaf {
            Leaf::Unit(u) => book.plan.get(u),
            Leaf::End => None,
        }
    }

    /// Where the reader is, to save it or to come back to it.
    fn spot(&self) -> Option<Spot> {
        let book = self.book()?;
        let last = book.pages().checked_sub(1)?;
        let stage = self.stage.borrow();
        if let Some(flow) = &stage.flow {
            let (_, end) = flow.span(self.chapter)?;
            let bottom = stage.camera.sheet_point([0., stage.room.area[1]])[1];
            if bottom >= end - 2. {
                // The end is in sight: the chapter has been read, however short its last page.
                return Some(Spot {
                    chapter: self.chapter,
                    page: last,
                    offset: 1.,
                });
            }
            let (page, offset) = flow.page_at(stage.line())?;
            return Some(Spot {
                chapter: page.chapter,
                page: page.index,
                offset,
            });
        }
        let Some(unit) = self.unit() else {
            return Some(Spot {
                chapter: self.chapter,
                page: last,
                offset: 1.,
            });
        };
        let height = stage.sheet.size[1] * stage.camera.scale();
        let down = if stage.camera.overflows(1) {
            stage.camera.at()[1] / height
        } else {
            0.
        };
        Some(Spot {
            chapter: self.chapter,
            page: unit.last(),
            offset: spread::offset(unit, down),
        })
    }
}

// ── Layout ───────────────────────────────────────────────────────────────────────────
impl Reader {
    /// Lay out what is on screen again.
    fn lay(&mut self, keep: Option<Keep>) {
        let mut stage = self.stage.borrow_mut();
        self.lay_on(&mut stage, keep.unwrap_or(Keep::Place));
        drop(stage);
        self.stale = true;
    }
    fn lay_on(&self, stage: &mut Stage, keep: Keep) {
        if stage.room.area[0] <= 1. {
            return;
        }
        if self.is_strip() {
            self.lay_strip(stage);
            return;
        }
        let Some(book) = self.book() else { return };
        let spread = match self.unit() {
            Some(unit) => {
                let usual = book.usual();
                spread::compose(
                    self.chapter,
                    unit,
                    |page| book.size(page).or(usual),
                    self.frame(stage, stage.camera.zoom()),
                )
            }
            None => spread::Spread {
                size: stage.room.area,
                pages: Vec::new(),
            },
        };
        stage.lay_spread(spread, keep, self.prefs.rtl);
    }
    fn frame(&self, stage: &Stage, zoom: f64) -> spread::Frame {
        spread::Frame {
            view: stage.room.area,
            fit: self.prefs.fit,
            zoom,
            rtl: self.prefs.rtl,
            gap: (f64::from(self.prefs.gap) * stage.room.scale).round(),
        }
    }
    /// The chapters that make up the strip now: the one on screen and, when chapters run
    /// on, those beside it that are here.
    fn sections(&self) -> Vec<Section> {
        let mut chain = vec![self.chapter];
        if self.prefs.continuous {
            let beside = |id: ChapterId, next: bool| {
                let open = &self.books.get(&id)?.open;
                let other = if next { &open.next } else { &open.previous };
                other
                    .as_ref()
                    .map(|c| c.id)
                    .filter(|id| self.books.contains_key(id))
            };
            for next in [true, false] {
                let mut at = self.chapter;
                // One more forward than back: that is where the reader is going.
                for _ in 0..if next { 2 } else { 1 } {
                    let Some(other) = beside(at, next).filter(|c| !chain.contains(c)) else {
                        break;
                    };
                    if next {
                        chain.push(other)
                    } else {
                        chain.insert(0, other)
                    }
                    at = other;
                }
            }
        }
        chain
            .into_iter()
            .filter_map(|id| {
                let book = self.books.get(&id)?;
                (book.pages() > 0).then(|| Section {
                    chapter: id,
                    sizes: book.open.shapes.iter().map(|s| s.size).collect(),
                })
            })
            .collect()
    }
    fn lay_strip(&self, stage: &mut Stage) {
        let sections = self.sections();
        if sections.is_empty() {
            return;
        }
        let between = match self.prefs.separator {
            Separator::Card => CARD,
            Separator::Line => LINE_CARD,
            Separator::None => 0.,
        };
        let original = self.book().and_then(Book::usual).map(|s| s.0);
        let measures = stage.measures(
            &self.prefs,
            stage.column(&self.prefs, original),
            between,
            END_CARD,
        );
        stage.lay_flow(sections, measures, None);
    }
    /// The window changed: lay everything out for it before it is drawn.
    fn fit_window(&self, room: Room) {
        if self.laid_for.get() == room {
            return;
        }
        let mut stage = self.stage.borrow_mut();
        let first = stage.room == Room::default();
        stage.room = room;
        self.laid_for.set(room);
        let keep = if first { Keep::Start } else { Keep::Place };
        self.lay_on(&mut stage, keep);
        self.reframe(&mut stage);
        // What was asked of the engine depends on the window; the next tick sees to it.
        self.desk.wake();
    }
}

// ── Asking for pages ─────────────────────────────────────────────────────────────────
impl Reader {
    /// The size a page will have when its turn comes.
    fn target_of(&self, stage: &Stage, page: PageId) -> Option<(u32, u32)> {
        // Keep neighbours, too, at one size throughout a pinch or window resize.
        if self.settle.is_some()
            && let Some(want) = self
                .wanted
                .iter()
                .find(|w| w.page == page && w.target.is_some())
        {
            return want.target;
        }
        let book = self.books.get(&page.chapter)?;
        let size = book.size(page.index)?;
        if let Some(flow) = &stage.flow {
            let width = flow.measures().width;
            let height = (width * f64::from(size.1) / f64::from(size.0.max(1)))
                .round()
                .max(1.);
            return Some((width as u32, height as u32));
        }
        let unit = book.plan.get(book.plan.unit_of(page.index))?;
        let usual = book.usual();
        let zoom = if self.prefs.guided {
            1.
        } else {
            self.hand.peek.unwrap_or_else(|| stage.camera.zoom())
        };
        let spread = spread::compose(
            page.chapter,
            unit,
            |p| book.size(p).or(usual),
            self.frame(stage, zoom),
        );
        spread
            .pages
            .iter()
            .find(|p| p.page == page)
            .map(|p| p.target())
    }
    /// By how much to enlarge a page before it is shown at `target`.
    fn factor(&self, ui: &Ui, page: PageId, target: Option<(u32, u32)>) -> Option<u8> {
        if !self.engine.enhances() {
            return None;
        }
        let settings = &ui.settings().upscaling;
        let size = self.books.get(&page.chapter)?.size(page.index)?;
        let ratio = target.map_or(1., |t| f64::from(t.0) / f64::from(size.0.max(1)));
        let wanted = match self.asked.get(&page) {
            Some(asked) => *asked,
            // A hot card cannot run, but a prepared page may be on disk.
            None if !ui.app.may_enhance() && !ui.app.graphics_hot() => false,
            None => match settings.mode {
                AutoMode::Off => false,
                AutoMode::Needed => ratio > 1.001,
                AutoMode::Always => true,
            },
        };
        wanted.then_some(match settings.factor {
            f @ (2 | 4) => f,
            _ if ratio > 2. => 4,
            _ => 2,
        })
    }
    /// Everything worth having now, the most urgent first.
    fn wants(&self, ui: &Ui, requests: &mut Requests) {
        let Requests {
            wants: out,
            visible,
            shown,
            planned,
        } = requests;
        out.clear();
        visible.clear();
        let mut add = |want: Want| {
            if !out.iter().any(|w| w.page == want.page) {
                out.push(want);
            }
        };
        let trim = self.prefs.style.crop;
        let stage = self.stage.borrow();
        let resting = self.settle.is_none();
        // While the size changes the whole picture is scaled; it is also what the lens
        // and the panels look at.
        let full = !resting || self.lens.on || self.hand.peeking() || self.compare.is_some();
        if let Some(compare) = &self.compare {
            for want in compare.wants(&stage.room, trim) {
                let factor = if want.factor.is_some() {
                    self.factor(ui, want.page, want.target)
                } else {
                    None
                };
                add(Want { factor, ..want });
            }
        }
        let goal = self.goal_pages();
        for &page in &goal {
            let target = self.target_of(&stage, page);
            add(Want {
                page,
                priority: Priority::Visible,
                trim,
                target,
                rows: self.goal_rows(&stage, page, target),
                full: false,
                factor: self.factor(ui, page, target),
            });
        }
        for p in &stage.sheet.pages {
            let seen = stage.is_seen(p);
            if seen {
                visible.push(p.page);
            }
            let target = if resting {
                Some(p.target())
            } else {
                // Keep what was asked for: a new size on every step would be thrown away.
                self.wanted
                    .iter()
                    .find(|w| w.page == p.page)
                    .and_then(|w| w.target)
                    .or(Some(p.target()))
            };
            let known = self
                .books
                .get(&p.page.chapter)
                .is_some_and(|b| b.size(p.page.index).is_some());
            let (from, to) = stage.rows(p, 1.);
            add(Want {
                page: p.page,
                priority: if seen {
                    Priority::Visible
                } else {
                    Priority::Adjacent
                },
                trim,
                target: target.filter(|_| known),
                rows: Some((from / BAND * BAND, to.div_ceil(BAND) * BAND)),
                full: full && seen,
                factor: self.factor(ui, p.page, target),
            });
        }
        let ahead = usize::from(ui.settings().upscaling.ahead);
        let around = if goal.is_empty() {
            visible.as_slice()
        } else {
            &goal
        };
        self.plan(ui, &stage, around, shown, planned);
        let chapter = around.first().map_or(self.chapter, |p| p.chapter);
        let previous = self
            .books
            .get(&chapter)
            .and_then(|b| b.open.previous.as_ref())
            .map(|c| c.id);
        for (n, &(page, priority)) in planned.iter().enumerate() {
            if priority == Priority::Visible && !around.is_empty() {
                continue;
            }
            if out.iter().any(|want| want.page == page) {
                continue;
            }
            let target = self.target_of(&stage, page);
            // A tall page is entered from the side the reader comes from.
            let rows = target.map(|(_, h)| {
                let span = (stage.room.area[1] * 1.5) as u32;
                let behind = Some(page.chapter) == previous
                    || (page.chapter == chapter && shown.first().is_some_and(|&i| page.index < i));
                if behind {
                    (h.saturating_sub(span), h)
                } else {
                    (0, span)
                }
            });
            out.push(Want {
                page,
                priority,
                trim,
                target,
                rows,
                full: false,
                factor: if n <= ahead + visible.len() {
                    self.factor(ui, page, target)
                } else {
                    None
                },
            });
        }
        // What was just looked at stays ready for a while: turning back must not wait,
        // however fast the pages go by.
        let near = |page: PageId| {
            visible
                .iter()
                .any(|v| v.chapter == page.chapter && v.index.abs_diff(page.index) <= KEPT)
        };
        for old in &self.wanted {
            if near(old.page)
                && old.trim == trim
                && old.target.is_some()
                && !out.iter().any(|w| w.page == old.page)
                && old.target == self.target_of(&stage, old.page)
                && self.is_ready(old.page)
            {
                out.push(Want {
                    priority: Priority::Prefetch,
                    full: false,
                    ..*old
                });
            }
        }
        out.sort_by_key(|w| w.priority);
    }
    fn plan(
        &self,
        ui: &Ui,
        stage: &Stage,
        around: &[PageId],
        shown: &mut Vec<u32>,
        planned: &mut Vec<(PageId, Priority)>,
    ) {
        planned.clear();
        shown.clear();
        let chapter = around.first().map_or(self.chapter, |p| p.chapter);
        let Some(book) = self.books.get(&chapter) else {
            return;
        };
        shown.extend(
            around
                .iter()
                .filter(|p| p.chapter == chapter)
                .map(|p| p.index),
        );
        if shown.is_empty() {
            let Some(last) = book.pages().checked_sub(1) else {
                return;
            };
            shown.push(last);
        }
        shown.sort_unstable();
        let neighbour = |chapter: &Option<Chapter>| -> Neighbour {
            let chapter = chapter.as_ref()?;
            // A speculative page must not bypass the chapter's backoff.
            if self.deferred.contains_key(&chapter.id) || !self.can_prefetch(chapter.id) {
                return None;
            }
            let pages = self
                .books
                .get(&chapter.id)
                .map(Book::pages)
                .or(chapter.pages);
            Some((chapter.id, pages))
        };
        let budgets = self.app.budgets();
        let usual = book.usual().unwrap_or(spread::USUAL);
        let picture = u64::from(usual.0) * u64::from(usual.1) * 4;
        let area = (stage.room.area[0] * stage.room.area[1]) as u64;
        // A page on screen with its smaller levels, and never more than a few bands of a
        // long one.
        let texture = (area * 4 * 4 / 3).max(1);
        let capacity = (budgets.ram / picture.max(1))
            .min(budgets.textures / texture)
            .clamp(2, 400);
        plan(
            &Situation {
                chapter,
                pages: book.pages(),
                visible: shown,
                next: neighbour(&book.open.next),
                previous: neighbour(&book.open.previous),
                pace: if ui.settings().power.always_save {
                    Pace::Searching
                } else {
                    self.movement.pace(self.clock)
                },
                forward: self.movement.forward(),
                preload: u32::from(self.prefs.preload),
                cost: self.engine.cost(),
                capacity: capacity as u32,
            },
            planned,
        );
    }
    #[cfg(target_os = "android")]
    pub(crate) fn resume_pages(&self) {
        self.engine.resume_loading();
    }

    /// Tell the engine what is wanted, when that has changed.
    fn ask(&mut self, ui: &Ui) {
        self.stale = false;
        let mut requests = std::mem::take(&mut self.requests);
        self.wants(ui, &mut requests);
        if requests.wants != self.wanted {
            self.engine.want(&requests.wants);
            std::mem::swap(&mut self.wanted, &mut requests.wants);
            self.version = self.version.wrapping_sub(1);
        }
        self.requests = requests;
        self.read_text(ui);
    }
    /// Settings changed, or a part was installed: pages may look different now.
    fn follow_settings(&mut self, ui: &Ui) {
        self.stale = true;
        if !self.own_engine {
            self.engine.set_enhancer(ui.app.enhancer());
        }
        let recipe = Recipe::from(&ui.settings().upscaling);
        if self.recipe != recipe {
            self.engine.forget_better();
            self.lens.made.clear();
            if let Some(compare) = &mut self.compare {
                compare.made.clear();
            }
            self.wanted.clear();
            self.recipe = recipe;
        }
        self.chrome.facts.refresh();
    }
}

// ── What is there to draw ────────────────────────────────────────────────────────────
impl Reader {
    fn view_of(&self, page: PageId) -> Option<View<PageTexture>> {
        self.engine.view(page)
    }
    /// Whether a page has something to show in its place, or a reason not to.
    fn is_ready(&self, page: PageId) -> bool {
        self.engine.ready(page, None, None)
    }
    /// A number that changes whenever a page would be drawn differently.
    fn look_of(&self, page: PageId) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        page.hash(&mut h);
        if let Some(v) = self.view_of(page) {
            v.size.hash(&mut h);
            v.failed.is_some().hash(&mut h);
            for layers in [&v.plain, &v.better] {
                layers.full.hash(&mut h);
                if let Some(f) = &layers.fitted {
                    f.size.hash(&mut h);
                    for band in &f.bands {
                        band.from.hash(&mut h);
                        band.image.hash(&mut h);
                    }
                }
            }
            match &v.enhanced {
                Enhanced::None => 0u32.hash(&mut h),
                Enhanced::Working(done) => (1 + (done * 20.) as u32).hash(&mut h),
                Enhanced::Ready(f) => (100 + u32::from(*f)).hash(&mut h),
                Enhanced::Failed(_) => 200u32.hash(&mut h),
            }
        }
        h.finish()
    }
}

// ── Time ─────────────────────────────────────────────────────────────────────────────
impl Reader {
    /// Something on screen is moving, or is about to.
    fn wake(&mut self, tx: &mut Tx) {
        tx.request_poll();
    }
    /// Remember where the reader is, and say so to whoever keeps count. A page that is
    /// not on show any more has nothing to say: the place may have been changed since.
    fn note(&mut self) {
        if !self.closed {
            self.write_place();
        }
    }
    fn write_place(&mut self) {
        let Some(book) = self.book() else { return };
        let (manga, pages) = (book.open.manga.id, book.pages());
        if let Some(spot) = self.spot()
            && self.noted != Some(spot)
        {
            self.noted = Some(spot);
            self.remember(spot);
        }
        if let Some((first, last)) = self.pages_on_screen()
            && self.told != Some((self.chapter, first, last))
        {
            self.told = Some((self.chapter, first, last));
            self.app.library().track(
                self.ctx.page,
                Activity::View {
                    manga,
                    chapter: self.chapter,
                    pages: first..=last,
                    count: pages,
                },
            );
        }
    }
    /// A neighbour can be opened again without asking the library for it.
    fn remember(&mut self, spot: Spot) {
        let Some(book) = self.books.get_mut(&spot.chapter) else {
            return;
        };
        let pages = book.pages();
        if self.app.settings().privacy.incognito {
            return;
        }
        let saved = &mut book.open.chapter;
        saved.progress = spot.page + 1;
        saved.offset = spot.offset;
        saved.finished |= saved.progress == pages;
        self.app.library().progress(Progress {
            chapter: spot.chapter,
            page: spot.page,
            offset: spot.offset,
            pages,
        });
    }
    /// The reader did something: they are still there.
    fn touch(&mut self) {
        if self.clock - self.touched > 2. {
            self.touched = self.clock;
            self.app.library().track(self.ctx.page, Activity::Input);
        }
    }
    /// The strip moved: the chapter on screen may be another one, and chapters further on
    /// may be needed. Returns whether something has to be drawn anew.
    fn follow_strip(&mut self, ui: &mut Ui) -> bool {
        let (at, first, height) = {
            let stage = self.stage.get_mut();
            let Some(flow) = &stage.flow else {
                return false;
            };
            (
                flow.page_at(stage.line()),
                stage.camera.at()[1],
                stage.room.area[1],
            )
        };
        let mut dirty = false;
        if let Some((page, offset)) = at {
            let unit = Leaf::Unit(page.index);
            if page.chapter != self.chapter {
                let mut from = self.chapter;
                while let Some(next) = self
                    .stage
                    .get_mut()
                    .flow
                    .as_ref()
                    .and_then(|f| f.next_towards(from, page.chapter))
                {
                    self.finish_chapter(from);
                    from = next;
                }
                self.show_chapter(ui, page.chapter);
                self.adopt_preferences();
                self.entered(ui);
                self.leaf = unit;
                if self.is_strip() {
                    self.lay(None);
                } else {
                    self.place(
                        Some(Spot {
                            chapter: page.chapter,
                            page: page.index,
                            offset,
                        }),
                        true,
                    );
                    self.guided_landed(true);
                }
                dirty = true;
            } else if self.leaf != unit {
                if let Leaf::Unit(old) = self.leaf {
                    self.movement
                        .turned(self.clock, i64::from(old), i64::from(page.index));
                }
                self.leaf = unit;
                self.stale = true;
                dirty = true;
            }
        }
        if self.prefs.continuous {
            let sides = self.sides();
            let stage = self.stage.get_mut();
            let Some(flow) = &stage.flow else {
                return dirty;
            };
            let span = flow.span(self.chapter);
            let left = span.map_or(0., |(_, end)| end - first / stage.camera.scale() - height);
            let above = span.map_or(0., |(top, _)| first / stage.camera.scale() - top);
            if (left < height * 6. || self.leaf_near_end())
                && let Some(next) = sides.next
            {
                self.fetch(ui, next, Priority::Adjacent);
            }
            if above < height * 3.
                && let Some(previous) = sides.previous
            {
                self.fetch(ui, previous, Priority::Prefetch);
            }
        }
        dirty
    }
    fn leaf_near_end(&self) -> bool {
        let Some(book) = self.book() else {
            return false;
        };
        match self.leaf {
            Leaf::Unit(u) => u + u32::from(self.prefs.preload).max(3) >= book.plan.len(),
            Leaf::End => true,
        }
    }
    /// The chapter on screen changed.
    fn entered(&mut self, ui: &mut Ui) {
        if self.closed {
            return;
        }
        let Some(book) = self.book() else { return };
        let names = (
            book.open.manga.title.clone(),
            book.open.chapter.title.clone(),
        );
        self.announced = Some(self.chapter);
        self.app.reading_now(self.ctx.page, Some(names));
        self.broken.retain(|id, _| *id == self.chapter);
        let sides = self.sides();
        self.deferred
            .retain(|id, _| Some(*id) == sides.previous || Some(*id) == sides.next);
        self.told = None;
        self.picked.clear();
        self.load_editions(ui);
        self.load_tint(ui);
        // Far chapters leave: a strip can go on for days.
        let near: HashSet<ChapterId> = self
            .sections()
            .iter()
            .map(|s| s.chapter)
            .chain(self.goal.map(|g| g.chapter))
            .chain(
                self.compare
                    .iter()
                    .flat_map(|c| c.pages_shown().map(|p| p.chapter)),
            )
            .collect();
        self.books.retain(|id, _| near.contains(id));
        self.stale = true;
        if self.chrome.panel == Some(Panel::Chapters) {
            self.load_list(ui);
        }
    }
    /// Going on into the next chapter means the present one has been read to its end.
    fn leave_chapter(&mut self, to: ChapterId) {
        let Some(book) = self.book() else { return };
        if book.open.next.as_ref().is_some_and(|c| c.id == to) {
            self.finish_chapter(self.chapter);
        }
    }
    fn finish_chapter(&mut self, chapter: ChapterId) {
        if let Some(page) = self
            .books
            .get(&chapter)
            .and_then(|b| b.pages().checked_sub(1))
        {
            self.remember(Spot {
                chapter,
                page,
                offset: 1.,
            });
        }
    }
}

impl Screen for Reader {
    fn title(&self, _: &Ui) -> String {
        self.book()
            .map_or_else(String::new, |b| b.open.manga.title.clone())
    }
    fn immersive(&self) -> bool {
        true
    }
    fn is_bare(&self, ui: &Ui) -> bool {
        !self.bars(ui).top
    }
    fn keeps_awake(&self, ui: &Ui) -> bool {
        ui.settings().reader.keep_awake && self.focused && self.book().is_some()
    }
    fn cover_tint(&self) -> Option<u32> {
        self.tint
    }
    fn view(&self, ui: &Ui, cx: &mut Cx<Ui>) -> El {
        // A press on a button must not take the keys away from the pages.
        cx.keyboard_focus_only();
        self.draw(ui, cx)
    }

    fn event(&mut self, ui: &mut Ui, event: &Event) {
        match event {
            Event::Settings | Event::Memory => {
                self.engine.set_memory(self.app.budgets().ram);
                self.stale = true;
                if matches!(event, Event::Settings) {
                    self.follow_settings(ui);
                }
                if !self.closed && !self.app.graphics_hot() {
                    self.engine
                        .resume_enhancements(matches!(event, Event::Memory));
                    self.text.retry_interrupted();
                    self.guided.retry_interrupted();
                }
            }
            Event::Library => self.invalidate_chapters(&[]),
            Event::Chapters(manga, ids)
                if self.book().is_some_and(|b| b.open.manga.id == *manga) =>
            {
                self.invalidate_chapters(ids);
            }
            _ => {}
        }
    }
    fn key(&mut self, ui: &mut Ui, key: &KeyEvent, tx: &mut Tx) -> bool {
        self.pressed_key(ui, key, tx)
    }
    fn key_up(&mut self, _: &mut Ui, _: &KeyEvent, tx: &mut Tx) -> bool {
        self.released_key(tx)
    }

    fn tick(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        let now = tx.clock();
        let passed = (now - self.clock).max(0.);
        let mut dt = passed;
        if !self.moving {
            // The first step of a motion: the time before it does not count.
            dt = dt.min(1. / 120.);
        }
        self.clock = now;
        let mut dirty = false;
        let room = self.laid_for.get();
        if room != self.room {
            if self.room != Room::default() {
                dirty |= self.turn.take().is_some();
                self.hand.cancel_drag();
                self.resized();
            }
            self.room = room;
            self.stale = true;
        }

        self.refresh_chapters(ui);
        self.attend(ui.window().focused && tx.window_visible());
        self.pad.start(ui);
        self.away = ui.settings().reader.immersive || frame().mobile;

        let version = self.engine.version();
        if version != self.version {
            self.version = version;
            dirty |= self.news();
        }
        let previews = self.chrome.panel == Some(Panel::Pages) || self.chrome.slider.is_some();
        dirty |= self
            .thumbs
            .poll(self.books.get(&self.chapter).filter(|_| previews));
        dirty |= self.arrive(ui, tx);
        dirty |= self.timers(ui, tx, dt, passed);
        dirty |= self.guided_tick(ui);

        let stage = self.stage.get_mut();
        let was_zooming = stage.camera.is_stretched();
        // Rune polls before dispatching the press. Leave the displayed pixel in
        // place for the finger to catch, even on a frame carrying down and up.
        let catching = tx.input_waiting()
            && (tx.pressing() || !frame().hover)
            && stage.camera.coasting().is_some();
        let moved = !catching && stage.camera.step(dt);
        let still = !stage.camera.is_moving();
        if moved {
            stage.hold = None;
        }
        if moved || self.moving {
            let mut note = still && !self.hand.dragging();
            if stage.is_strip() {
                dirty |= stage.look();
                let drifting = stage.camera.is_drifting();
                let changed = self.follow_strip(ui);
                dirty |= changed;
                note |= (drifting || self.hand.dragging()) && changed;
            }
            self.stage.get_mut().publish();
            let stage = self.stage.get_mut();
            if stage.camera.is_stretched() && (stage.camera.is_zooming() || !was_zooming) {
                self.stale |= self.settle.is_none();
                self.settle = Some(now + SETTLE);
            }
            if !self.stale && !stage.bands().eq(self.bands.iter().copied()) {
                self.stale = true;
            }
            if note {
                self.note();
            }
            self.lens_follow();
        }
        self.moving = !still;
        dirty |= self.turning(passed);

        if let Some(due) = self.settle {
            if now >= due && still {
                self.settle = None;
                self.settled();
                dirty = true;
            } else {
                tx.wake_after(Duration::from_secs_f64((due - now).max(0.001)));
            }
        }
        if self.stale && self.laid_for.get() != Room::default() {
            self.bands.clear();
            self.bands.extend(self.stage.get_mut().bands());
            self.ask(ui);
            self.make_renditions(ui);
        }
        self.polish_lens(ui);
        if self.moving || self.turn.as_ref().is_some_and(|t| !t.held) {
            tx.wake_after(Duration::ZERO);
        }
        if dirty {
            // Everything here lands at once; only the bars move by themselves.
            tx.instant();
        }
        dirty
    }
    fn shown(&mut self, ui: &mut Ui) {
        self.closed = false;
        self.stale = true;
        self.wanted.clear();
        self.told = None;
        self.pad.set_active(ui.window().focused);
        self.chrome.facts.refresh();
        // Returning to a tab starts a new stretch, not a new page turn.
        // Metadata alone does not mean the requested page has landed.
        if self.noted.is_some() || self.goal.is_none() {
            if !self.focused {
                self.app.library().track(self.ctx.page, Activity::Hidden);
            }
            self.entered(ui);
            self.note();
        }
        if !ui.headless {
            let app = ui.app.clone();
            ui.act(
                async move { app.offer_enhancement().await },
                |ui, now, _| {
                    if now {
                        ui.overlays().toast_with(
                            sumiya_core::NoticeLevel::Info,
                            sumiya_i18n::t("upscaling-offer"),
                            sumiya_i18n::t("upscaling-offer-look"),
                            |ui, _| ui.go(crate::Route::Settings(Some("upscaling"))),
                        );
                    }
                },
            );
        }
    }
    fn hidden(&mut self, _: &mut Ui) {
        self.close();
    }
    fn focus(&mut self, _: &mut Ui, on: bool) {
        if !on {
            self.attend(false);
        }
    }
    fn put_away(&mut self, _: &mut Ui) {
        self.chrome.facts.refresh();
        // As when closing: a strip that still moves counts, a page not reached yet does not.
        if self.noted.is_some() {
            self.note();
        }
    }
}

impl Reader {
    /// Time counts as reading, and controllers are heard, only while someone looks.
    fn attend(&mut self, focused: bool) {
        if focused == self.focused {
            return;
        }
        self.focused = focused;
        self.chrome.facts.refresh();
        self.app.library().track(
            self.ctx.page,
            if focused {
                Activity::Visible
            } else {
                Activity::Hidden
            },
        );
        self.pad.set_active(focused);
    }
    fn close(&mut self) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        if let Some(goal) = &mut self.goal {
            goal.turns = 0;
        }
        // A document provider can spend minutes opening a book. On return `arrive`
        // asks again for the goal; the page and its other work stay in history.
        #[cfg(any(target_os = "android", test))]
        for (_, ctl) in self.loading.drain() {
            ctl.cancel.cancel();
        }
        if let Some(zoom) = self.hand.peek.take() {
            let around = self.middle();
            self.stage.get_mut().camera.zoom_to(zoom, around, false);
            self.settled();
            self.stage.get_mut().publish();
        }
        // Capture a moving strip, but never save a provisional first page
        // while resume is loading, or replay a stationary window's position.
        if self.noted.is_some() {
            self.write_place();
        }
        self.app.library().track(self.ctx.page, Activity::Closed);
        if self.announced.take().is_some() {
            self.app.reading_now(self.ctx.page, None);
        }
        self.pad.set_active(false);
        self.chrome.facts.refresh();
        self.hand = input::Hand::default();
        self.stop_advance();
        self.text.forget(|_| false);
        self.thumbs.clear();
        self.lens.made.clear();
        if let Some(compare) = &mut self.compare {
            compare.made.clear();
        }
        self.turn = None;
        self.engine.clear();
        self.wanted.clear();
    }
    /// The engine has something new. True when that shows.
    fn news(&mut self) -> bool {
        let trimmed = self.prefs.style.crop;
        let mut sizes = Vec::new();
        for want in &self.wanted {
            let page = want.page;
            if want.trim == trimmed
                && let Some(size) = self.engine.size(page)
            {
                if let Some(compare) = &mut self.compare {
                    compare.learn(page, size);
                }
                if self
                    .books
                    .get(&page.chapter)
                    .is_some_and(|b| b.size(page.index) != Some(size))
                {
                    sizes.push((page, size));
                }
            }
        }
        let mut changed = self.learn(sizes, true);
        let stage = self.stage.borrow();
        let pages = stage
            .sheet
            .pages
            .iter()
            .map(|p| p.page)
            .chain(self.compare.iter().flat_map(|c| c.pages_shown()));
        let mut count = 0;
        for page in pages {
            let look = self.look_of(page);
            if let Some(previous) = self.drawn.get_mut(count) {
                changed |= *previous != look;
                *previous = look;
            } else {
                self.drawn.push(look);
                changed = true;
            }
            count += 1;
        }
        changed |= self.drawn.len() != count;
        self.drawn.truncate(count);
        changed
    }
    /// A zoom or a resize has come to rest: lay out for the size it ended at.
    fn settled(&mut self) {
        let stage = self.stage.get_mut();
        if stage.camera.is_stretched() {
            let framing = stage.camera.framing();
            let at = stage.camera.at();
            if stage.is_strip() {
                self.lay(None);
            } else {
                stage.camera.settle();
                let keep = if self.guided.is_framed() {
                    Keep::Framing(framing)
                } else {
                    Keep::Place
                };
                self.lay(Some(keep));
                let stage = self.stage.get_mut();
                if !self.guided.is_framed() {
                    // The very pixel, not only the middle.
                    stage.camera.jump(at);
                    stage.publish();
                }
            }
        }
        self.stale = true;
    }
    /// The window is another size: its pages are made for it once it rests.
    fn resized(&mut self) {
        self.settle = Some(self.clock + SETTLE);
        self.stale = true;
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        self.close();
    }
}

/// A page was turned: the frame that shows it ends the measure of [`Metric::PageTurn`].
///
/// [`Metric::PageTurn`]: sumiya_diagnostics::Metric::PageTurn
fn turned(ui: &Ui, input: Option<Instant>) {
    ui.turned.set(Some(input.unwrap_or_else(Instant::now)));
}
