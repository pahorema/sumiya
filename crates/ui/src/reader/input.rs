//! Hands on the page: pointer, wheel, fingers, pen and keys.
use super::compare::Rendition;
use super::{
    Reader, act,
    camera::Xy,
    gesture::{Meant, Roll, Zone, chained, swiped, zone},
};
use crate::{Ui, kit::*};
use rune::{
    Drag, GesturePhase, Key, KeyEvent, Live, MagnifyEvent, Phase, PointerButton, PointerEvent,
    WheelEvent,
};
use std::collections::HashMap;
use sumiya_core::{Ctl, DoubleClick, Fit, Mode, PageId, Priority, WheelAction};

/// A press may move this far, in points, and still be a click.
const SLOP: f32 = 4.;
/// The zoom while the button or the key is held.
const PEEK: f64 = 2.5;

/// What the hand is doing.
#[derive(Default)]
pub struct Hand {
    /// Last pointer travel in pixels. The camera may move when a chapter joins.
    grabbed: Option<Xy>,
    panned: bool,
    finger: bool,
    /// Time and remaining speed in points per second when the finger stopped a coast.
    caught: Option<(f64, Xy)>,
    moved: bool,
    /// How far a finger has pushed the page along the turning axis, in pixels.
    pub swipe: Option<f64>,
    /// The zoom to restore when the key or button is released.
    pub(super) peek: Option<f64>,
    /// When a click in the middle stops waiting for a second click.
    click: Option<f64>,
    /// A touch can complete a double tap only before the bars answered the first tap.
    second: bool,
    /// The pointer over the pages, in pixels of the area.
    pub pointer: Option<Xy>,
}
impl Hand {
    pub fn peeking(&self) -> bool {
        self.peek.is_some()
    }
    pub fn dragging(&self) -> bool {
        self.moved && self.grabbed.is_some()
    }
    pub fn touching(&self) -> bool {
        self.finger && self.grabbed.is_some()
    }
    /// A resize invalidates drag coordinates, not a click or a held zoom.
    pub fn cancel_drag(&mut self) {
        if self.moved {
            self.grabbed = None;
            self.swipe = None;
            self.caught = None;
            self.moved = false;
        }
    }
}

/// The magnifying glass.
pub struct Lens {
    pub on: bool,
    /// Pages made for the size they have under the glass.
    pub made: HashMap<PageId, Rendition>,
    pub at: Live<[f32; 2]>,
    /// Moves what is inside against the glass.
    pub inside: Live<[f32; 2]>,
}
impl Default for Lens {
    fn default() -> Self {
        Self {
            on: false,
            made: HashMap::new(),
            at: Live::new([-9999.; 2]),
            inside: Live::new([0.; 2]),
        }
    }
}

/// The transparent sheet over the pages that takes everything the hand does.
pub fn surface(r: &Reader) -> El {
    let room = r.laid_for.get();
    let stage = r.stage.borrow();
    let pans = stage.camera.overflows(0) || (stage.camera.overflows(1) && !stage.is_strip());
    let cursor = if r.hand.dragging() {
        Cursor::Grabbing
    } else if pans && !r.lens.on {
        Cursor::Grab
    } else {
        Cursor::Default
    };
    let reading = sumiya_i18n::t("page");
    let label = match r.pages_on_screen().zip(r.book().map(super::Book::pages)) {
        Some(((page, _), pages)) => sumiya_i18n::t_args(
            "reader-page",
            &[
                ("page", &(page + 1).to_string()),
                ("pages", &pages.to_string()),
            ],
        ),
        None => reading.into_owned(),
    };
    el().key("surface")
        .role("document")
        .label(label)
        .absolute(0., room.points(room.corner[1]))
        .size(room.points(room.area[0]), room.points(room.area[1]))
        .motion(rune::Spring::NONE)
        .cursor(cursor)
        .pointer_buttons([PointerButton::Middle])
        .on_drag(|ui: &mut Ui, d: &mut Drag, tx| act(ui, |r, ui| r.dragged(ui, tx, d)))
        .on_wheel(|ui: &mut Ui, e, tx| {
            ui.with::<Reader, _>(|r, ui| r.rolled(ui, tx, &e))
                .unwrap_or(false)
        })
        .on_magnify(|ui: &mut Ui, e, tx| {
            ui.with::<Reader, _>(|r, ui| r.pinched(ui, tx, &e))
                .unwrap_or(false)
        })
        .on_pointer_move_local(|ui: &mut Ui, e, tx| act(ui, |r, ui| r.hovered(ui, tx, &e)))
        .on_hover_change(|ui: &mut Ui, over, tx| {
            act(ui, |r, _| {
                if !over {
                    r.hand.pointer = None;
                    r.lens_follow();
                }
                tx.live_only();
            });
        })
        .on_secondary_press(|ui: &mut Ui, at, _| act(ui, |r, ui| r.page_menu(ui, at.x, at.y)))
        .on_long_press(|ui: &mut Ui, at, _| {
            act(ui, |r, ui| r.page_menu(ui, at.window_x, at.window_y))
        })
        .long_press_pointer_kinds([rune::PointerKind::Touch, rune::PointerKind::Pen])
        .on_button(|ui: &mut Ui, button, tx| match button {
            PointerButton::Back => {
                act(ui, |r, ui| r.retrace(ui, tx, true));
                true
            }
            PointerButton::Forward => {
                act(ui, |r, ui| r.retrace(ui, tx, false));
                true
            }
            _ => false,
        })
}

