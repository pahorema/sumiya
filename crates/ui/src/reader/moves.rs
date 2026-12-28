//! Going from one place to another, and changing how the book is shown.
use super::{
    Aim, Goal, Panel, Reader,
    camera::{Camera, Xy},
    nav,
    nav::{Leaf, Spot, Step},
    spread::{self, Placed},
    stage::{Keep, LINE},
};
use crate::Ui;
use rune::{Live, Tx};
use sumiya_core::{
    ChapterId, ErrorKind, Fit, Mode, NoticeLevel, PageId, PageTransition, PreferenceScope,
    Preferences, Priority,
};
use sumiya_i18n::t;
use sumiya_reader::layout::{Half, Unit};
use sumiya_renderer::PageTexture;
use sumiya_services::reading::View;

/// Seconds a page takes to slide or to fade.
const TURN: f64 = 0.2;
/// Beyond this a strip shows the place although its pages are still on their way.
const PATIENCE: f64 = 0.45;

/// The page that leaves while another comes in.
pub struct Turn {
    pub kind: PageTransition,
    /// Which way the new page comes from: across, or down.
    pub from: Xy,
    /// What was on screen and where its corner was. None is the end card.
    pub pages: Option<Vec<(Placed, View<PageTexture>)>>,
    pub corner: Xy,
    pub scale: f64,
    /// Where a finger had already moved it.
    pub start: f64,
    /// Until release the current sheet is the one that would slide back into place.
    pub held: bool,
    pub spent: f64,
    pub coming: Live<[f32; 2]>,
    pub leaving: Live<[f32; 2]>,
    pub fading: Live<f32>,
}

impl Turn {
    fn new(
        kind: PageTransition,
        from: Xy,
        pages: Option<Vec<(Placed, View<PageTexture>)>>,
        camera: &Camera,
        start: f64,
        held: bool,
    ) -> Self {
        Self {
            kind,
            from,
            pages,
            corner: camera.corner(),
            scale: camera.scale(),
            start,
            held,
            spent: 0.,
            coming: Live::new([0.; 2]),
            leaving: Live::new([0.; 2]),
            fading: Live::new(1.),
        }
    }
}

impl Reader {
    // ── Goals ────────────────────────────────────────────────────────────────────────
    /// Go somewhere as soon as there is something to show there; at once if there is.
    pub(super) fn go(&mut self, ui: &mut Ui, tx: &mut Tx, chapter: ChapterId, aim: Aim) {
        // A failed prefetch must not rule out an explicit request.
        self.broken.remove(&chapter);
        self.deferred.remove(&chapter);
        self.goal = Some(Goal {
            chapter,
            aim,
            since: self.clock,
            turns: 0,
        });
        self.stale = true;
        if let Some(advance) = &mut self.advance {
            advance.restart();
        }
        if !self.arrive(ui, tx) {
            if self.laid_for.get().area[0] > 1. {
                self.ask(ui);
            }
            tx.wake_after(std::time::Duration::from_millis(180));
        }
    }
    /// The same, remembering the way back.
    pub(super) fn jump(&mut self, ui: &mut Ui, tx: &mut Tx, chapter: ChapterId, aim: Aim) {
        if let Some(from) = self.spot() {
            let page = match aim {
                Aim::Page(page) | Aim::Spot { page, .. } => Some(page),
                _ => None,
            };
            if page.is_none_or(|page| nav::is_jump(from, chapter, page)) {
                self.jumps.leave(from);
            }
        }
        self.go(ui, tx, chapter, aim);
    }
    /// Along the history of jumps.
    pub(super) fn retrace(&mut self, ui: &mut Ui, tx: &mut Tx, back: bool) {
        let Some(now) = self.spot() else { return };
        if let Some(to) = self.jumps.go(back, now) {
            self.go(
                ui,
                tx,
                to.chapter,
                Aim::Spot {
                    page: to.page,
                    offset: to.offset,
                },
            );
        }
    }

