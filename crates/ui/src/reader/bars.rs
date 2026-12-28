//! The bars, the slider with its previews, and what comes and goes by itself.
use super::{
    Aim, Panel, Reader, act, dock, draw::Bars, gesture::Advance, nav::Leaf, stage::Room,
    thumbs::TALL, top,
};
use crate::{Ui, kit::*, overlay};
use rune::{PointerMode, TextEdit};
use std::time::Duration;
use sumiya_core::{Fit, MarkKind, Mode, PageId, Timestamp};
use sumiya_i18n::{t, t_args};
use sumiya_services::reading::Enhanced;

/// Seconds a bar stays after the pointer has left it.
const LINGER: f64 = 0.7;
/// Seconds without a movement before the pointer hides over the pages.
const STILL: f64 = 2.5;
const CLOCK: rune::WakeKey = rune::WakeKey::new(0x5ead);
const GAUGES: rune::WakeKey = rune::WakeKey::new(0x5eae);
/// Below this width the bars keep only what is needed all the time.
const SLIM: f32 = 1020.;
pub const MODES: [(&str, &Icon, &str); 4] = [
    ("single", &icons::PAGE_SINGLE, "mode-single"),
    ("vertical", &icons::PAGE_VERTICAL, "mode-vertical"),
    ("double", &icons::PAGE_DOUBLE, "mode-double"),
    ("strip", &icons::PAGE_STRIP, "mode-strip"),
];

/// One wall-clock wake covers both facts. No work on intervening frames.
#[derive(Default)]
pub(super) struct Facts {
    minute: String,
    battery: Option<(u8, bool)>,
    clock_due: Option<i64>,
    power_due: Option<i64>,
    #[cfg(target_os = "android")]
    plug: Option<Plug>,
}

#[cfg(target_os = "android")]
struct Plug {
    cancel: sumiya_core::CancellationToken,
    changed: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(target_os = "android")]
impl Drop for Plug {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Facts {
    pub(super) fn refresh(&mut self) {
        self.clock_due = None;
        self.power_due = None;
        #[cfg(target_os = "android")]
        {
            self.plug = None;
        }
    }

    fn next(&self) -> Option<i64> {
        match (self.clock_due, self.power_due) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn update(
        &mut self,
        tx: &mut Tx,
        clock: bool,
        battery: bool,
        mobile: bool,
        power: impl FnOnce() -> sumiya_platform::Power,
    ) -> bool {
        let now = tx.unix_ms();
        let before = self.next();
        let mut dirty = false;
        if !clock {
            self.clock_due = None;
        } else if self.clock_due.is_none_or(|due| now >= due) {
            let time = Timestamp(now.div_euclid(1000));
            let minute = sumiya_i18n::time(time);
            dirty |= self.minute != minute;
            self.minute = minute;
            self.clock_due = Some(now.saturating_add(60_000 - now.rem_euclid(60_000)));
        }
        if !battery {
            self.power_due = None;
        } else if self.power_due.is_none_or(|due| now >= due) {
            let power = power();
            let level = power
                .battery
                .map(|b| (b, power.charging || !power.on_battery));
            dirty |= if mobile {
                self.battery.map(|b| b.0) != level.map(|b| b.0)
            } else {
                self.battery != level
            };
            self.battery = level;
            self.power_due = Some(if mobile {
                self.clock_due.unwrap_or_else(|| now.saturating_add(60_000))
            } else {
                now.saturating_add(30_000)
            });
        }
        let next = self.next();
        if next != before {
            if let Some(deadline) = next {
                tx.wake_at_unix_key(CLOCK, deadline);
            } else {
                cancel_clock(tx);
            }
        }
        dirty
    }
}

pub(crate) fn cancel_clock(tx: &mut Tx) {
    tx.cancel_wake(CLOCK);
}

pub(crate) fn clock_changed(ui: &mut Ui, _: rune::ClockChangeKind, tx: &mut Tx) {
    tx.live_only();
    ui.enter(tx.window_key());
    if tx.window_visible() && ui.screen::<Reader>().is_some_and(|r| r.wants_clock(ui)) {
        if ui.settings().reader.show_clock {
            ui.app.refresh_time_zone();
        }
        act(ui, |r, _| r.reset_clock());
        tx.request_poll();
    }
}

// ── What happens by itself ───────────────────────────────────────────────────────────
impl Reader {
    pub(crate) fn reset_clock(&mut self) {
        self.chrome.facts.refresh();
    }
    pub(crate) fn wants_clock(&self, ui: &Ui) -> bool {
        let reader = &ui.settings().reader;
        if !(reader.show_clock || reader.show_battery)
            || self.chrome.present
            || self.book().is_none()
        {
            return false;
        }
        let bars = self.bars(ui);
        let mobile = frame().mobile;
        !bars.bottom || bars.top && !mobile
    }