impl Reader {
    /// A point of the surface, in pixels.
    fn px(&self, x: f32, y: f32) -> Xy {
        let scale = self.laid_for.get().scale;
        [f64::from(x) * scale, f64::from(y) * scale]
    }

    // ── Dragging and clicking ────────────────────────────────────────────────────────
    fn dragged(&mut self, ui: &mut Ui, tx: &mut Tx, d: &Drag) {
        let at = self.px(d.x, d.y);
        self.hand.pointer = Some(at);
        if tx.button() == PointerButton::Middle {
            match d.phase {
                Phase::Down => self.peek(tx, true, at),
                Phase::Move => self.follow_peek(tx, at),
                Phase::Up => self.peek(tx, false, at),
            }
            return;
        }
        if d.touch() && self.lens.on {
            if d.phase == Phase::Down {
                self.touch();
                self.hand.click = None;
                self.stage.get_mut().camera.stop();
                tx.instant();
            } else {
                tx.live_only();
            }
            if d.phase == Phase::Up {
                self.hand.pointer = None;
            }
            self.lens_follow();
            return;
        }
        if let Some(compare) = &mut self.compare
            && compare.dragged(d, self.laid_for.get())
        {
            self.stale = true;
            return;
        }
        let scale = self.laid_for.get().scale;
        match d.phase {
            Phase::Down => {
                self.touch();
                let camera = &mut self.stage.get_mut().camera;
                self.hand.caught = if d.touch() {
                    self.hand.second = self.hand.click.take().is_some();
                    camera.coasting().map(|v| (d.time(), v.map(|s| s / scale)))
                } else {
                    None
                };
                if !camera.is_drifting() {
                    camera.stop();
                }
                self.hand.finger = d.touch();
                self.hand.grabbed = Some([0.; 2]);
                self.hand.moved = false;
                self.hand.panned = false;
                tx.live_only();
            }
            Phase::Move => {
                let Some(from) = self.hand.grabbed else {
                    return tx.live_only();
                };
                let slop = if d.touch() { SLOP * 2. } else { SLOP };
                let distance = d.dx.hypot(d.dy);
                if !self.hand.moved && distance <= slop {
                    return tx.live_only();
                }
                let first = !std::mem::replace(&mut self.hand.moved, true);
                let travel = self.px(d.dx, d.dy);
                self.hand.grabbed = Some(travel);
                let mut by = std::array::from_fn(|i| travel[i] - from[i]);
                let redraw = if d.touch() {
                    if first {
                        by = travel.map(|v| v * (1. - f64::from(slop) / f64::from(distance)));
                    }
                    self.pull(tx, by, travel, first)
                } else {
                    let stage = self.stage.get_mut();
                    stage.camera.pan(by.map(|v| -v));
                    stage.hold = None;
                    self.moving = true;
                    self.wake(tx);
                    first
                };
                if redraw {
                    tx.instant();
                } else {
                    tx.live_only();
                }
            }
            Phase::Up => self.dropped(ui, tx, d, at),
        }
    }
    /// Turn only if the drag began at the edge, never at the end of a pan.
    fn pull(&mut self, tx: &mut Tx, mut by: Xy, travel: Xy, first: bool) -> bool {
        let axis = usize::from(self.prefs.layout == Mode::Vertical);
        let mut redraw = false;
        let camera = &self.stage.get_mut().camera;
        // A little transverse travel is not a pan if there is nothing to scroll.
        let sideways = travel[axis].abs() > travel[1 - axis].abs();
        if self.hand.swipe.is_some()
            || !self.hand.panned
                && self.prefs.layout != Mode::Strip
                && (first || !camera.overflows(1 - axis))
                && sideways
        {
            let moved = match self.hand.swipe {
                Some(previous) => previous + by[axis],
                None if first => by[axis],
                None => travel[axis],
            };
            if !camera.overflows(axis) || camera.room(axis, moved < 0.) < 1. {
                self.hand.swipe = Some(moved);
                return self.slide(axis, moved);
            }
            // Pulling the sheet back through the edge resumes panning.
            self.hand.swipe = None;
            redraw = self.turn.take().is_some();
            by[axis] = moved;
        }
        let stage = self.stage.get_mut();
        let before = stage.camera.at();
        stage.camera.pan(by.map(|v| -v));
        if before != stage.camera.at() {
            self.hand.panned = true;
            stage.hold = None;
            self.moving = true;
            self.wake(tx);
        }
        redraw
    }
    fn dropped(&mut self, ui: &mut Ui, tx: &mut Tx, d: &Drag, at: Xy) {
        if self.hand.grabbed.take().is_none() {
            return tx.live_only();
        }
        let room = self.laid_for.get();
        let caught = self.hand.caught.take();
        let dragged = std::mem::take(&mut self.hand.moved);
        // Rune fits the last 60 ms of positions against their hardware timestamps.
        let speed = d.velocity().map(f64::from);
        if let Some(moved) = self.hand.swipe.take() {
            let axis = usize::from(self.prefs.layout == Mode::Vertical);
            let next = swiped(
                moved / room.scale,
                speed[axis],
                room.area[axis] / room.scale,
            );
            if let Some(next) = next.filter(|_| !d.cancelled()) {
                self.finger_turn(ui, tx, next != (axis == 0 && self.prefs.rtl));
            } else if let Some(turn) = &mut self.turn
                && turn.held
            {
                turn.held = false;
                self.wake(tx);
                tx.live_only();
            } else {
                tx.live_only();
            }
        } else if dragged {
            if !d.cancelled() && frame().motion {
                let speed = chained(speed.map(|v| -v), caught, d.time());
                self.stage.get_mut().camera.fling(
                    speed.map(|v| v * room.scale),
                    f64::from(ui.settings().reader.inertia),
                );
            }
            self.moving = true;
            self.wake(tx);
            if d.touch() {
                tx.live_only();
            }
        } else if caught.is_none() && !d.cancelled() {
            let clicks = if d.touch() && !self.hand.second {
                1
            } else {
                d.clicks
            };
            self.clicked(ui, tx, at, clicks, d.touch());
        } else {
            tx.live_only();
        }
    }
    fn clicked(&mut self, ui: &mut Ui, tx: &mut Tx, at: Xy, clicks: u32, finger: bool) {
        let area = self.laid_for.get().area;
        let vertical = self.prefs.layout == Mode::Vertical || self.is_strip();
        match zone(at, area, self.prefs.zones, vertical, self.prefs.rtl) {
            Zone::Turn(forward) if finger => self.finger_turn(ui, tx, forward),
            Zone::Turn(forward) => self.turn_page(ui, tx, forward),
            Zone::Middle if clicks >= 2 => {
                self.hand.click = None;
                self.double_clicked(ui, tx, at);
            }
            Zone::Middle if ui.settings().reader.double_click == DoubleClick::None => {
                self.toggle_bars()
            }
            Zone::Middle => {
                // One click shows the bars, unless it is the first of two.
                let wait = tx.double_click_interval().min(0.3);
                self.hand.click = Some(self.clock.max(tx.clock()) + wait);
                tx.wake_after(std::time::Duration::from_secs_f64(wait));
                tx.live_only();
            }
        }
    }
    fn double_clicked(&mut self, ui: &mut Ui, tx: &mut Tx, at: Xy) {
        match ui.settings().reader.double_click {
            DoubleClick::Zoom => {
                let zoomed = self.stage.get_mut().camera.zoom() > 1.05;
                self.zoom_to(tx, if zoomed { 1. } else { 2. }, at);
            }
            DoubleClick::Fullscreen => tx.toggle_full_screen(),
            DoubleClick::FitWidth => {
                self.change(ui, |p| {
                    p.fit = if p.fit == Fit::Width {
                        Fit::Page
                    } else {
                        Fit::Width
                    }
                });
            }
            DoubleClick::None => {}
        }
    }
    /// A single click has been alone long enough. True when it did something.
    pub(super) fn click_due(&mut self) -> bool {
        match self.hand.click {
            Some(due) if self.clock >= due => {
                self.hand.click = None;
                self.toggle_bars();
                true
            }
            _ => false,
        }
    }