    /// A goal in terms of the plan: which leaf, and where on it.
    fn resolve(&self, goal: Goal) -> Option<(Leaf, Keep, Spot)> {
        let book = self.books.get(&goal.chapter)?;
        let last = book.pages().saturating_sub(1);
        let saved = &book.open.chapter;
        let spot = |page: u32, offset: f32| Spot {
            chapter: goal.chapter,
            page: page.min(last),
            offset,
        };
        let at = |spot: Spot| {
            let first = book.plan.unit_of(spot.page);
            let unit = book.plan.get(first)?;
            let (second, down) = spread::restore(unit, spot.offset);
            let leaf = Leaf::Unit(if second {
                book.plan.find(Unit::Half(spot.page, Half::Second))
            } else {
                first
            });
            Some((
                leaf,
                if down > 0.001 {
                    Keep::At(down)
                } else {
                    Keep::Start
                },
                spot,
            ))
        };
        match goal.aim {
            Aim::Resume if saved.progress == 0 || (saved.finished && saved.progress > last) => {
                at(spot(0, 0.))
            }
            Aim::Resume => at(spot(saved.progress - 1, saved.offset)),
            Aim::First => at(spot(0, 0.)),
            Aim::Page(page) => at(spot(page, 0.)),
            Aim::Spot { page, offset } => at(spot(page, offset)),
            Aim::Last { end } => {
                let leaf = Leaf::Unit(book.plan.len().saturating_sub(1));
                Some((
                    leaf,
                    if end { Keep::End } else { Keep::Start },
                    spot(last, if end { 1. } else { 0. }),
                ))
            }
            Aim::Unit { unit, end } => Some((
                Leaf::Unit(book.plan.find(unit)),
                if end { Keep::End } else { Keep::Start },
                spot(unit.first(), 0.),
            )),
            Aim::End => Some((Leaf::End, Keep::Start, spot(last, 1.))),
        }
    }
    /// The pages the goal has to have before it can be shown.
    pub(super) fn goal_pages(&self) -> Vec<PageId> {
        let Some(goal) = self.goal else {
            return Vec::new();
        };
        let (Some(book), Some((leaf, _, spot))) =
            (self.books.get(&goal.chapter), self.resolve(goal))
        else {
            return Vec::new();
        };
        let id = |page| PageId::new(goal.chapter, page);
        if self.prefs.layout != Mode::Strip {
            return match leaf {
                Leaf::Unit(u) => book
                    .plan
                    .get(u)
                    .into_iter()
                    .flat_map(Unit::pages)
                    .map(id)
                    .collect(),
                Leaf::End => Vec::new(),
            };
        }
        if book.pages() == 0 {
            return Vec::new();
        }
        // As many pages as the window will show.
        let stage = self.stage.borrow();
        let mut room = stage.room.area[1];
        let mut pages = Vec::new();
        for page in spot.page..book.pages() {
            pages.push(id(page));
            let Some((_, h)) = self.target_of(&stage, id(page)) else {
                break;
            };
            let left = if page == spot.page {
                f64::from(h) * f64::from(1. - spot.offset)
            } else {
                f64::from(h)
            };
            room -= left;
            if room <= 0. || pages.len() > 8 {
                break;
            }
        }
        pages
    }
    /// Only the page being resumed starts partway down.
    pub(super) fn goal_rows(
        &self,
        stage: &super::Stage,
        page: PageId,
        target: Option<(u32, u32)>,
    ) -> Option<(u32, u32)> {
        let (_, h) = target?;
        let (_, keep, spot) = self.resolve(self.goal?)?;
        let at = match keep {
            Keep::End => f64::from(h),
            Keep::At(fraction)
                if !self.is_strip() || page == PageId::new(spot.chapter, spot.page) =>
            {
                fraction * f64::from(h)
            }
            _ => 0.,
        };
        let view = stage.room.area[1];
        Some(((at - view).max(0.) as u32, ((at + 2. * view) as u32).min(h)))
    }