    /// Clicks that were waiting, bars that hide, the clock, automatic advance. True when
    /// something on screen changed.
    pub(super) fn timers(&mut self, ui: &mut Ui, tx: &mut Tx, dt: f64, passed: f64) -> bool {
        let now = self.clock;
        let mut dirty = self.click_due();
        for i in 0..2 {
            if self.chrome.near[i] && self.chrome.linger[i] > 0. {
                if now >= self.chrome.linger[i] {
                    self.chrome.near[i] = false;
                    self.chrome.linger[i] = 0.;
                    dirty = true;
                } else {
                    tx.wake_after(Duration::from_secs_f64(self.chrome.linger[i] - now));
                }
            }
        }
        dirty |= self.pad_tick(ui, tx, dt);
        dirty |= self.advance_tick(ui, tx, passed);
        self.hide_pointer(ui, tx);

        if ui.settings().diagnostics.overlay {
            tx.wake_after_key(GAUGES, Duration::from_millis(500));
            if now - self.gauged > 0.45 {
                self.gauged = now;
                dirty = true;
            }
        }
        let reader = &ui.settings().reader;
        let (clock, battery) = (reader.show_clock, reader.show_battery);
        if !self.wants_clock(ui) {
            if self.chrome.facts.next().is_some() {
                self.reset_clock();
            }
            return dirty;
        }
        let mobile = frame().mobile;
        #[cfg(target_os = "android")]
        if battery {
            let facts = &mut self.chrome.facts;
            let plug = facts.plug.get_or_insert_with(|| {
                let cancel = self.ctx.scope.child_token();
                let changed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let signal = changed.clone();
                let desk = self.desk.clone();
                self.app.watch_reader_power(cancel.clone(), move || {
                    signal.store(true, std::sync::atomic::Ordering::Release);
                    desk.wake();
                });
                Plug { cancel, changed }
            });
            if plug
                .changed
                .swap(false, std::sync::atomic::Ordering::AcqRel)
            {
                facts.power_due = None;
            }
        }
        dirty
            | self
                .chrome
                .facts
                .update(tx, clock, battery, mobile, || ui.app.conditions().power)
    }
    /// Over a page read without bars, a pointer that rests is in the way.
    fn hide_pointer(&mut self, ui: &Ui, tx: &mut Tx) {
        let away = !self.bars(ui).fixed;
        let resting = away
            && frame().hover
            && self.hand.pointer.is_some()
            && !self.lens.on
            && self.chrome.panel.is_none()
            && !self.hand.dragging()
            && !ui.window().overlays.busy();
        if !resting {
            if self.chrome.cursor_off {
                self.chrome.cursor_off = false;
                tx.set_pointer_mode(PointerMode::FREE);
            }
            return;
        }
        let left = self.chrome.moved + STILL - self.clock;
        if left > 0. {
            if std::mem::take(&mut self.chrome.cursor_off) {
                tx.set_pointer_mode(PointerMode::FREE);
            }
            tx.wake_after(Duration::from_secs_f64(left));
        } else if !self.chrome.cursor_off && !ui.headless {
            self.chrome.cursor_off = true;
            tx.set_pointer_mode(PointerMode::hidden());
        }
    }
    /// The pointer moved to this height of the window. True when a bar has to appear.
    pub(super) fn near_edges(&mut self, ui: &Ui, y: f32, height: f32) -> bool {
        // A finger has no place where it rests.
        if self.bars(ui).fixed || !frame().hover {
            return false;
        }
        let mut changed = false;
        for (i, near) in [y < top() + 6., y > height - dock() - 6.]
            .into_iter()
            .enumerate()
        {
            if near && !self.chrome.near[i] {
                self.chrome.near[i] = true;
                changed = true;
            }
            self.chrome.linger[i] = if near {
                0.
            } else if self.chrome.near[i] && self.chrome.linger[i] == 0. {
                self.clock + LINGER
            } else {
                self.chrome.linger[i]
            };
        }
        changed
    }
    /// A click in the middle of the page.
    pub(super) fn toggle_bars(&mut self) {
        if self.chrome.present {
            return;
        }
        if self.chrome.tucked {
            self.chrome.tucked = false;
            self.chrome.shown = false;
        } else if self.full.get() || self.away {
            self.chrome.shown ^= true;
            self.chrome.near = [false; 2];
        } else {
            self.chrome.tucked = true;
        }
    }

    // ── Automatic advance ────────────────────────────────────────────────────────────
    pub(super) fn toggle_advance(&mut self) {
        if self.advance.is_some() {
            self.stop_advance();
        } else {
            self.advance = Some(Advance::new());
            self.moving = true;
        }
    }
    pub(super) fn stop_advance(&mut self) {
        self.advance = None;
        let camera = &mut self.stage.get_mut().camera;
        if camera.is_drifting() {
            camera.stop();
        }
        self.note();
    }
    pub(super) fn pause_advance(&mut self) {
        if let Some(advance) = &mut self.advance {
            advance.paused ^= true;
        }
        self.moving = true;
    }
    pub(super) fn pace_advance(&mut self, ui: &mut Ui, faster: bool) {
        let strip = self.is_strip();
        ui.change(|s| {
            if strip {
                s.reader.advance_speed =
                    (s.reader.advance_speed * if faster { 1.2 } else { 1. / 1.2 }).round();
            } else {
                s.reader.advance_seconds =
                    (s.reader.advance_seconds + if faster { -1. } else { 1. }).max(1.);
            }
        });
        self.moving = true;
    }
    fn advance_tick(&mut self, ui: &mut Ui, tx: &mut Tx, passed: f64) -> bool {
        let Some(advance) = &mut self.advance else {
            return false;
        };
        // Nobody reads through a menu or behind another window.
        let held = advance.paused
            || self.hand.touching()
            || !self.focused && !ui.headless
            || self.chrome.panel.is_some()
            || ui.window().overlays.busy();
        let strip = self.prefs.layout == Mode::Strip;
        let camera = &mut self.stage.get_mut().camera;
        if held {
            if camera.is_drifting() {
                camera.stop();
            }
            return false;
        }
        if strip {
            if camera.room(1, true) < 1. {
                if camera.is_drifting() {
                    camera.stop();
                }
                if self.goal.is_some() {
                    return false;
                }
                if self.prefs.continuous
                    && let Some(next) = self.sides().next
                    && !self.books.contains_key(&next)
                {
                    self.go(ui, tx, next, Aim::First);
                    return true;
                }
                self.stop_advance();
                return true;
            }
            let speed = f64::from(ui.settings().reader.advance_speed) * self.laid_for.get().scale;
            // After a hand has moved the strip it goes on by itself.
            if !camera.is_moving() || camera.is_drifting() {
                camera.drift([0., speed]);
                self.moving = true;
                tx.wake_after(Duration::ZERO);
                // One tall page alone can take longer than the reading idle limit.
                if advance.step(passed.min(0.25), 30.) {
                    self.told = None;
                    self.note();
                }
            }
            return false;
        }
        if self.goal.is_some() || self.turn.is_some() {
            return false;
        }
        let stay = f64::from(ui.settings().reader.advance_seconds);
        let due = advance.step(passed.min(0.25), stay);
        self.advance_left
            .set((1. - advance.spent / stay.max(0.1)) as f32);
        tx.wake_after(Duration::from_millis(33));
        if due {
            if self.leaf == Leaf::End {
                self.stop_advance();
            } else {
                self.turn_page(ui, tx, true);
            }
        }
        due
    }

    pub(super) fn present(&mut self, tx: &mut Tx, on: bool) {
        self.chrome.present = on;
        self.chrome.panel = None;
        self.chrome.shown = false;
        tx.set_full_screen(on);
    }
    pub(super) fn toggle_original(&mut self) {
        let Some((first, last)) = self.pages_on_screen() else {
            return;
        };
        let chapter = self.chapter;
        let pages = (first..=last).map(|i| PageId::new(chapter, i));
        self.compare = None;
        self.lens.made.clear();
        let better = |page| match self.engine.view(page).map(|v| v.enhanced) {
            None | Some(Enhanced::None) => false,
            Some(Enhanced::Failed(_)) if frame().mobile => {
                self.engine.retry(page);
                false
            }
            _ => true,
        };
        if pages.clone().any(better) {
            self.original ^= true;
        } else {
            // Nothing was made for these pages by itself: the reader wants it now.
            self.original = false;
            for page in pages {
                self.asked.insert(page, true);
            }
        }
        self.stale = true;
        self.drawn.clear();
    }