    // ── Wheel and fingers ────────────────────────────────────────────────────────────
    fn rolled(&mut self, ui: &mut Ui, tx: &mut Tx, e: &WheelEvent) -> bool {
        if e.cancelled {
            return false;
        }
        self.touch();
        self.chrome.moved = self.clock;
        let at = self.px(e.x, e.y);
        self.hand.pointer = Some(at);
        let scale = self.laid_for.get().scale;
        let by = [f64::from(e.dx) * scale, f64::from(e.dy) * scale];
        if self.lens.on && e.mods.shift {
            let step = if e.dx + e.dy > 0. { 20 } else { -20 };
            ui.change(|s| {
                s.reader.lens_size = s
                    .reader
                    .lens_size
                    .saturating_add_signed(step)
                    .clamp(120, 640)
            });
            return true;
        }
        if let Some(compare) = &mut self.compare
            && compare.moved(by, &self.laid_for.get())
        {
            self.stale = true;
            return true;
        }
        let around = if ui.settings().reader.zoom_at_pointer {
            at
        } else {
            self.middle()
        };
        if (e.mods.cmd || e.mods.ctrl) && !e.touch {
            let factor = match e.ticks.filter(|_| !e.precise) {
                Some(ticks) => 1.2f64.powf(f64::from(ticks)),
                None => (by[1] / scale / 200.).exp(),
            };
            self.zoom_by(tx, factor, around);
            tx.live_only();
            return true;
        }
        if e.touch {
            // Two fingers on the glass hold the page.
            let camera = &mut self.stage.get_mut().camera;
            camera.pan([-by[0], -by[1]]);
            self.moving = true;
            tx.live_only();
            self.wake(tx);
            return true;
        }
        let strip = self.is_strip();
        let action = match ui.settings().reader.wheel {
            WheelAction::Zoom => WheelAction::Zoom,
            _ if strip => WheelAction::Scroll,
            action => action,
        };
        let speed = f64::from(ui.settings().reader.scroll_speed);
        let roll = Roll {
            by,
            ticks: e
                .ticks
                .filter(|_| !e.precise)
                .map(f64::from)
                .or(e.ticks_x.filter(|_| !e.precise).map(f64::from)),
            smooth: e.precise,
            began: e.phase == GesturePhase::Began,
        };
        let rtl = self.prefs.rtl;
        let camera = &self.stage.get_mut().camera;
        let meant = self.wheel.feed(
            self.clock.max(tx.clock()),
            roll,
            action,
            rtl,
            |axis, forward| camera.room(axis, forward),
        );
        match meant {
            Meant::Scroll(by) => {
                let by = [-by[0] * speed, -by[1] * speed];
                let smooth = if roll.smooth { 0. } else { self.smoothness(ui) };
                let camera = &mut self.stage.get_mut().camera;
                if smooth > 0. && !camera.is_drifting() {
                    camera.glide(by, smooth);
                } else {
                    camera.pan(by);
                }
                self.moving = true;
                tx.live_only();
                self.wake(tx);
            }
            Meant::Turn(forward) => self.turn_page(ui, tx, forward),
            Meant::Zoom(factor) => {
                self.zoom_by(tx, factor, around);
                tx.live_only();
            }
            Meant::Nothing => tx.live_only(),
        }
        true
    }
    fn pinched(&mut self, ui: &mut Ui, tx: &mut Tx, e: &MagnifyEvent) -> bool {
        if e.cancelled {
            return false;
        }
        let at = if ui.settings().reader.zoom_at_pointer || !e.wheel {
            self.px(e.x, e.y)
        } else {
            self.middle()
        };
        if self.lens.on && e.wheel {
            let factor = 1. + e.delta;
            ui.change(|s| s.reader.lens_zoom = (s.reader.lens_zoom * factor).clamp(1.25, 8.));
            return true;
        }
        if let Some(compare) = &mut self.compare
            && compare.zoomed(f64::from(1. + e.delta))
        {
            self.stale = true;
            return true;
        }
        if e.delta == 0. {
            tx.live_only();
            return true;
        }
        self.guided.leave_frame();
        let smooth = e.wheel && frame().motion;
        self.stage
            .get_mut()
            .camera
            .zoom_by(f64::from(1. + e.delta), at, smooth);
        self.zoomed(tx);
        tx.live_only();
        true
    }
    fn hovered(&mut self, ui: &mut Ui, tx: &mut Tx, e: &PointerEvent) {
        let room = self.laid_for.get();
        self.hand.pointer = Some(self.px(e.x, e.y));
        self.chrome.moved = self.clock;
        self.lens_follow();
        let height = room.points(room.size[1]);
        let y = e.window_y;
        if !self.near_edges(ui, y, height) {
            tx.live_only();
        }
        if self.chrome.cursor_off || self.chrome.linger != [0.; 2] {
            self.wake(tx);
        }
    }