    /// Show the goal if its pages are here. Returns whether anything changed on screen.
    pub(super) fn arrive(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        let Some(mut goal) = self.goal else {
            return false;
        };
        if self.laid_for.get().area[0] <= 1. {
            return false;
        }
        if goal.turns != 0
            && let Some(book) = self.books.get(&goal.chapter)
        {
            // A burst may reach the edge of this chapter or turn back to the
            // one still on screen, never run through a third book unseen.
            let turns = std::mem::take(&mut goal.turns);
            if !self.prefs.guided
                && !book.open.preferences.guided
                && let Some((Leaf::Unit(at), ..)) = self.resolve(goal)
            {
                let to = i64::from(at) + i64::from(turns);
                let last = book.plan.len().saturating_sub(1);
                let back = if to < 0 {
                    book.open.previous.as_ref()
                } else if to > i64::from(last) {
                    book.open.next.as_ref()
                } else {
                    None
                };
                if self.prefs.continuous && back.is_some_and(|c| c.id == self.chapter) {
                    self.goal = None;
                    self.turn = None;
                    self.stale = true;
                    return true;
                } else if let Some(unit) = book.plan.get(to.clamp(0, i64::from(last)) as u32) {
                    goal.aim = Aim::Unit { unit, end: false };
                }
            }
            self.goal = Some(goal);
            self.stale = true;
        }
        if self.broken.contains_key(&goal.chapter) {
            // The chapter cannot be opened: that is what there is to show.
            self.goal = None;
            self.show_chapter(ui, goal.chapter);
            self.leaf = Leaf::Unit(0);
            self.stage
                .get_mut()
                .lay_spread(spread::Spread::default(), Keep::Start, false);
            return true;
        }
        if !self.books.contains_key(&goal.chapter) {
            self.fetch(ui, goal.chapter, Priority::Visible);
            return false;
        }
        let Some(destination) = self.resolve(goal) else {
            // A chapter without pages.
            self.goal = None;
            self.broken.insert(
                goal.chapter,
                sumiya_core::Error::new(ErrorKind::NotFound, "no pages").key("error-chapter-empty"),
            );
            self.show_chapter(ui, goal.chapter);
            return true;
        };
        let pages = self.goal_pages();
        if self.books[&goal.chapter].pages() == 0 {
            self.broken.insert(
                goal.chapter,
                sumiya_core::Error::new(ErrorKind::NotFound, "no pages").key("error-chapter-empty"),
            );
            self.books.remove(&goal.chapter);
            return self.arrive(ui, tx);
        }
        let waited = self.clock - goal.since;
        let ready = |&page: &PageId| {
            let stage = self.stage.borrow();
            let target = self.target_of(&stage, page);
            // Extra rows are for scrolling after the turn, not for landing.
            let rows = target.map(|(_, h)| {
                let view = stage.room.area[1] as u32;
                let end = h.saturating_sub(view);
                let (_, keep, spot) = destination;
                let from = match keep {
                    Keep::End => end,
                    Keep::At(_) if self.is_strip() && spot.offset >= 1. => end,
                    Keep::At(fraction) => {
                        let line = if self.is_strip() {
                            f64::from(view) * LINE
                        } else {
                            0.
                        };
                        ((fraction * f64::from(h) - line).round() as u32).min(end)
                    }
                    _ => 0,
                };
                (from, from.saturating_add(view).min(h))
            });
            self.engine.ready(page, target, rows)
        };
        let ready = if self.is_strip() {
            // The first page is enough: the others have their places already.
            waited > PATIENCE || pages.first().is_none_or(ready)
        } else {
            pages.iter().all(ready)
        };
        if !ready {
            // Say that something is being waited for, once it takes noticeable time.
            tx.wake_after(std::time::Duration::from_millis(60));
            return waited > 0.15 && waited < 0.35;
        }
        self.goal = None;
        self.land(ui, tx, goal, destination);
        true
    }
    /// Everything is here: change what is on screen, in one go.
    fn land(&mut self, ui: &mut Ui, tx: &mut Tx, goal: Goal, destination: (Leaf, Keep, Spot)) {
        let chapter = goal.chapter;
        let first = self.leaf != Leaf::End && self.stage.borrow().sheet.pages.is_empty();
        let from = (self.chapter, self.leaf);
        let (leaf, keep, spot) = if chapter != from.0 {
            self.leave_chapter(chapter);
            self.show_chapter(ui, chapter);
            self.adopt_preferences();
            // The chapter's own layout can have different pairings.
            self.resolve(goal).expect("landing in a non-empty chapter")
        } else {
            destination
        };
        let forward = if chapter == from.0 {
            matches!((from.1, leaf), (Leaf::Unit(a), Leaf::Unit(b)) if b >= a) || leaf == Leaf::End
        } else {
            self.sides().next != Some(from.0)
        };
        if let (true, Leaf::Unit(a), Leaf::Unit(b)) = (chapter == from.0, from.1, leaf) {
            self.movement.turned(self.clock, i64::from(a), i64::from(b));
        }
        let style = self.prefs.transition;
        let near = !first
            && !self.is_strip()
            && (chapter, leaf) != from
            && (from.1 != Leaf::End || chapter == from.0);
        let start = self
            .turn
            .take()
            .filter(|turn| turn.held)
            .map_or(0., |turn| 1. - turn.start);
        if near && style != PageTransition::None && crate::kit::frame().motion {
            self.start_turn(style, forward, start);
        }
        self.leaf = leaf;
        let zoom = if self.prefs.guided {
            1.
        } else {
            self.hand
                .peek
                .unwrap_or_else(|| self.stage.borrow().camera.zoom())
        };
        let mut stage = self.stage.borrow_mut();
        stage.camera.stop();
        stage.camera.set_zoom(zoom);
        if self.is_strip() {
            if stage.flow.as_ref().is_some_and(|f| !f.has(chapter)) {
                stage.flow = None;
            }
            self.lay_strip(&mut stage);
            let area = stage.room.area[1];
            let to = stage.flow.as_ref().and_then(|flow| {
                let page = PageId::new(chapter, spot.page);
                if spot.offset >= 1. {
                    // The end of the chapter at the bottom of the window.
                    return flow.span(chapter).map(|(_, end)| end - area);
                }
                let mark = super::flow::Mark {
                    part: super::flow::Part::Page(page),
                    fraction: spot.offset,
                };
                let y = flow.offset_of(mark)?;
                Some(if spot.offset < 0.0005 {
                    y
                } else {
                    y - area * LINE
                })
            });
            if let Some(to) = to {
                let at = stage.camera.at();
                stage.camera.jump([at[0], to]);
                stage.look();
                stage.publish();
            }
            let inside = spot.offset > 0.0005 && spot.offset < 1.;
            stage.hold = inside.then(|| super::flow::Mark {
                part: super::flow::Part::Page(PageId::new(chapter, spot.page)),
                fraction: spot.offset,
            });
        } else {
            self.lay_on(&mut stage, keep);
        }
        drop(stage);
        self.settle = None;
        // A previous turn can land while the next swipe is already under way.
        self.hand.peek = None;
        if !self.hand.touching() {
            self.hand.cancel_drag();
        }
        // Not whether the sheet was empty: it can be laid out before its pages are here.
        if self.announced != Some(chapter) {
            self.entered(ui);
        }
        self.guided_landed(forward);
        self.note();
        if self.leaf_near_end()
            && let Some(next) = self.sides().next
        {
            // The first pages of the next chapter are ready before this one ends.
            self.fetch(ui, next, Priority::Adjacent);
        }
        self.touch();
        self.stale = true;
        self.wake(tx);
        tx.instant();
        if (chapter, leaf) != from {
            // Going where one already is draws nothing, and would never end the measure.
            super::turned(ui, tx.input_time());
        }
    }
    // ── The page that leaves ─────────────────────────────────────────────────────────
    /// Hold a slide at the finger. Releasing short lets it run back to this page.
    pub(super) fn slide(&mut self, axis: usize, moved: f64) -> bool {
        if self.prefs.transition != PageTransition::Slide
            || !crate::kit::frame().motion
            || self.prefs.guided
            || self.compare.is_some()
            || self.goal.is_some()
        {
            return false;
        }
        let side = moved.signum();
        let start = 1. - (moved.abs() / self.laid_for.get().area[axis]).min(1.);
        if let Some(turn) = &mut self.turn
            && turn.held
            && turn.from[axis] == side
        {
            turn.start = start;
            self.move_turn();
            return false;
        }
        let removed = self.turn.take().is_some();
        let forward = (moved < 0.) != (axis == 0 && self.prefs.rtl);
        let Some(book) = self.book() else {
            return removed;
        };
        let mut from = [0.; 2];
        from[axis] = side;
        let (chapter, unit) = match nav::step(&book.plan, self.leaf, forward, self.sides()) {
            Step::Leaf(Leaf::Unit(at)) => (self.chapter, book.plan.get(at)),
            Step::Chapter(id) => {
                let Some(book) = self.books.get(&id) else {
                    return removed;
                };
                (
                    id,
                    book.plan.get(if forward {
                        0
                    } else {
                        book.plan.len().saturating_sub(1)
                    }),
                )
            }
            Step::Leaf(Leaf::End) => {
                self.turn = Some(Turn::new(
                    PageTransition::Slide,
                    from,
                    None,
                    &self.stage.get_mut().camera,
                    start,
                    true,
                ));
                self.move_turn();
                return true;
            }
            Step::Stop => return removed,
        };
        let Some(unit) = unit else { return removed };
        let book = &self.books[&chapter];
        let stage = self.stage.borrow();
        let spread = spread::compose(
            chapter,
            unit,
            |p| book.size(p),
            self.frame(&stage, stage.camera.zoom()),
        );
        let mut camera = stage.camera.clone();
        camera.show(
            spread.size,
            [if self.prefs.rtl { spread.size[0] } else { 0. }, 0.],
        );
        let Some(pages) = spread
            .pages
            .into_iter()
            .map(|p| {
                let view = self.engine.view(p.page)?;
                (!view.plain.is_empty()).then_some((p, view))
            })
            .collect::<Option<Vec<_>>>()
        else {
            return removed;
        };
        self.turn = Some(Turn::new(
            PageTransition::Slide,
            from,
            Some(pages),
            &camera,
            start,
            true,
        ));
        self.move_turn();
        true
    }
    fn start_turn(&mut self, kind: PageTransition, forward: bool, start: f64) {
        let stage = self.stage.borrow();
        let vertical = self.prefs.layout == Mode::Vertical;
        // Forward the new page comes from where the text goes on.
        let side = if forward != (self.prefs.rtl && !vertical) {
            1.
        } else {
            -1.
        };
        let pages = (self.leaf != Leaf::End).then(|| {
            stage
                .sheet
                .pages
                .iter()
                .filter_map(|p| Some((*p, self.engine.view(p.page)?)))
                .collect()
        });
        let from = if vertical { [0., side] } else { [side, 0.] };
        self.turn = Some(Turn::new(kind, from, pages, &stage.camera, start, false));
        self.move_turn();
    }
    fn move_turn(&self) {
        let Some(turn) = &self.turn else { return };
        let area = self.laid_for.get().area;
        let scale = self.laid_for.get().scale;
        let t = (turn.spent / TURN).clamp(0., 1.);
        let eased = 1. - (1. - t).powi(3);
        if turn.kind == PageTransition::Fade {
            turn.fading.set((1. - eased) as f32);
            return;
        }
        let axis = usize::from(turn.from[1] != 0.);
        let side = turn.from[axis];
        // Both move together, from where a finger may have left them.
        let gone = turn.start + (1. - turn.start) * eased;
        let mut leaving = [0f32; 2];
        let mut coming = [0f32; 2];
        leaving[axis] = ((-side * gone * area[axis]).round() / scale) as f32;
        coming[axis] = ((side * (1. - gone) * area[axis]).round() / scale) as f32;
        turn.leaving.set(leaving);
        turn.coming.set(coming);
    }
    /// Let a turn go on. True when it has ended.
    pub(super) fn turning(&mut self, dt: f64) -> bool {
        let Some(turn) = &mut self.turn else {
            return false;
        };
        if turn.held {
            return false;
        }
        turn.spent += dt.min(if turn.spent == 0. { 1. / 120. } else { 0.05 });
        let done = turn.spent >= TURN;
        self.move_turn();
        if done {
            self.turn = None;
        }
        done
    }