    // ── Going to a page by its number ────────────────────────────────────────────────
    pub(super) fn ask_page(&mut self, tx: &mut Tx) {
        self.go_field = Some(TextEdit::new(""));
        tx.focus_when_shown("go-page", false);
    }
    fn go_to_typed(&mut self, ui: &mut Ui, tx: &mut Tx) {
        let Some(field) = self.go_field.take() else {
            return;
        };
        let Some(pages) = self.book().map(super::Book::pages) else {
            return;
        };
        if let Ok(page) = field.text.trim().parse::<u32>()
            && pages > 0
        {
            self.jump(ui, tx, self.chapter, Aim::Page(page.clamp(1, pages) - 1));
        }
    }
}

// ── How it looks ─────────────────────────────────────────────────────────────────────
impl Reader {
    pub(super) fn chrome_layers(
        &self,
        ui: &Ui,
        cx: &mut Cx<Ui>,
        bars: Bars,
        room: Room,
    ) -> Vec<El> {
        let f = frame();
        let mut out = Vec::new();
        let reader = &ui.settings().reader;
        if !bars.bottom && !self.chrome.present && self.book().is_some() {
            if reader.show_progress_line {
                out.push(self.progress_line(f.w));
            }
            if let Some(number) = self.page_number(ui) {
                out.push(number);
            }
        }
        if self.is_open(Panel::Pages) {
            out.push(self.overview());
        }
        if bars.bottom {
            if !f.landscape() {
                out.push(self.dock(ui).transition(if bars.fixed {
                    rune::Transition::none()
                } else {
                    transition(false)
                }));
            }
            if let Some(preview) = self.preview(cx) {
                out.push(preview);
            }
        }
        if bars.top {
            out.push(self.top_bar(ui).transition(if bars.fixed {
                rune::Transition::none()
            } else {
                transition(false)
            }));
        }
        match self.chrome.panel {
            Some(Panel::Options) => out.push(self.options(ui)),
            Some(Panel::Chapters) => out.push(self.chapters_panel()),
            _ => {}
        }
        if self.advance.is_some() {
            out.push(self.advance_pill(ui, bars));
        }
        if let Some(guide) = self.guide_pill(bars) {
            out.push(guide);
        }
        if self.goal.is_some_and(|g| self.clock - g.since > 0.15) && self.book().is_some() {
            out.push(working(f.w, if bars.top { top() } else { 0. }));
        }
        if self.go_field.is_some() {
            out.push(self.go_panel(bars));
        }
        if ui.settings().diagnostics.overlay {
            out.push(self.gauges(room));
        }
        out
    }

    /// How the reader is doing, for those who asked to see it. Plain figures with the
    /// names they have in the log, the same in every language.
    fn gauges(&self, room: Room) -> El {
        use sumiya_diagnostics::Metric;
        let mib = |bytes: u64| bytes as f64 / (1 << 20) as f64;
        let (ram, gpu) = (self.engine.memory(), sumiya_renderer::Textures::stats());
        let mut lines: Vec<String> = [
            Metric::PageTurn,
            Metric::PageReady,
            Metric::Decode,
            Metric::Prepare,
            Metric::Upload,
        ]
        .iter()
        .map(|m| {
            let s = m.summary();
            format!(
                "{:<18} {:>4}×  p50 {:>7.2}  p95 {:>7.2}  max {:>7.2} ms",
                m.name(),
                s.count,
                s.p50_ms,
                s.p95_ms,
                s.max_ms
            )
        })
        .collect();
        lines.push(format!(
            "ram   {:>4} pages  {:>6.0} / {:.0} MiB",
            ram.entries,
            mib(ram.bytes),
            mib(ram.budget)
        ));
        lines.push(format!(
            "gpu   {:>4} tex    {:>6.0} / {:.0} MiB",
            gpu.resident,
            mib(gpu.resident_bytes),
            mib(gpu.budget)
        ));
        lines.push(format!(
            "view  {:.0}×{:.0} px  scale {}  wanted {}",
            room.area[0],
            room.area[1],
            room.scale,
            self.wanted.len()
        ));
        let c = p();
        let mut sheet = col()
            .key("gauges")
            .absolute(10., room.points(room.corner[1]) + 10.)
            .px(10.)
            .py(8.)
            .gap(2.)
            .radius(4.)
            .fill(c.rail.alpha(0.9))
            .inert()
            .a11y_hidden();
        for line in lines {
            sheet = sheet
                .child(label(line, mono(11.).lh((15. * frame().text).round()), c.ink2).nowrap());
        }
        sheet
    }

    /// `3` or `3–4`, as printed on the pages.
    pub(super) fn page_label(&self) -> String {
        let goal = self.goal.and_then(|_| {
            let pages = self.goal_pages();
            Some((pages.first()?.index, pages.last()?.index))
        });
        let slider = self.chrome.slider.filter(|s| s.1).map(|s| (s.0, s.0));
        let pair = self.prefs.layout == Mode::Double;
        match slider
            .or(goal.filter(|_| !self.is_strip()))
            .or(self.reading_pages())
        {
            Some((a, b)) if pair && b > a => format!("{}–{}", a + 1, b + 1),
            Some((a, _)) => (a + 1).to_string(),
            None => "–".to_owned(),
        }
    }
    /// The pages being read: in a strip the one at the reading line, not every page that
    /// shows a corner.
    pub(super) fn reading_pages(&self) -> Option<(u32, u32)> {
        match self.leaf {
            Leaf::Unit(page) if self.is_strip() => Some((page, page)),
            Leaf::End => self
                .book()
                .and_then(|b| b.pages().checked_sub(1))
                .map(|p| (p, p)),
            Leaf::Unit(_) => self.pages_on_screen(),
        }
    }
    fn progress(&self) -> f32 {
        let pages = self.book().map_or(0, super::Book::pages);
        let at = self.reading_pages().map_or(0, |(_, last)| last + 1);
        if pages == 0 {
            0.
        } else {
            at as f32 / pages as f32
        }
    }
    fn progress_line(&self, w: f32) -> El {
        let done = w * self.progress();
        let mut line = el()
            .key("progress-line")
            .pin(Some(0.), None, None, Some(0.))
            .size(w, 2.)
            .inert()
            .a11y_hidden()
            .motion(rune::tok::motion::GLIDE);
        let run = el()
            .absolute(if self.prefs.rtl { w - done } else { 0. }, 0.)
            .size(done, 2.)
            .fill(p().accent);
        line = line.child(run);
        line
    }
    /// With the bars away a quiet mark says where the reader is.
    fn page_number(&self, ui: &Ui) -> Option<El> {
        let c = p();
        let reader = &ui.settings().reader;
        let mut parts = Vec::new();
        if reader.show_page {
            parts.push(format!(
                "{} / {}",
                self.page_label(),
                self.book().map_or(0, super::Book::pages)
            ));
        }
        if reader.show_clock && !self.chrome.facts.minute.is_empty() {
            parts.push(self.chrome.facts.minute.clone());
        }
        if let Some((level, _)) = self.chrome.facts.battery.filter(|_| reader.show_battery) {
            parts.push(sumiya_i18n::percent(f64::from(level) / 100.));
        }
        if parts.is_empty() {
            return None;
        }
        let mut mark = row()
            .h(24.)
            .px(10.)
            .gap(12.)
            .center()
            .radius(3.)
            .fill(c.rail.alpha(0.8));
        for part in parts {
            mark = mark.child(label(part, figures(13.5, 600.), c.ink2).nowrap());
        }
        Some(
            row()
                .key("page-number")
                .pin(Some(0.), None, Some(0.), Some(frame().safe[2] + 10.))
                .justify_center()
                .inert()
                .transition(transition(false))
                .child(mark),
        )
    }