    // ── Holding to zoom ──────────────────────────────────────────────────────────────
    /// Zoom in while something is held, and go back when it is let go.
    pub(super) fn peek(&mut self, tx: &mut Tx, on: bool, at: Xy) {
        let camera = &mut self.stage.get_mut().camera;
        match (on, self.hand.peek) {
            (true, None) => {
                self.hand.peek = Some(camera.zoom());
                camera.zoom_by(PEEK, at, frame().motion);
            }
            (false, Some(zoom)) => {
                self.hand.peek = None;
                camera.zoom_to(zoom, at, frame().motion);
            }
            _ => return,
        }
        self.zoomed(tx);
    }
    /// While zoomed by holding, the pointer looks around: at the edge of the window it
    /// shows the edge of the page.
    fn follow_peek(&mut self, tx: &mut Tx, at: Xy) {
        if self.hand.peek.is_none() {
            return;
        }
        let stage = self.stage.get_mut();
        if !stage.camera.is_zooming() {
            let area = stage.room.area;
            let to: Xy = std::array::from_fn(|i| {
                let whole = stage.camera.room(i, true) + stage.camera.room(i, false);
                whole * (at[i] / area[i].max(1.)).clamp(0., 1.)
            });
            if !stage.is_strip() {
                stage.camera.jump(to);
            }
        }
        self.moving = true;
        tx.live_only();
        self.wake(tx);
    }