    // ── Reading on ───────────────────────────────────────────────────────────────────
    fn turn_comparison(&mut self, forward: bool) -> bool {
        if let Some(compare) = &mut self.compare
            && compare.turn(&self.books, forward)
        {
            self.stale = true;
            return true;
        }
        false
    }
    /// Only individual finger gestures accumulate while a chapter is opening.
    pub(super) fn finger_turn(&mut self, ui: &mut Ui, tx: &mut Tx, forward: bool) {
        if self.noted.is_some()
            && self.book().is_some()
            && !self.is_strip()
            && !self.prefs.guided
            && self.compare.is_none()
            && let Some(goal) = &mut self.goal
            && !self.books.contains_key(&goal.chapter)
        {
            goal.turns = goal.turns.saturating_add(if forward { 1 } else { -1 });
            return;
        }
        self.turn_page(ui, tx, forward);
    }

    /// The next page, the next panel, or the next part of a strip.
    pub(super) fn turn_page(&mut self, ui: &mut Ui, tx: &mut Tx, forward: bool) {
        self.touch();
        if self.noted.is_none() || self.prefs.guided && self.goal.is_some() {
            return;
        }
        if self.turn_comparison(forward) {
            return;
        }
        if self.is_strip() {
            self.screenful(ui, tx, forward);
            return;
        }
        if self.goal.is_none() && self.guided_step(tx, forward) {
            return;
        }
        self.turn_leaf(ui, tx, forward, false);
    }
    /// `end`: going back, show the end of the page before.
    fn turn_leaf(&mut self, ui: &mut Ui, tx: &mut Tx, forward: bool, end: bool) {
        // Quick turns add up: the next one counts from where the last one is going.
        let (chapter, leaf) = match self.goal.map(|g| (g, self.resolve(g))) {
            Some((goal, Some((leaf, ..)))) => (goal.chapter, leaf),
            Some((_, None)) => return,
            None => (self.chapter, self.leaf),
        };
        if let Some((chapter, aim)) = self.beside(chapter, leaf, forward, end) {
            self.go(ui, tx, chapter, aim);
        } else if !forward && tx.by_keys() {
            ui.overlays().toast(NoticeLevel::Info, t("reader-first"));
        }
    }