    /// Bars that hide say when the pointer leaves them.
    fn hovering(bar: El, i: usize) -> El {
        bar.on_hover_change(move |ui: &mut Ui, over, tx| {
            act(ui, |r, _| {
                r.chrome.linger[i] = if over { 0. } else { r.clock + LINGER };
                r.chrome.moved = r.clock;
                if over {
                    r.hand.pointer = None;
                }
                if !over {
                    tx.wake_after(Duration::from_secs_f64(LINGER));
                }
            });
            tx.live_only();
        })
    }

    fn top_bar(&self, ui: &Ui) -> El {
        let c = p();
        let f = frame();
        let reader = &ui.settings().reader;
        let slim = f.w < SLIM;
        let mut bar = row()
            .key("reader-top")
            .role("toolbar")
            .label(t("shortcuts-reader"))
            .absolute(0., 0.)
            .w_full()
            .h(top())
            .pt(f.safe[0])
            .pl(f.safe[3] + touch(8., 4.))
            .pr(f.safe[1] + (f.trailing + 8.).max(touch(10., 4.)))
            .gap(4.)
            .center_y()
            .fill(c.rail)
            .border_sides([0., 0., 1., 0.], c.line)
            .window_drag()
            .child(tool("reader-back", &icons::BACK, t("back"), |ui, _| {
                if ui.can_go(false) {
                    ui.step(false)
                } else {
                    ui.start(crate::Route::Home)
                }
            }));
        let Some(book) = self.book() else {
            return bar.child(el().grow(1.).h_full().window_drag());
        };
        let title = &book.open.manga.title;
        let chapter = &book.open.chapter.title;
        let distinct = !chapter.trim().is_empty() && chapter != title;
        // The names open the list of chapters: that is what one looks for there.
        let mut names = row()
            .key("reader-names")
            .role("button")
            .label(if distinct {
                format!("{title}, {chapter}")
            } else {
                title.clone()
            })
            .has_popup(rune::HasPopup::Dialog)
            .expanded(self.is_open(Panel::Chapters))
            .focusable(true)
            .no_window_drag()
            .shrink()
            .min_w(0.)
            .h(touch(32., 44.))
            .px(9.)
            .gap(9.)
            .center_y()
            .radius(4.)
            .fill(if self.is_open(Panel::Chapters) {
                c.accent_soft
            } else {
                Color::TRANSPARENT
            })
            .hover(c.hover)
            .press(c.press)
            .cursor(Cursor::Pointer)
            .on_press(|ui: &mut Ui, tx: &mut Tx| {
                act(ui, |r, ui| r.set_panel(ui, tx, Some(Panel::Chapters)))
            });
        if f.mobile && reader.show_chapter && distinct {
            names = names.child(
                col()
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .gap(2.)
                    .child(label(title.clone(), body(14., 620.), c.ink).truncate())
                    .child(label(chapter.clone(), body(12., 500.), c.ink2).truncate()),
            );
        } else if !slim || !reader.show_chapter || !distinct {
            names = names.child(
                label(title.clone(), body(13.5, 600.), c.ink)
                    .shrink()
                    .truncate(),
            );
        }
        if !f.mobile && reader.show_chapter && distinct {
            if !slim {
                names = names.child(el().size(1., 14.).fill(c.line_strong).a11y_hidden());
            }
            names = names.child(
                label(
                    chapter.clone(),
                    body(13.5, if slim { 600. } else { 480. }),
                    if slim { c.ink } else { c.ink2 },
                )
                .shrink()
                .truncate(),
            );
        }
        names = names.child(icon(&icons::DOWN, 13.).color(c.ink3));
        bar = if f.landscape() {
            bar.child(names.grow(1.).flex_basis(0.))
                .child(self.dock(ui))
        } else {
            bar.child(names)
                .child(el().grow(1.).min_w(8.).h_full().window_drag())
        };

        // Facts, then things to do.
        let fact = |key: &'static str,
                    glyph: Option<&'static Icon>,
                    words: String,
                    tip: Cow<'static, str>,
                    ink: Color| {
            let mut fact = row().key(key).h(28.).px(5.).gap(6.).center_y().help(tip);
            if let Some(glyph) = glyph {
                fact = fact.child(icon(glyph, 15.).color(ink));
            }
            if words.is_empty() {
                fact
            } else {
                fact.child(label(words, figures(13.5, 560.), ink).nowrap())
            }
        };
        if ui.settings().privacy.incognito {
            bar = bar.child(fact(
                "fact-incognito",
                Some(&icons::INCOGNITO),
                String::new(),
                t("reader-incognito"),
                c.ink2,
            ));
        }
        if book.open.chapter.offline && !book.open.manga.source.is_local() && !slim {
            bar = bar.child(fact(
                "fact-saved",
                Some(&icons::CHECK),
                String::new(),
                t("reader-saved"),
                c.ink3,
            ));
        }
        // On a phone the names need the room, and the system shows both above.
        if reader.show_battery
            && !f.mobile
            && let Some((level, plugged)) = self.chrome.facts.battery
        {
            let ink = if level <= 15 && !plugged {
                c.danger
            } else {
                c.ink2
            };
            bar = bar.child(fact(
                "fact-battery",
                Some(&icons::BATTERY),
                sumiya_i18n::percent(f64::from(level) / 100.),
                t("set-reader-show-battery"),
                ink,
            ));
        }
        if reader.show_clock && !f.mobile && !self.chrome.facts.minute.is_empty() {
            bar = bar.child(fact(
                "fact-clock",
                None,
                self.chrome.facts.minute.clone(),
                t("set-reader-show-clock"),
                c.ink2,
            ));
        }
        if !f.mobile && self.engine.enhances() {
            bar = bar.child(self.enhance_button(slim));
        }
        if self.text.is_busy() {
            bar = bar.child(
                row()
                    .key("text-busy")
                    .size(30., 30.)
                    .center()
                    .help(t("text-recognising"))
                    .child(spinner(16., c.accent_ink)),
            );
        }
        let marked = self.marked_here(MarkKind::Bookmark);
        bar = bar.child(tool_state(
            "reader-mark",
            if marked {
                &icons::BOOKMARK_ON
            } else {
                &icons::BOOKMARK
            },
            t(if marked {
                "bookmark-remove"
            } else {
                "bookmark-add"
            }),
            marked,
            |ui, _| act(ui, |r, ui| r.toggle_mark(ui, MarkKind::Bookmark)),
        ));
        if !slim || f.mobile && !f.phone() {
            bar = bar.child(tool_state(
                "open-pages",
                &icons::GRID,
                t("reader-thumbnails"),
                self.is_open(Panel::Pages),
                |ui, tx| {
                    act(ui, |r, ui| r.set_panel(ui, tx, Some(Panel::Pages)));
                },
            ));
        }
        if !f.phone() {
            bar = bar.child(tool_state(
                "open-options",
                &icons::SETTINGS,
                t("reader-options"),
                self.is_open(Panel::Options),
                |ui, tx| {
                    act(ui, |r, ui| r.set_panel(ui, tx, Some(Panel::Options)));
                },
            ));
        }
        if ui.window().overlays.is_open("reader-more") {
            overlay::menu(ui, "reader-more", Align::End, self.more_menu(ui, slim));
        }
        bar = bar.child(
            tool_state(
                "reader-more",
                &icons::MORE,
                t("more"),
                ui.window().overlays.is_open("reader-more"),
                |ui, _| {
                    ui.overlays().toggle("reader-more");
                },
            )
            .has_popup(rune::HasPopup::Menu),
        );
        Self::hovering(bar, 0)
    }
    /// The state of the page on screen, and the way back to the original.
    fn enhance_button(&self, slim: bool) -> El {
        let view = self
            .pages_on_screen()
            .and_then(|(page, _)| self.engine.view(PageId::new(self.chapter, page)));
        let state = view.map(|v| v.enhanced).unwrap_or_default();
        let (words, tip, busy) = match &state {
            Enhanced::Working(done) => (
                sumiya_i18n::percent(f64::from(*done)),
                t("reader-enhancing"),
                true,
            ),
            Enhanced::Ready(factor) if !self.original => (
                t_args("upscaling-factor-value", &[("factor", &factor.to_string())]),
                t("upscaling-original"),
                false,
            ),
            Enhanced::Ready(_) => (
                t("reader-version-original").into_owned(),
                t("upscaling-enhanced"),
                false,
            ),
            Enhanced::Failed(_) => (
                t("reader-enhance-failed").into_owned(),
                t("upscaling-paused"),
                false,
            ),
            Enhanced::None => (
                t("reader-enhance").into_owned(),
                t("upscaling-enhance"),
                false,
            ),
        };
        let on = matches!(state, Enhanced::Ready(_)) && !self.original;
        let failed = matches!(state, Enhanced::Failed(_));
        let c = p();
        let mut face = button(
            "reader-enhance",
            if slim {
                Cow::Borrowed("")
            } else {
                words.into()
            },
        )
        .glyph(if failed {
            &icons::WARNING
        } else {
            &icons::SPARK
        })
        .busy(busy)
        .on(move |ui, tx| {
            act(ui, |r, ui| {
                if failed {
                    r.retry(ui, tx, None)
                } else {
                    r.toggle_original()
                }
            });
        })
        .help(tip.clone())
        .label(tip);
        if on {
            face = face.fill(c.accent_soft);
        }
        face.mr(4.)
    }