    // ── Lens ─────────────────────────────────────────────────────────────────────────
    pub(super) fn toggle_lens(&mut self) {
        self.lens.on ^= true;
        self.lens.made.clear();
        self.stale = true;
        self.lens_follow();
    }
    /// Put the glass over the pointer and the right piece of the page inside it.
    pub(super) fn lens_follow(&mut self) {
        if !self.lens.on {
            return;
        }
        let room = self.laid_for.get();
        let Some(at) = self.hand.pointer else {
            self.lens.at.set([-9999.; 2]);
            return;
        };
        let (size, power) = self.glass.get();
        let half = f64::from(size) / 2.;
        let (x, y) = (room.points(at[0]), room.points(at[1]));
        let snap = |v: f64| ((v * room.scale).round() / room.scale) as f32;
        self.lens
            .at
            .set([snap(f64::from(x) - half), snap(f64::from(y) - half)]);
        let stage = self.stage.get_mut();
        let corner = stage.camera.corner();
        let origin = stage.origin() * stage.camera.scale();
        // The point under the pointer stays in the middle of the glass.
        let inside: [f32; 2] = std::array::from_fn(|i| {
            let from = at[i] - corner[i] - if i == 1 { origin } else { 0. };
            snap(half - from / room.scale * f64::from(power))
        });
        self.lens.inside.set(inside);
    }