    fn beside(
        &self,
        chapter: ChapterId,
        leaf: Leaf,
        forward: bool,
        end: bool,
    ) -> Option<(ChapterId, Aim)> {
        let book = self.books.get(&chapter)?;
        let sides = nav::Sides {
            next: book.open.next.as_ref().map(|c| c.id),
            previous: book.open.previous.as_ref().map(|c| c.id),
            continuous: self.prefs.continuous,
        };
        match nav::step(&book.plan, leaf, forward, sides) {
            Step::Leaf(Leaf::End) => Some((chapter, Aim::End)),
            Step::Leaf(Leaf::Unit(at)) => {
                let unit = book.plan.units()[at as usize];
                // Going back, enter a pair or a newly split page from its last side.
                let unit = if !forward && !matches!(unit, Unit::Half(..)) {
                    Unit::Half(unit.last(), Half::Second)
                } else {
                    unit
                };
                Some((
                    chapter,
                    Aim::Unit {
                        unit,
                        end: end && !forward,
                    },
                ))
            }
            Step::Chapter(id) => {
                let aim = if forward {
                    Aim::First
                } else {
                    Aim::Last { end }
                };
                Some((id, aim))
            }
            Step::Stop => None,
        }
    }
    /// A whole window of the page, and then the next page.
    pub(super) fn screenful(&mut self, ui: &mut Ui, tx: &mut Tx, forward: bool) {
        self.touch();
        if self.turn_comparison(forward) {
            return;
        }
        let smooth = self.smoothness(ui);
        let camera = &mut self.stage.get_mut().camera;
        let left = camera.room(1, forward);
        if left < 1. {
            if self.is_strip() {
                self.end_of_strip(ui, tx, forward);
            } else {
                self.turn_leaf(ui, tx, forward, true);
            }
            return;
        }
        // A little of what was seen stays, to find the line again.
        let step = camera.view()[1] * 0.88;
        let by = step.min(left) * if forward { 1. } else { -1. };
        camera.glide([0., by], smooth);
        tx.live_only();
        self.wake(tx);
    }
    fn end_of_strip(&mut self, ui: &mut Ui, tx: &mut Tx, forward: bool) {
        let sides = self.sides();
        // Chapters that run on join the strip by themselves; the others open here.
        if let Some(next) = sides.next.filter(|_| forward) {
            self.jump(ui, tx, next, Aim::First);
        } else if let Some(previous) = sides.previous.filter(|_| !forward) {
            self.jump(ui, tx, previous, Aim::Last { end: true });
        }
    }
    /// The arrow keys: along the page while there is some of it left, then on.
    pub(super) fn arrow(&mut self, ui: &mut Ui, tx: &mut Tx, axis: usize, forward: bool) {
        self.touch();
        if self.turn_comparison(forward != (axis == 0 && self.prefs.rtl)) {
            return;
        }
        let smooth = self.smoothness(ui);
        let camera = &mut self.stage.get_mut().camera;
        let left = camera.room(axis, forward);
        if left >= 1. {
            let share = if axis == 1 { 0.16 } else { 0.12 };
            let step = (camera.view()[axis] * share).min(left);
            let mut by = [0.; 2];
            by[axis] = if forward { step } else { -step };
            camera.glide(by, smooth);
            tx.live_only();
            self.wake(tx);
        } else if self.is_strip() {
            if axis == 1 && !tx.key_repeat() {
                self.end_of_strip(ui, tx, forward);
            }
        } else {
            self.turn_page(ui, tx, forward != (axis == 0 && self.prefs.rtl));
        }
    }
    pub(super) fn smoothness(&self, ui: &Ui) -> f64 {
        if crate::kit::frame().motion {
            0.25 + 0.75 * f64::from(ui.settings().reader.inertia)
        } else {
            0.
        }
    }
    pub(super) fn go_chapter(&mut self, ui: &mut Ui, tx: &mut Tx, next: bool) {
        let sides = self.sides();
        match if next { sides.next } else { sides.previous } {
            Some(id) => self.jump(ui, tx, id, Aim::First),
            None => {
                let key = if next {
                    "reader-end-last"
                } else {
                    "reader-first"
                };
                ui.overlays().toast(NoticeLevel::Info, t(key));
            }
        }
    }
    pub(super) fn go_edge(&mut self, ui: &mut Ui, tx: &mut Tx, last: bool) {
        let aim = if last {
            Aim::Last { end: false }
        } else {
            Aim::First
        };
        self.jump(ui, tx, self.chapter, aim);
    }