    fn dock(&self, ui: &Ui) -> El {
        let c = p();
        let f = frame();
        let slim = f.w < SLIM;
        let rtl = self.prefs.rtl;
        // Physical sides: in a book read from the right the next page is on the left.
        let arrow = |right: bool| {
            let forward = right != (rtl && !self.is_strip());
            let tip = t(if forward {
                "command-reader-next"
            } else {
                "command-reader-previous"
            });
            tool(
                if right { "page-right" } else { "page-left" },
                if right { &icons::NEXT } else { &icons::PREV },
                tip,
                move |ui, tx| {
                    act(ui, |r, ui| r.turn_page(ui, tx, forward));
                },
            )
            .fill(c.raised)
        };
        let leap = |right: bool| {
            let forward = right != rtl;
            let sides = self.sides();
            let there = if forward { sides.next } else { sides.previous }.is_some();
            let tip = t(if forward {
                "command-reader-chapter-next"
            } else {
                "command-reader-chapter-previous"
            });
            tool(
                if right {
                    "chapter-right"
                } else {
                    "chapter-left"
                },
                if right {
                    &icons::CHAPTER_NEXT
                } else {
                    &icons::CHAPTER_PREV
                },
                tip,
                move |ui, tx| act(ui, |r, ui| r.go_chapter(ui, tx, forward)),
            )
            .disabled(!there)
            .opacity(if there { 1. } else { 0.35 })
        };
        let pages = self.book().map_or(0, super::Book::pages);
        let counter = row()
            .key("page-counter")
            .role("button")
            .label(t("reader-page-go"))
            .help(t("reader-page-go"))
            .focusable(true)
            .h(touch(32., 44.))
            .min_w(84.)
            .px(6.)
            .center()
            .radius(4.)
            .hover(c.hover)
            .press(c.press)
            .cursor(Cursor::Pointer)
            .child(
                label(
                    format!("{} / {pages}", self.page_label()),
                    figures(15.5, 600.),
                    c.ink,
                )
                .live_region(rune::LiveRegion::Polite)
                .nowrap(),
            )
            .on_press(|ui: &mut Ui, tx: &mut Tx| act(ui, |r, _| r.ask_page(tx)));
        let bar = |bar: El| {
            bar.key("reader-dock")
                .role("toolbar")
                .label(t("reader-page-go"))
                .pin(Some(0.), None, Some(0.), Some(0.))
                .h(dock())
                .pl(f.safe[3] + touch(10., 8.))
                .pr(f.safe[1] + touch(10., 8.))
                .pb(f.safe[2])
                .fill(c.rail)
                .border_sides([1., 0., 0., 0.], c.line)
        };
        if f.mobile {
            let side = touch(32., 44.);
            if f.landscape() {
                let available = f.w - f.safe[1] - f.safe[3];
                let slider = (available * 0.26).min((available - 570.).max(60.));
                return row()
                    .key("reader-dock")
                    .role("toolbar")
                    .label(t("reader-page-go"))
                    .center_y()
                    .gap(4.)
                    .child(leap(false))
                    .children((pages > 1).then(|| self.scrub(slider, pages)))
                    .child(counter.max_w(110.))
                    .child(leap(true));
            }
            if !f.phone() {
                let available = f.w - f.safe[1] - f.safe[3] - 16.;
                let slider = (available - 2. * side - 154. * f.text).max(64.);
                return bar(row()
                    .center_y()
                    .justify_between()
                    .child(leap(false))
                    .children((pages > 1).then(|| self.scrub(slider, pages)))
                    .child(counter)
                    .child(leap(true)));
            }
            let width = f.w - f.safe[1] - f.safe[3] - 2. * (8. + side + 8.);
            let chapter = row()
                .w_full()
                .h(48.)
                .gap(8.)
                .center_y()
                .child(leap(false))
                .child(if pages > 1 {
                    self.scrub(width, pages)
                } else {
                    el().w(width)
                })
                .child(leap(true));
            let tools = row()
                .w_full()
                .h(48.)
                .center_y()
                .justify_between()
                .child(tool_state(
                    "open-options",
                    &icons::SETTINGS,
                    t("reader-options"),
                    self.is_open(Panel::Options),
                    |ui, tx| act(ui, |r, ui| r.set_panel(ui, tx, Some(Panel::Options))),
                ))
                .child(counter)
                .child(tool_state(
                    "open-pages",
                    &icons::GRID,
                    t("reader-thumbnails"),
                    self.is_open(Panel::Pages),
                    |ui, tx| {
                        act(ui, |r, ui| r.set_panel(ui, tx, Some(Panel::Pages)));
                    },
                ));
            return Self::hovering(bar(col().pt(4.).child(chapter).child(tools)), 1);
        }
        let wings = if slim { touch(100., 150.) } else { 300. };
        let scrub = (f.w - 2. * wings - touch(330., 390.)).clamp(0., 820.);
        let mut middle = row().gap(6.).center_y();
        if f.w >= 780. {
            middle = middle.child(leap(false));
        }
        middle = middle.child(arrow(false)).child(counter);
        if scrub >= 110. && pages > 1 {
            middle = middle.child(self.scrub(scrub, pages));
        }
        middle = middle.child(arrow(true));
        if f.w >= 780. {
            middle = middle.child(leap(true));
        }

        let direction = row()
            .key("direction")
            .role("button")
            .label(t(if rtl {
                "reader-right-to-left"
            } else {
                "reader-left-to-right"
            }))
            .help(t(if rtl {
                "reader-right-to-left"
            } else {
                "reader-left-to-right"
            }))
            .focusable(true)
            .size(38., 30.)
            .center()
            .radius(4.)
            .fill(c.raised)
            .hover(c.hover)
            .press(c.press)
            .cursor(Cursor::Pointer)
            .child(
                icon(
                    if rtl {
                        &icons::TO_LEFT
                    } else {
                        &icons::TO_RIGHT
                    },
                    16.,
                )
                .color(c.ink2),
            )
            .on_press(|ui: &mut Ui| act(ui, |r, ui| r.change(ui, |p| p.rtl ^= true)));
        let mut left = row().grow(1.).shrink().min_w(0.).gap(8.).center_y();
        if !slim {
            left = left.child(direction).child(layouts(self.prefs.layout));
        }
        let mut right = row()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .gap(2.)
            .center_y()
            .justify_end();
        if !slim {
            right = right
                .child(fits(ui, self.prefs.fit, 132.))
                .child(el().w(6.));
        }
        let zoom = self.stage.borrow().camera.zoom();
        right = right
            .child(tool(
                "zoom-out",
                &icons::MINUS,
                t("command-reader-zoom-out"),
                |ui, tx| {
                    act(ui, |r, _| {
                        let at = r.middle();
                        r.zoom_by(tx, 1. / 1.2, at);
                    });
                },
            ))
            .child(
                row()
                    .key("zoom-value")
                    .role("button")
                    .label(t("command-reader-zoom-reset"))
                    .help(t("command-reader-zoom-reset"))
                    .focusable(true)
                    .size((50. * f.text).round(), 30.)
                    .center()
                    .radius(4.)
                    .hover(c.hover)
                    .cursor(Cursor::Pointer)
                    .child(label(sumiya_i18n::percent(zoom), figures(14., 560.), c.ink).nowrap())
                    .on_press(|ui: &mut Ui, tx: &mut Tx| {
                        act(ui, |r, _| {
                            let at = r.middle();
                            r.zoom_to(tx, 1., at);
                        });
                    }),
            )
            .child(tool(
                "zoom-in",
                &icons::PLUS,
                t("command-reader-zoom-in"),
                |ui, tx| {
                    act(ui, |r, _| {
                        let at = r.middle();
                        r.zoom_by(tx, 1.2, at);
                    });
                },
            ));
        let line = row()
            .gap(12.)
            .center_y()
            .child(left)
            .child(middle)
            .child(right);
        Self::hovering(bar(line), 1)
    }