    /// Under the glass, too, a page is made for exactly the size it has. The whole picture
    /// scaled by the GPU stands in until then, and beyond what is reasonable.
    pub(super) fn polish_lens(&mut self, ui: &Ui) {
        const MOST: u64 = 48_000_000;
        if !self.lens.on {
            return;
        }
        let power = f64::from(self.glass.get().1);
        let stage = self.stage.borrow();
        let trim = self.prefs.style.crop;
        let wanted = || {
            stage
                .sheet
                .pages
                .iter()
                .filter(|p| p.columns.is_none() && stage.is_seen(p))
                .map(|p| {
                    (
                        p.page,
                        ((p.w * power).round() as u32, (p.h * power).round() as u32),
                    )
                })
                .filter(|(_, (w, h))| u64::from(*w) * u64::from(*h) <= MOST)
        };
        self.lens.made.retain(|page, m| {
            m.trim == trim
                && wanted().any(|p| p == (*page, m.size))
                && m.factor
                    == if self.original {
                        None
                    } else {
                        self.engine.enhancement_key(*page)
                    }
        });
        if self.settle.is_some() || self.moving {
            return;
        }
        for (page, size) in wanted() {
            if self.lens.made.contains_key(&page) || !self.is_ready(page) {
                continue;
            }
            let factor = self.shown_factor(page);
            let (engine, id) = (self.engine.clone(), self.ctx.page);
            let cancel = self.ctx.scope.child_token();
            let ctl = Ctl::new(Priority::Visible).cancel_with(cancel.clone());
            self.lens.made.insert(
                page,
                Rendition {
                    size,
                    trim,
                    factor,
                    image: None,
                    cancel: cancel.clone(),
                },
            );
            ui.work(
                &cancel.clone(),
                async move { engine.enlarged(page, trim, factor, size, &ctl).await },
                move |ui, made, _| {
                    if cancel.is_cancelled() {
                        return;
                    }
                    ui.with_page::<Self, _>(id, |r, _| {
                        if let (Ok(image), Some(slot)) = (made, r.lens.made.get_mut(&page)) {
                            slot.image = Some(image);
                        }
                    });
                },
            );
        }
    }

    // ── Keys ─────────────────────────────────────────────────────────────────────────
    pub(super) fn pressed_key(&mut self, ui: &mut Ui, key: &KeyEvent, tx: &mut Tx) -> bool {
        self.touch();
        if key.key != Key::Escape {
            return false;
        }
        if self.go_field.take().is_some() || self.close_something(tx) {
            return true;
        }
        if ui.can_go(false) {
            ui.step(false);
        } else if let Some(book) = self.book() {
            let manga = book.open.manga.id;
            ui.desk()
                .put(move |ui, _| ui.go(crate::Route::Manga(manga)));
        }
        true
    }
    /// Close the topmost thing the reader opened. False when there was nothing.
    pub(super) fn close_something(&mut self, tx: &mut Tx) -> bool {
        if self.chrome.panel.take().is_some() {
            return true;
        }
        if self.compare.take().is_some() {
            self.stale = true;
            return true;
        }
        if self.lens.on {
            self.toggle_lens();
            return true;
        }
        if self.advance.is_some() {
            self.stop_advance();
            return true;
        }
        if self.chrome.present {
            self.present(tx, false);
            return true;
        }
        if self.full.get() {
            tx.set_full_screen(false);
            return true;
        }
        false
    }
    pub(super) fn released_key(&mut self, tx: &mut Tx) -> bool {
        if !self.hand.peeking() || tx.button() == PointerButton::Middle {
            return false;
        }
        let at = self.hand.pointer.unwrap_or_else(|| self.middle());
        self.peek(tx, false, at);
        true
    }
}