    // ── Zoom ─────────────────────────────────────────────────────────────────────────
    pub(super) fn middle(&self) -> Xy {
        self.laid_for.get().area.map(|v| v / 2.)
    }
    pub(super) fn zoom_by(&mut self, tx: &mut Tx, factor: f64, around: Xy) {
        self.touch();
        self.guided.leave_frame();
        self.stage
            .get_mut()
            .camera
            .zoom_by(factor, around, crate::kit::frame().motion);
        self.zoomed(tx);
    }
    pub(super) fn zoom_to(&mut self, tx: &mut Tx, zoom: f64, around: Xy) {
        self.touch();
        self.guided.leave_frame();
        self.stage
            .get_mut()
            .camera
            .zoom_to(zoom, around, crate::kit::frame().motion);
        self.zoomed(tx);
    }
    pub(super) fn zoomed(&mut self, tx: &mut Tx) {
        self.stale |= self.settle.is_none();
        self.settle = Some(self.clock.max(tx.clock()) + super::SETTLE);
        self.moving = true;
        self.wake(tx);
    }

    // ── How the book is shown ────────────────────────────────────────────────────────
    /// Change the preferences, save them where the reader chose, and show the same place
    /// the new way.
    pub(super) fn change(&mut self, ui: &mut Ui, edit: impl FnOnce(&mut Preferences)) {
        let mut next = self.prefs.clone();
        edit(&mut next);
        let next = next.checked();
        if next == self.prefs {
            return;
        }
        self.apply(ui, next);
        self.set_scope(ui, self.scope);
    }
    /// Other preferences for a while, without saving them.
    pub(super) fn measured(&mut self, ui: &mut Ui, prefs: Preferences) {
        self.apply(ui, prefs);
    }
    pub(super) fn swap_preferences(&mut self, next: Preferences) -> Preferences {
        let before = std::mem::replace(&mut self.prefs, next);
        if before.layout != self.prefs.layout
            && let Some(advance) = &mut self.advance
        {
            advance.restart();
        }
        if before.rtl != self.prefs.rtl || before.style.crop != self.prefs.style.crop {
            self.guided_again();
        }
        before
    }
    fn apply(&mut self, ui: &mut Ui, next: Preferences) {
        let spot = self.spot();
        let before = self.swap_preferences(next);
        let now = &self.prefs;
        let arranged = (
            before.layout,
            before.fit,
            before.rtl,
            before.split,
            before.cover,
            before.smart_pairs,
        ) != (
            now.layout,
            now.fit,
            now.rtl,
            now.split,
            now.cover,
            now.smart_pairs,
        ) || (
            before.gap,
            before.margin,
            before.separator,
            before.continuous,
        ) != (now.gap, now.margin, now.separator, now.continuous);
        let guided = before.guided != now.guided;
        let new_layout = before.layout != now.layout;
        if new_layout || before.fit != now.fit || guided {
            self.stage.get_mut().camera.set_zoom(1.);
        }
        if arranged || guided {
            for book in self.books.values_mut() {
                book.replan(now);
            }
            self.turn = None;
            self.place(spot, new_layout);
        }
        if new_layout || guided {
            self.guided_landed(true);
        }
        self.stale = true;
        self.load_neighbours(ui);
    }
    /// Lay out from scratch around a place.
    pub(super) fn place(&mut self, spot: Option<Spot>, fresh: bool) {
        let Some(spot) = spot else {
            return self.lay(None);
        };
        if self.leaf == Leaf::End && !self.is_strip() && !fresh {
            return self.lay(None);
        }
        let goal = Goal {
            chapter: spot.chapter,
            aim: Aim::Spot {
                page: spot.page,
                offset: spot.offset,
            },
            since: self.clock,
            turns: 0,
        };
        let Some((leaf, keep, spot)) = self.resolve(goal) else {
            return;
        };
        self.leaf = leaf;
        let mut stage = self.stage.borrow_mut();
        if self.is_strip() {
            self.leaf = Leaf::Unit(spot.page);
            stage.flow = None;
            self.lay_strip(&mut stage);
            let area = stage.room.area[1];
            let mark = super::flow::Mark {
                part: super::flow::Part::Page(PageId::new(spot.chapter, spot.page)),
                fraction: spot.offset,
            };
            if let Some(y) = stage.flow.as_ref().and_then(|f| f.offset_of(mark)) {
                let y = if spot.offset < 0.0005 {
                    y
                } else if spot.offset >= 1. {
                    y - area
                } else {
                    y - area * LINE
                };
                let at = stage.camera.at();
                stage.camera.jump([at[0], y]);
                stage.look();
                stage.publish();
            }
        } else {
            self.lay_on(&mut stage, keep);
        }
        drop(stage);
        self.stale = true;
    }
    fn load_neighbours(&mut self, ui: &mut Ui) {
        if self.leaf_near_end()
            && let Some(next) = self.sides().next
        {
            self.fetch(ui, next, Priority::Prefetch);
        }
    }
    /// A chapter may have preferences of its own.
    pub(super) fn adopt_preferences(&mut self) {
        let Some(book) = self.books.get(&self.chapter) else {
            return;
        };
        let own = matches!(
            book.open.preferences_from,
            Some(PreferenceScope::Chapter(_))
        );
        let had = matches!(self.prefs_from, Some(PreferenceScope::Chapter(_)));
        if !own && !had {
            return;
        }
        self.prefs_from = book.open.preferences_from;
        self.scope = self
            .prefs_from
            .unwrap_or(PreferenceScope::Manga(book.open.manga.id));
        if self.prefs == book.open.preferences {
            return;
        }
        let before = self.swap_preferences(book.open.preferences.clone());
        if before.layout != self.prefs.layout
            || before.fit != self.prefs.fit
            || before.guided != self.prefs.guided
        {
            self.stage.get_mut().camera.set_zoom(1.);
        }
        for book in self.books.values_mut() {
            book.replan(&self.prefs);
        }
    }
    /// Save the present preferences somewhere else from now on.
    pub(super) fn set_scope(&mut self, ui: &mut Ui, scope: PreferenceScope) {
        self.scope = scope;
        self.prefs_from = Some(scope);
        for book in self.books.values_mut() {
            let applies = match scope {
                PreferenceScope::Global => true,
                PreferenceScope::Source(id) => book.open.manga.source == id,
                PreferenceScope::Manga(id) => book.open.manga.id == id,
                PreferenceScope::Chapter(id) => book.open.chapter.id == id,
            };
            if applies
                && (book.open.chapter.id == self.chapter
                    || rank(book.open.preferences_from) <= rank(Some(scope)))
            {
                book.open.preferences.clone_from(&self.prefs);
                book.open.preferences_from = Some(scope);
            }
        }
        ui.act(
            self.app.save_preferences(scope, self.prefs.clone()),
            |_, (), _| {},
        );
    }
    /// Forget what was saved for this place and go back to what is above it.
    pub(super) fn reset_scope(&mut self, ui: &mut Ui) {
        let Some(from) = self.prefs_from.filter(|s| *s != PreferenceScope::Global) else {
            return;
        };
        let (app, chapter, page) = (self.app.clone(), self.chapter, self.ctx.page);
        let forget = app.forget_preferences(from);
        ui.act(
            async move {
                forget.await?;
                app.open_chapter(chapter, &sumiya_core::Ctl::new(Priority::Visible))
                    .await
            },
            move |ui, open, _| {
                ui.with_page::<Self, _>(page, |r, ui| {
                    for book in r
                        .books
                        .values_mut()
                        .filter(|b| b.open.preferences_from == Some(from))
                    {
                        book.open.preferences = open.preferences.clone();
                        book.open.preferences_from = open.preferences_from;
                    }
                    if r.prefs_from != Some(from) {
                        return;
                    }
                    r.prefs_from = open.preferences_from;
                    r.scope = open
                        .preferences_from
                        .unwrap_or(PreferenceScope::Manga(open.manga.id));
                    if open.preferences != r.prefs {
                        r.apply(ui, open.preferences.clone());
                    }
                });
            },
        );
    }
    pub(super) fn set_layout(&mut self, ui: &mut Ui, layout: Mode) {
        self.change(ui, |p| {
            p.layout = layout;
            // A strip that shows one whole page at a time is not a strip.
            if layout == Mode::Strip && matches!(p.fit, Fit::Page | Fit::Height) {
                p.fit = Fit::Smart;
            } else if layout != Mode::Strip
                && p.fit == Fit::Width
                && p.preset != sumiya_core::ContentKind::Novel
            {
                p.fit = Fit::Page;
            }
        });
    }
    /// Facing pages are out of step by one: put them back.
    pub(super) fn shift_pairs(&mut self) {
        let Some(unit) = self.unit() else { return };
        let page = unit.first();
        let prefs = self.prefs.clone();
        let Some(book) = self.books.get_mut(&self.chapter) else {
            return;
        };
        if !book.alone.remove(&page) {
            if matches!(unit, Unit::Pair(..)) {
                book.alone.insert(page);
            } else if page == 0 && prefs.cover {
                // The cover joins the second page: whatever follows moves by one.
                let _ = book.alone.insert(1);
            } else {
                return;
            }
        }
        book.replan(&prefs);
        self.leaf = Leaf::Unit(book.plan.unit_of(page));
        self.lay(Some(Keep::Start));
    }
    /// Open a panel, or close the one that is open.
    pub(super) fn set_panel(&mut self, ui: &mut Ui, tx: &mut Tx, panel: Option<Panel>) {
        self.chrome.panel = if self.chrome.panel == panel {
            None
        } else {
            panel
        };
        self.picked.clear();
        match self.chrome.panel {
            Some(Panel::Chapters) => {
                self.load_list(ui);
                tx.scroll_to_instant("chapters-scroll", 0., self.list_place());
            }
            Some(Panel::Pages) => {
                self.warm_thumbs(self.reading_pages().map_or(0, |p| p.0));
                tx.scroll_to_instant("overview-scroll", 0., self.overview_place());
            }
            _ => {}
        }
    }
    pub(super) fn toggle_guided(&mut self, ui: &mut Ui) {
        self.change(ui, |p| {
            p.guided ^= true;
            if p.guided && p.layout == Mode::Strip {
                p.layout = Mode::Single;
                p.fit = Fit::Page;
            }
        });
    }
}

/// How specific a scope is.
fn rank(scope: Option<PreferenceScope>) -> u8 {
    match scope {
        None => 0,
        Some(PreferenceScope::Global) => 1,
        Some(PreferenceScope::Source(_)) => 2,
        Some(PreferenceScope::Manga(_)) => 3,
        Some(PreferenceScope::Chapter(_)) => 4,
    }
}