    /// The whole chapter as a rule, the reader's place on it, and its bookmarks.
    fn scrub(&self, width: f32, pages: u32) -> El {
        let c = p();
        let rtl = self.prefs.rtl;
        let last = (pages - 1).max(1) as f32;
        let place = move |page: u32| {
            let at = page as f32 / last;
            if rtl { 1. - at } else { at }
        };
        let current = self
            .chrome
            .slider
            .filter(|s| s.1)
            .map(|s| s.0)
            .or(self.reading_pages().map(|p| p.1))
            .unwrap_or(0);
        let at = place(current);
        let x = (width - 6.) * at;
        let (from, run) = if rtl {
            (x + 3., width - x - 3.)
        } else {
            (0., x + 3.)
        };
        let mut rule = el()
            .key("scrub")
            .role("slider")
            .label(t("reader-page-go"))
            .range_value(f64::from(current + 1), 1., f64::from(pages))
            .focusable(true)
            .size(width, 34.)
            .cursor(Cursor::Pointer)
            .child(
                el().absolute(0., 15.5)
                    .size(width, 3.)
                    .radius(1.5)
                    .fill(c.line_strong),
            )
            .child(el().absolute(from, 15.5).size(run, 3.).fill(c.accent));
        for mark in self.book().into_iter().flat_map(|b| &b.open.marks) {
            let color = if mark.kind == MarkKind::Bookmark {
                c.accent
            } else {
                c.ink2
            };
            rule = rule.child(
                el().absolute((width - 6.) * place(mark.page) + 1.5, 7.)
                    .size(3., 6.)
                    .fill(color)
                    .a11y_hidden(),
            );
        }
        if let Some((page, false)) = self.chrome.slider {
            rule = rule.child(
                el().absolute((width - 6.) * place(page) + 2., 12.)
                    .size(2., 10.)
                    .fill(c.ink2)
                    .a11y_hidden(),
            );
        }
        let page_of = move |x: f32, w: f32| -> u32 {
            let at = (x / w.max(1.)).clamp(0., 1.);
            ((if rtl { 1. - at } else { at }) * last).round() as u32
        };
        rule.child(el().absolute(x, 9.).size(6., 16.).radius(1.).fill(c.accent))
            .on_drag(move |ui: &mut Ui, d, tx| {
                tx.instant();
                let page = page_of(d.x, d.w);
                act(ui, |r, ui| {
                    r.scrubbed(ui, tx, page, d.phase == rune::Phase::Up, d.cancelled())
                });
            })
            .on_pointer_move_local(move |ui: &mut Ui, e, tx| {
                let page = page_of(e.x, e.w);
                let mut changed = false;
                act(ui, |r, _| {
                    if r.chrome.slider.is_none_or(|s| !s.1 && s.0 != page) {
                        r.warm_thumbs(page);
                        r.chrome.slider = Some((page, false));
                        changed = true;
                    }
                });
                if changed {
                    tx.instant()
                } else {
                    tx.live_only()
                }
            })
            .on_hover_change(|ui: &mut Ui, over, _| {
                act(ui, |r, _| {
                    if !over && r.chrome.slider.is_some_and(|s| !s.1) {
                        r.chrome.slider = None;
                    }
                });
            })
            .on_step(move |ui: &mut Ui, by, tx| {
                // The arrows of the keyboard point where the rule goes.
                let by = if rtl { -by } else { by };
                act(ui, |r, ui| {
                    let to =
                        (i64::from(current) + i64::from(by)).clamp(0, i64::from(pages) - 1) as u32;
                    r.jump(ui, tx, r.chapter, Aim::Page(to));
                });
            })
    }
    /// The slider is held over a page, or was let go there.
    fn scrubbed(&mut self, ui: &mut Ui, tx: &mut Tx, page: u32, done: bool, cancelled: bool) {
        self.touch();
        if !done {
            if self.chrome.slider != Some((page, true)) {
                self.warm_thumbs(page);
                self.movement.scrubbing(self.clock);
                self.chrome.slider = Some((page, true));
            }
            return;
        }
        self.chrome.slider = None;
        if !cancelled {
            self.jump(ui, tx, self.chapter, Aim::Page(page));
        }
    }
    /// Somebody is looking for a page: have the small ones ready.
    pub(super) fn warm_thumbs(&mut self, around: u32) {
        let Some(book) = self.books.get(&self.chapter) else {
            return;
        };
        let here = book.open.manga.source.is_local() || book.open.chapter.offline;
        if here {
            self.thumbs.fill(self.chapter, around, frame().scale);
        }
    }
    /// The page under the pointer on the slider.
    fn preview(&self, cx: &mut Cx<Ui>) -> Option<El> {
        let (page, _) = self.chrome.slider?;
        let c = p();
        let f = frame();
        let book = self.book()?;
        let pages = book.pages();
        let [x, _, span, _] = cx.window_layout("scrub")?;
        let last = (pages.max(2) - 1) as f32;
        let at = page as f32 / last;
        let centre = x + 3. + (span - 6.) * if self.prefs.rtl { 1. - at } else { at };
        let id = PageId::new(self.chapter, page);
        let size = book
            .size(page)
            .or(book.usual())
            .unwrap_or(super::spread::USUAL);
        let (iw, ih) = small(size, TALL * 0.86, TALL * 0.86);
        let picture = match self.thumbs.get(id, book.size(page)) {
            Some(pixels) => el().size(iw, ih).pixels_fit(pixels, rune::SurfaceFit::Fill),
            None => el().size(iw, ih).fill(c.raised),
        };
        let (w, h) = (iw + 12., ih + 40.);
        let mut words = row().h(28.).gap(6.).center().child(label(
            (page + 1).to_string(),
            figures(15., 640.),
            c.ink,
        ));
        if let Some(name) = book
            .open
            .toc
            .iter()
            .rev()
            .find(|e| e.page <= page)
            .filter(|_| book.open.toc.len() > 1)
        {
            words = words.child(
                label(name.title.clone(), body(12., 480.), c.ink2)
                    .max_w(iw - 34.)
                    .truncate(),
            );
        }
        if self.is_marked(id, MarkKind::Bookmark) {
            words = words.child(icon(&icons::BOOKMARK_ON, 12.).color(c.accent_ink));
        }
        Some(
            col()
                .key("page-preview")
                .absolute(
                    (centre - w / 2.).clamp(8., (f.w - w - 8.).max(8.)),
                    f.h - dock() - h - 8.,
                )
                .size(w, h)
                .px(6.)
                .pt(6.)
                .items_center()
                .radius(5.)
                .fill(c.surface)
                .border(1., c.line_strong)
                .shadow(2., 6., c.shadow)
                .shadow(16., 40., c.shadow)
                .inert()
                .a11y_hidden()
                .motion(rune::Spring::NONE)
                .transition(transition(false))
                .child(picture.radius(2.).instant_entrances())
                .child(words),
        )
    }

    /// A number to type, over the counter it replaces.
    fn go_panel(&self, bars: Bars) -> El {
        let c = p();
        let f = frame();
        let pages = self.book().map_or(0, super::Book::pages);
        let field = match &self.go_field {
            Some(edit) => field(
                Field {
                    key: "go-page",
                    glyph: None,
                    hint: t_args("reader-go-hint", &[("pages", &pages.to_string())]).into(),
                    edit,
                }
                .keyboard(rune::InputMode::Numeric, rune::EnterKeyHint::Done),
                |ui: &mut Ui| ui.edit_opt::<Reader>(|r| r.go_field.as_mut()),
                |_, _| {},
                |ui, tx| act(ui, |r, ui| r.go_to_typed(ui, tx)),
            ),
            None => el(),
        };
        let width = 268f32.min(f.w - 24.);
        row()
            .key("go-panel")
            .role("dialog")
            .label(t("reader-page-go"))
            .modal(true, |ui: &mut Ui| act(ui, |r, _| r.go_field = None))
            .pin(
                Some((f.w - width) / 2.),
                None,
                None,
                Some(if bars.bottom { dock() + 10. } else { 22. }),
            )
            .w(width)
            .padding(8.)
            .gap(8.)
            .center_y()
            .radius(5.)
            .fill(c.surface)
            .border(1., c.line_strong)
            .shadow(2., 6., c.shadow)
            .shadow(16., 40., c.shadow)
            .transition(rise())
            .child(field)
            .child(
                button("go-now", t("reader-go-now"))
                    .primary()
                    .on(|ui, tx| act(ui, |r, ui| r.go_to_typed(ui, tx))),
            )
    }
    /// Pages are turning by themselves: how long this one stays, and how to stop it.
    fn advance_pill(&self, ui: &Ui, bars: Bars) -> El {
        let c = p();
        let Some(advance) = self.advance else {
            return el();
        };
        let reader = &ui.settings().reader;
        let pace = if self.is_strip() {
            t_args(
                "reader-advance-speed",
                &[("points", &format!("{:.0}", reader.advance_speed))],
            )
        } else {
            t_args(
                "reader-advance-seconds",
                &[("seconds", &format!("{:.0}", reader.advance_seconds))],
            )
        };
        let width = 250.;
        let mut pill = row()
            .key("advance")
            .role("group")
            .label(t("reader-advance"))
            .pin(
                None,
                None,
                Some(16.),
                Some(if bars.bottom { dock() + 14. } else { 18. }),
            )
            .w(width)
            .h(42.)
            .px(5.)
            .gap(2.)
            .center_y()
            .radius(5.)
            .clip_rounded(5.)
            .fill(c.surface)
            .border(1., c.line_strong)
            .transition(rise())
            .child(tool(
                "advance-pause",
                if advance.paused {
                    &icons::PLAY
                } else {
                    &icons::PAUSE
                },
                t(if advance.paused { "resume" } else { "pause" }),
                |ui, _| act(ui, |r, _| r.pause_advance()),
            ))
            .child(tool(
                "advance-slower",
                &icons::MINUS,
                t("command-reader-advance-slower"),
                |ui, _| {
                    act(ui, |r, ui| r.pace_advance(ui, false));
                },
            ))
            .child(
                row()
                    .grow(1.)
                    .center()
                    .child(label(pace, figures(13.5, 580.), c.ink).nowrap()),
            )
            .child(tool(
                "advance-faster",
                &icons::PLUS,
                t("command-reader-advance-faster"),
                |ui, _| {
                    act(ui, |r, ui| r.pace_advance(ui, true));
                },
            ))
            .child(tool(
                "advance-stop",
                &icons::CLOSE,
                t("reader-advance-stop"),
                |ui, _| {
                    act(ui, |r, _| r.stop_advance());
                },
            ));
        if !self.is_strip() {
            pill = pill.child(
                el().pin(Some(0.), None, None, Some(0.))
                    .size(width, 2.)
                    .origin(0., 0.5)
                    .fill(c.accent)
                    .live_w_frac(&self.advance_left)
                    .inert()
                    .a11y_hidden(),
            );
        }
        pill
    }
    /// Which panel of how many, while reading panel by panel.
    fn guide_pill(&self, bars: Bars) -> Option<El> {
        if !self.prefs.guided || self.is_strip() || self.chrome.present {
            return None;
        }
        let c = p();
        let stage = self.stage.borrow();
        let (at, count) = self.guided.position(&stage.sheet)?;
        let words = t_args(
            "panels-of",
            &[
                ("panel", &(at + 1).to_string()),
                ("panels", &count.to_string()),
            ],
        );
        Some(
            row()
                .key("guide")
                .role("status")
                .pin(
                    Some(16.),
                    None,
                    None,
                    Some(if bars.bottom { dock() + 14. } else { 18. }),
                )
                .h(30.)
                .px(11.)
                .gap(8.)
                .center_y()
                .radius(4.)
                .fill(c.rail.alpha(0.9))
                .inert()
                .transition(transition(false))
                .child(icon(&icons::PANELS, 14.).color(c.accent_ink))
                .child(label(words, figures(13.5, 580.), c.ink).nowrap()),
        )
    }
}

/// The size of a small copy inside a box. A strip page shows its beginning.
pub fn small((w, h): (u32, u32), width: f32, height: f32) -> (f32, f32) {
    let ratio = (h as f32 / w.max(1) as f32).clamp(0.2, 1.6);
    let w = width.min(height / ratio);
    (w.round(), (w * ratio).round())
}

/// The four layouts as glyphs.
pub fn layouts(current: Mode) -> El {
    let options: Vec<_> = MODES
        .iter()
        .map(|(key, glyph, name)| (*key, *glyph, t(name)))
        .collect();
    segmented_icons(
        "layout",
        &options,
        Mode::ALL.iter().position(|m| *m == current),
        |ui, i| {
            act(ui, |r, ui| r.set_layout(ui, Mode::ALL[i.min(3)]));
        },
    )
}
pub fn fits(ui: &Ui, current: Fit, width: f32) -> El {
    use sumiya_i18n::Named;
    select(
        ui,
        "fit",
        t("pref-fit"),
        Fit::ALL.iter().map(|f| f.name()).collect(),
        Fit::ALL.iter().position(|f| *f == current),
        (width * frame().text).round(),
        |ui, i| act(ui, |r, ui| r.change(ui, |p| p.fit = Fit::ALL[i])),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phone_indicators_share_minute_wakes_and_draw_only_new_words() {
        use rune::{Env, Runtime};
        use std::{cell::Cell, time::UNIX_EPOCH};

        #[derive(Default)]
        struct Meter {
            facts: Facts,
            clock: bool,
            battery: bool,
            charge: u8,
            reads: Cell<u32>,
            draws: Cell<u32>,
        }
        let _turn = crate::speak("en");
        let mut window = Runtime::new(
            Meter::default(),
            |m, _| {
                m.draws.set(m.draws.get() + 1);
                rune::el()
            },
            (400., 800.),
            Env::default(),
        );
        window.set_wall_time(UNIX_EPOCH + Duration::from_secs(1_768_435_200));
        window.poll = Some(|m, _, tx| {
            m.facts.update(tx, m.clock, m.battery, true, || {
                m.reads.set(m.reads.get() + 1);
                sumiya_platform::Power {
                    battery: Some(m.charge),
                    ..Default::default()
                }
            })
        });
        window.state.clock = true;
        window.state.battery = true;
        window.state.charge = 66;
        window.frame(0.);
        let baseline = window.state.draws.get();
        for minute in 1..=5 {
            assert_eq!(window.next_wake(), Some(Duration::from_secs(60)));
            window.frame(30.);
            assert_eq!(window.state.draws.get(), baseline + minute - 1);
            assert_eq!(window.next_wake(), Some(Duration::from_secs(30)));
            window.frame(30.);
            assert_eq!(window.state.draws.get(), baseline + minute);
            assert_eq!(window.state.reads.get(), 1 + minute);
        }
        window.state.clock = false;
        window.frame(0.);
        let baseline = window.state.draws.get();
        for charge in [66, 66, 65, 65, 64] {
            window.state.charge = charge;
            assert_eq!(window.next_wake(), Some(Duration::from_secs(60)));
            window.frame(60.);
            assert_eq!(window.state.draws.get(), baseline + u32::from(66 - charge));
        }
        window.state.battery = false;
        window.frame(0.);
        assert!(window.next_wake().is_none());
        let before = (window.state.reads.get(), window.state.draws.get());
        window.frame(300.);
        assert!(window.next_wake().is_none());
        assert_eq!((window.state.reads.get(), window.state.draws.get()), before);
    }

    #[test]
    fn small_copies_fit_their_box() {
        assert_eq!(small((800, 1200), 200., 200.), (133., 200.));
        assert_eq!(small((1600, 1200), 200., 200.), (200., 150.));
        assert_eq!(small((800, 12_000), 160., 200.), (125., 200.));
        assert_eq!(small((9000, 10), 160., 200.), (160., 32.));
    }
}
