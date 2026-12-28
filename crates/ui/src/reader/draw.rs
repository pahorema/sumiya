//! Turning what is laid out into something to look at.
use super::{
    Reader, act,
    compare::{Compare, Kind, Version},
    dock,
    flow::Part,
    input,
    nav::Leaf,
    spread::Placed,
    stage::{Room, Stage},
    text, top,
};
use crate::{Route, Ui, kit::*};
use rune::{Spring, Transition};
use sumiya_core::{
    Backdrop, Chapter, ErrorKind, MangaId, PageId, PageTransition, Separator, Theme,
};
use sumiya_i18n::{t, t_args};
use sumiya_renderer::{PageTexture, adjusted, adjustment};
use sumiya_services::reading::{Drawing, Enhanced, Fitted, View};

/// Ink that can be read on the ground around the pages.
#[derive(Clone, Copy)]
pub struct Ground {
    pub fill: Color,
    pub ink: Color,
    pub ink2: Color,
    pub line: Color,
}
impl Ground {
    fn new(rgb: u32) -> Self {
        let fill = Color::srgb(rgb);
        let ink = if fill.luminance() > 0.18 {
            Color::srgb(0x14172a)
        } else {
            Color::srgb(0xeeeadf)
        };
        Self {
            fill,
            ink,
            ink2: ink.alpha(0.66),
            line: ink.alpha(0.16),
        }
    }
}

/// Which bars are on screen, and whether the pages make room for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bars {
    pub fixed: bool,
    pub top: bool,
    pub bottom: bool,
}

impl Reader {
    pub(super) fn bars(&self, ui: &Ui) -> Bars {
        if self.chrome.present {
            return Bars {
                fixed: false,
                top: false,
                bottom: false,
            };
        }
        // A small screen belongs to the page: the bars come over it when asked.
        let away = ui.settings().reader.immersive
            || self.full.get()
            || self.chrome.tucked
            || frame().mobile;
        // Without a book the way back must be in sight.
        if !away || self.book().is_none() {
            return Bars {
                fixed: true,
                top: true,
                bottom: self.book().is_some(),
            };
        }
        let held = self.chrome.shown || self.chrome.panel.is_some() || self.go_field.is_some();
        Bars {
            fixed: false,
            top: held || self.chrome.near[0],
            bottom: held || self.chrome.near[1] || self.chrome.slider.is_some_and(|s| s.1),
        }
    }
    fn ground(&self, ui: &Ui, dark: bool) -> Ground {
        const NIGHT: u32 = 0x07080c;
        let rgb = match self.prefs.background {
            Backdrop::Black if ui.settings().appearance.theme == Theme::Amoled => 0,
            Backdrop::Black => NIGHT,
            Backdrop::White => 0xffffff,
            Backdrop::Gray => 0x464646,
            Backdrop::Auto => {
                if dark {
                    NIGHT
                } else {
                    0xffffff
                }
            }
            Backdrop::Page => {
                let edge = self
                    .pages_on_screen()
                    .and_then(|(first, _)| self.engine.view(PageId::new(self.chapter, first))?.edge)
                    .or(self.edge.get());
                self.edge.set(edge);
                edge.map_or(NIGHT, |rgb| adjusted(rgb, &self.prefs.adjust))
            }
            Backdrop::Theme => {
                return Ground {
                    fill: p().bg,
                    ink: p().ink,
                    ink2: p().ink2,
                    line: p().line,
                };
            }
        };
        Ground::new(rgb)
    }

    pub(super) fn draw(&self, ui: &Ui, cx: &mut Cx<Ui>) -> El {
        let f = frame();
        self.full.set(cx.is_full_screen());
        let bars = self.bars(ui);
        let (top, bottom) = if bars.fixed {
            (top(), if bars.bottom { dock() } else { 0. })
        } else {
            (0., 0.)
        };
        let room = Room::new(f.w, f.h, f.scale, top, bottom);
        self.fit_window(room);
        let reader = &ui.settings().reader;
        self.glass
            .set((f32::from(reader.lens_size), reader.lens_zoom));
        let ground = self.ground(ui, cx.system_dark());
        if !bars.top {
            // The buttons of the window lie over the page: they come back with the bar.
            cx.caption_color(Color::TRANSPARENT);
        }

        let mut root = el()
            .w_full()
            .h_full()
            .fill(ground.fill)
            .motion(rune::tok::motion::SNAP);
        if self.book().is_none() {
            root = root.child(self.nothing_yet(ground, room));
        } else {
            root = root
                .child(self.pages(room, ground))
                .child(input::surface(self))
                .child(self.above(ui, room, ground));
            if self.lens.on && self.hand.pointer.is_some() {
                root = root.child(self.glass(room, ground));
            }
        }
        for layer in self.chrome_layers(ui, cx, bars, room) {
            root = root.child(layer);
        }
        root
    }

    // ── Pages ────────────────────────────────────────────────────────────────────────
    /// The window on the pages, with the colours adjusted.
    fn pages(&self, room: Room, ground: Ground) -> El {
        let (w, h) = (room.points(room.area[0]), room.points(room.area[1]));
        let stage = self.stage.borrow();
        let mut window = el()
            .key("window")
            .absolute(0., 0.)
            .size(w, h)
            .motion(Spring::NONE)
            .instant_entrances();
        match &self.compare {
            Some(compare) if compare.covers() => {
                for (i, (pane, cell)) in compare.panes.iter().zip(compare.cells(&room)).enumerate()
                {
                    let point = |v: f64| room.points(v);
                    let [x, y, pw, ph] = cell.page;
                    let placed = Placed {
                        page: pane.page,
                        x,
                        y,
                        w: pw,
                        h: ph,
                        columns: None,
                    };
                    let rows = ((-y).max(0.) as u32, (cell.size[1] - y).clamp(0., ph) as u32);
                    let made = match &pane.version {
                        Version::Model(m) => Some(
                            compare
                                .made
                                .iter()
                                .find(|((page, model), _)| *page == pane.page && model == m)
                                .and_then(|(_, made)| made.image.as_ref()),
                        ),
                        _ => None,
                    };
                    window = window.child(
                        el().key(format!("pane-{i}"))
                            .absolute(point(cell.corner[0]), point(cell.corner[1]))
                            .size(point(cell.size[0]), point(cell.size[1]))
                            .clip_rounded(0.)
                            .child(match made {
                                Some(made) => rendition(&placed, made, room, ground),
                                None => self.paper(
                                    &placed,
                                    self.engine.view(pane.page).as_ref(),
                                    &pane.version,
                                    rows,
                                    0.,
                                    room,
                                    ground,
                                ),
                            }),
                    );
                }
            }
            compare => {
                let version = if self.original {
                    Version::Original
                } else {
                    Version::Better
                };
                let (under, over) = match compare {
                    Some(c) => (
                        c.panes[1].version.clone(),
                        Some((c.at, c.panes[0].version.clone())),
                    ),
                    None => (version, None),
                };
                window = window.children(self.leaving(room, ground));
                let mut coming = el()
                    .key("coming")
                    .absolute(0., 0.)
                    .size(w, h)
                    .child(self.sheet(&stage, "sheet", &under, room, ground));
                if let Some(turn) = &self.turn {
                    coming = coming.clip_rounded(0.).live_offset(&turn.coming);
                }
                if let Some((at, version)) = over {
                    coming = coming.child(
                        el().key("revealed")
                            .absolute(0., 0.)
                            .size(room.points((room.area[0] * at).round()), h)
                            .clip_rounded(0.)
                            .child(self.sheet(&stage, "over", &version, room, ground)),
                    );
                }
                // A fading page lies on top of the one that comes.
                let fades = self
                    .turn
                    .as_ref()
                    .is_some_and(|turn| turn.kind == PageTransition::Fade);
                window = window.child(if fades {
                    coming.paint_order(-1)
                } else {
                    coming
                });
            }
        }
        if let Some(shader) = adjustment(&self.prefs.adjust) {
            window = window.shader(shader);
        }
        el().key("stage")
            .absolute(0., room.points(room.corner[1]))
            .size(w, h)
            .clip_rounded(0.)
            .motion(Spring::NONE)
            .child(window)
    }
    /// The pages of the stage, moved by the camera without being drawn anew.
    fn sheet(
        &self,
        stage: &Stage,
        key: &'static str,
        version: &Version,
        room: Room,
        ground: Ground,
    ) -> El {
        let origin = stage.origin();
        let mut sheet = el()
            .key(key)
            .absolute(0., 0.)
            .size(room.points(stage.sheet.size[0]), room.points(room.area[1]))
            .origin(0., 0.)
            .live_offset(&stage.offset)
            .live_scale(&stage.stretch);
        for placed in &stage.sheet.pages {
            let rows = stage.rows(placed, 0.);
            sheet = sheet.child(self.paper(
                placed,
                self.engine.view(placed.page).as_ref(),
                version,
                rows,
                origin,
                room,
                ground,
            ));
        }
        for seen in &stage.seen {
            if let Part::Break { before, after } = seen.part {
                let place = el()
                    .key(format!("break-{before}-{after}"))
                    .absolute(0., room.points(seen.top - origin))
                    .size(room.points(stage.sheet.size[0]), room.points(seen.height));
                sheet = sheet.child(self.between(place, before, after, ground));
            }
        }
        sheet
    }
    /// The page that is on its way out.
    fn leaving(&self, room: Room, ground: Ground) -> Option<El> {
        let turn = self.turn.as_ref()?;
        let (w, h) = (room.points(room.area[0]), room.points(room.area[1]));
        let mut old = el()
            .key("leaving")
            .absolute(0., 0.)
            .size(w, h)
            .inert()
            .a11y_hidden()
            .transition(Transition::none())
            .clip_rounded(0.)
            .live_offset(&turn.leaving);
        if turn.kind == PageTransition::Fade {
            old = old.live_opacity(&turn.fading);
        }
        let version = if self.original {
            Version::Original
        } else {
            Version::Better
        };
        let Some(pages) = &turn.pages else {
            return Some(old.center().child(self.end_card(ground, w)));
        };
        for (placed, view) in pages {
            let s = turn.scale;
            let moved = Placed {
                x: turn.corner[0] + placed.x * s,
                y: turn.corner[1] + placed.y * s,
                w: placed.w * s,
                h: placed.h * s,
                columns: placed.columns.map(|(from, n)| (from * s, n * s)),
                ..*placed
            };
            let rows = (
                (-moved.y).max(0.) as u32,
                (room.area[1] - moved.y).clamp(0., moved.h) as u32,
            );
            let mut page = self.paper(&moved, Some(view), &version, rows, 0., room, ground);
            page = page.key(format!("old-{}-{}", placed.page.chapter, placed.page.index));
            old = old.child(page);
        }
        Some(old)
    }

    /// One page in its place.
    fn paper(
        &self,
        placed: &Placed,
        view: Option<&View<PageTexture>>,
        version: &Version,
        rows: (u32, u32),
        origin: f64,
        room: Room,
        ground: Ground,
    ) -> El {
        let point = |v: f64| room.points(v);
        let (w, h) = (point(placed.w), point(placed.h));
        let from = placed.columns.map_or(0., |c| c.0);
        let mut place = el()
            .key(format!(
                "page-{}-{}-{from}",
                placed.page.chapter, placed.page.index
            ))
            .absolute(point(placed.x), point(placed.y - origin))
            .size(point(placed.shown()), h)
            .transition(Transition::none());
        let drawing = view.and_then(|v| drawn(v, version, placed, rows, room));
        let Some(drawing) = drawing else {
            // Not here yet: its place is, so nothing will move when it arrives.
            let failed = view.is_some_and(|v| v.failed.is_some());
            place = place.fill(ground.ink.alpha(0.045));
            if !failed {
                place = place.center().child(
                    el().transition(transition(false))
                        .enter_delay(0.25)
                        .child(spinner(24., ground.ink2)),
                );
            }
            return place;
        };
        if placed.columns.is_some() {
            return place
                .clip_rounded(0.)
                .child(drawing.absolute(-point(from), 0.).size(w, h));
        }
        place.child(drawing.absolute(0., 0.))
    }

    // ── Above the pages ──────────────────────────────────────────────────────────────
    /// What lies over the pages and can be pressed: failures, the end of the strip, text.
    fn above(&self, ui: &Ui, room: Room, ground: Ground) -> El {
        let stage = self.stage.borrow();
        let (w, h) = (room.points(room.area[0]), room.points(room.area[1]));
        let mut layer = el()
            .key("above")
            .absolute(0., room.points(room.corner[1]))
            .size(w, h)
            .motion(Spring::NONE);
        if let Some(compare) = &self.compare {
            let marks = self.compare_marks(ui, compare, room);
            return layer.children(marks).child(
                tool(
                    "compare-close",
                    &icons::CLOSE,
                    t("reader-compare-end"),
                    |ui, _| {
                        act(ui, |r, _| {
                            r.compare = None;
                            r.stale = true;
                        });
                    },
                )
                .pin(None, Some(8.), Some(8.), None)
                .fill(p().rail.alpha(0.88)),
            );
        }
        if self.leaf == Leaf::End && !stage.is_strip() {
            if let Some(turn) = &self.turn {
                layer = layer.live_offset(&turn.coming);
            }
            return layer.center().child(self.end_card(ground, w));
        }
        let origin = stage.origin();
        let mut sheet = el()
            .key("over-sheet")
            .absolute(0., 0.)
            .size(room.points(stage.sheet.size[0]), h)
            .origin(0., 0.)
            .live_offset(&stage.offset)
            .live_scale(&stage.stretch);
        let mut any = false;
        for placed in &stage.sheet.pages {
            let Some(view) = self.engine.view(placed.page) else {
                continue;
            };
            let Some(e) = view.failed.as_ref().filter(|_| view.plain.is_empty()) else {
                continue;
            };
            any = true;
            let page = placed.page;
            // On a page taller than the window the message stays where it can be seen.
            let height = placed.h.min(room.area[1]);
            sheet = sheet.child(
                el().key(format!("failed-{}-{}", page.chapter, page.index))
                    .absolute(room.points(placed.x), room.points(placed.y - origin))
                    .size(room.points(placed.shown()), room.points(height))
                    .center()
                    .child(self.failure(page, e, ground, room.points(placed.shown()))),
            );
        }
        for seen in &stage.seen {
            if let Part::End(_) = seen.part {
                any = true;
                let width = room.points(stage.sheet.size[0]);
                sheet = sheet.child(
                    el().key("strip-end")
                        .absolute(0., room.points(seen.top - origin))
                        .size(width, room.points(seen.height))
                        .center()
                        .child(self.end_card(ground, width)),
                );
            }
        }
        let words = text::overlay(self, &stage);
        any |= !words.is_empty();
        sheet = sheet.children(words);
        if any {
            if let Some(turn) = &self.turn {
                layer = layer.clip_rounded(0.).live_offset(&turn.coming);
            }
            layer = layer.child(sheet);
        }
        layer
    }
    fn failure(&self, page: PageId, e: &sumiya_core::Error, ground: Ground, room: f32) -> El {
        let title = t_args(
            "reader-page-failed-at",
            &[("page", &(page.index + 1).to_string())],
        );
        col()
            .key("failure")
            .role("alert")
            .w((room - 24.).clamp(120., 380.))
            .gap(8.)
            .items_center()
            .child(icon(&icons::WARNING, 24.).color(ground.ink2))
            .child(
                label(title, display(20., 620.), ground.ink)
                    .align(Align::Center)
                    .wrap(),
            )
            .child(
                label(sumiya_i18n::error(e), body(13., 460.).lh(19.), ground.ink2)
                    .align(Align::Center)
                    .wrap(),
            )
            .child(el().h(4.))
            .child(
                button("retry-page", t("retry"))
                    .glyph(&icons::REFRESH)
                    .on(move |ui, tx| act(ui, |r, ui| r.retry(ui, tx, Some(page)))),
            )
    }

    /// What stands between two chapters.
    fn between(
        &self,
        place: El,
        before: sumiya_core::ChapterId,
        after: sumiya_core::ChapterId,
        ground: Ground,
    ) -> El {
        let name = |id| {
            self.books
                .get(&id)
                .map(|b| b.open.chapter.title.clone())
                .unwrap_or_default()
        };
        match self.prefs.separator {
            Separator::None => place,
            Separator::Line => place
                .center()
                .child(el().w_frac(0.6).h(1.).fill(ground.line).a11y_hidden()),
            Separator::Card => {
                let mut card = col()
                    .w_frac(0.86)
                    .gap(7.)
                    .items_center()
                    .child(
                        label(
                            t_args("reader-finished", &[("chapter", &name(before))]),
                            body(12.5, 480.),
                            ground.ink2,
                        )
                        .max_w_full()
                        .truncate(),
                    )
                    .child(el().w(44.).h(1.).my(5.).fill(ground.line).a11y_hidden())
                    .child(
                        label(name(after), display(25., 620.), ground.ink)
                            .role("heading")
                            .max_w_full()
                            .truncate(),
                    );
                if let Some(missing) = self.missing(before, after) {
                    card = card.child(
                        label(missing, body(12.5, 480.), ground.ink2)
                            .max_w_full()
                            .truncate(),
                    );
                }
                place.center().child(card)
            }
        }
    }
    /// Chapters that should be there between these two, going by their numbers.
    fn missing(
        &self,
        before: sumiya_core::ChapterId,
        after: sumiya_core::ChapterId,
    ) -> Option<String> {
        let number = |id| self.books.get(&id)?.open.chapter.number;
        gap(number(before)?, number(after)?)
            .map(|n| t_args("reader-gap", &[("count", &n.to_string())]))
    }

    /// The end of a chapter: where to go from here.
    fn end_card(&self, ground: Ground, width: f32) -> El {
        let Some(book) = self.book() else { return el() };
        let manga: MangaId = book.open.manga.id;
        let next: Option<&Chapter> = book.open.next.as_ref();
        let width = (width - 32.).clamp(220., 440.);
        let mut card = col()
            .key("end-card")
            .role("region")
            .label(t("reader-end"))
            .w(width)
            .gap(10.)
            .items_center();
        let (small, large) = match next {
            Some(next) => (
                t_args("reader-finished", &[("chapter", &book.open.chapter.title)]),
                next.title.clone(),
            ),
            None => (
                book.open.manga.title.clone(),
                t("reader-end-last").into_owned(),
            ),
        };
        card = card
            .child(
                label(small, body(13., 480.), ground.ink2)
                    .max_w_full()
                    .truncate(),
            )
            .child(
                label(large, display(29., 620.), ground.ink)
                    .role("heading")
                    .align(Align::Center)
                    .w_full()
                    .max_lines(3)
                    .wrap(),
            );
        if let Some(next) = next {
            let missing = match (book.open.chapter.number, next.number) {
                (Some(a), Some(b)) => gap(a, b),
                _ => None,
            };
            if let Some(n) = missing {
                card = card.child(label(
                    t_args("reader-gap", &[("count", &n.to_string())]),
                    body(12.5, 480.),
                    ground.ink2,
                ));
            }
        }
        let mut actions = row().pt(10.).gaps(8., 8.).justify_center().flex_wrap();
        if let Some(next) = next {
            let id = next.id;
            let waiting = self.goal.is_some_and(|g| g.chapter == id);
            actions = actions.child(
                button("end-next", t("command-reader-chapter-next"))
                    .primary()
                    .glyph(&icons::NEXT)
                    .busy(waiting)
                    .on(move |ui, tx| act(ui, |r, ui| r.go_chapter(ui, tx, true))),
            );
        }
        actions = actions.child(
            button("end-title", t("command-reader-title"))
                .glyph(&icons::LIBRARY)
                .on(move |ui, _| ui.go(Route::Manga(manga))),
        );
        card = card.child(actions);
        if next.is_none() || !self.prefs.continuous {
            // The last chapter is a good moment to say how it was.
            card = card.child(
                col()
                    .pt(18.)
                    .gap(6.)
                    .items_center()
                    .child(label(t("reader-rate"), body(12.5, 480.), ground.ink2))
                    .child(stars(
                        "end-rating",
                        book.open.manga.rating,
                        move |ui, rating| {
                            act(ui, |r, ui| r.rate(ui, manga, rating));
                        },
                    )),
            );
        }
        card
    }

    /// Before the first page: the way in, or what went wrong.
    fn nothing_yet(&self, ground: Ground, room: Room) -> El {
        let place = el()
            .key("opening")
            .absolute(0., room.points(room.corner[1]))
            .size(room.points(room.area[0]), room.points(room.area[1]))
            .center();
        let Some(e) = self.broken.get(&self.chapter) else {
            return place.child(
                el().transition(transition(false))
                    .enter_delay(0.2)
                    .child(spinner(28., ground.ink2)),
            );
        };
        place.child(
            col()
                .key("broken")
                .role("alert")
                .w((room.points(room.area[0]) - 40.).min(440.))
                .gap(10.)
                .items_center()
                .child(
                    icon(
                        if e.kind() == ErrorKind::Offline {
                            &icons::CLOUD_OFF
                        } else {
                            &icons::WARNING
                        },
                        28.,
                    )
                    .color(ground.ink2),
                )
                .child(
                    label(t("reader-chapter-failed"), display(27., 620.), ground.ink)
                        .align(Align::Center)
                        .wrap(),
                )
                .child(
                    label(sumiya_i18n::error(e), body(14., 460.).lh(21.), ground.ink2)
                        .align(Align::Center)
                        .w_full()
                        .wrap(),
                )
                .child(
                    row()
                        .pt(8.)
                        .gaps(8., 8.)
                        .justify_center()
                        .child(
                            button("retry-chapter", t("retry"))
                                .primary()
                                .glyph(&icons::REFRESH)
                                .on(|ui, tx| act(ui, |r, ui| r.retry(ui, tx, None))),
                        )
                        .child(button("leave-chapter", t("back")).glyph(&icons::BACK).on(
                            |ui, _| {
                                if ui.can_go(false) {
                                    ui.step(false)
                                } else {
                                    ui.start(Route::Home)
                                }
                            },
                        )),
                ),
        )
    }

    /// The magnifying glass: a second, larger drawing of the pages behind a round window.
    fn glass(&self, room: Room, ground: Ground) -> El {
        let c = p();
        let (size, power) = self.glass.get();
        let stage = self.stage.borrow();
        let origin = stage.origin();
        let version = if self.original {
            Version::Original
        } else {
            Version::Better
        };
        let zoom = f64::from(power) * stage.camera.scale();
        let large = Room {
            scale: room.scale,
            ..room
        };
        let mut sheet = el()
            .key("glass-sheet")
            .absolute(0., 0.)
            .size(size, size)
            .live_offset(&self.lens.inside);
        for placed in &stage.sheet.pages {
            if !stage.is_seen(placed) {
                continue;
            }
            let big = Placed {
                x: placed.x * zoom,
                y: (placed.y - origin) * zoom,
                w: placed.w * zoom,
                h: placed.h * zoom,
                columns: placed.columns.map(|(from, n)| (from * zoom, n * zoom)),
                ..*placed
            };
            let (a, b) = stage.rows(placed, 0.);
            let rows = ((f64::from(a) * zoom) as u32, (f64::from(b) * zoom) as u32);
            sheet = sheet.child(
                match self
                    .lens
                    .made
                    .get(&placed.page)
                    .and_then(|m| Some((m.size, m.image.as_ref()?)))
                {
                    Some((size, image)) if placed.columns.is_none() => {
                        let (w, h) = (
                            room.points(f64::from(size.0)),
                            room.points(f64::from(size.1)),
                        );
                        let snap = |v: f64| room.points(v.round());
                        image
                            .paint(w, h, room.scale as f32)
                            .absolute(snap(big.x), snap(big.y))
                    }
                    _ => self.paper(
                        &big,
                        self.engine.view(placed.page).as_ref(),
                        &version,
                        rows,
                        0.,
                        large,
                        ground,
                    ),
                },
            );
        }
        let mut inside = el()
            .absolute(0., 0.)
            .size(size, size)
            .fill(ground.fill)
            .child(sheet);
        if let Some(shader) = adjustment(&self.prefs.adjust) {
            inside = inside.shader(shader);
        }
        el().key("glass")
            .absolute(0., room.points(room.corner[1]))
            .size(size, size)
            .radius(size / 2.)
            .inert()
            .a11y_hidden()
            .live_offset(&self.lens.at)
            .shadow(4., 12., c.shadow)
            .shadow(18., 44., c.shadow)
            .transition(transition(false))
            .motion(Spring::NONE)
            .child(
                el().absolute(0., 0.)
                    .size(size, size)
                    .clip_rounded(size / 2.)
                    .child(inside),
            )
            .child(
                el().absolute(0., 0.)
                    .size(size, size)
                    .radius(size / 2.)
                    .border(2., c.accent),
            )
    }

    /// Captions and handles of a comparison.
    fn compare_marks(&self, ui: &Ui, compare: &Compare, room: Room) -> Vec<El> {
        let c = p();
        let point = |v: f64| room.points(v);
        let name = |version: &Version, page: PageId| -> String {
            match version {
                Version::Original if compare.kind == Kind::Pages => {
                    let mut name =
                        t_args("page-number", &[("page", &(page.index + 1).to_string())]);
                    let chapters: std::collections::HashSet<_> =
                        compare.pages_shown().map(|p| p.chapter).collect();
                    if chapters.len() > 1
                        && let Some(book) = self.books.get(&page.chapter)
                    {
                        name = format!("{} · {name}", book.open.manga.title);
                    }
                    name
                }
                Version::Original => t("reader-version-original").into_owned(),
                Version::Better => t("reader-version-better").into_owned(),
                Version::Model(id) => id.clone(),
            }
        };
        let caption = |key: String, words: String| {
            row()
                .key(key)
                .h((26. * frame().text).round())
                .px(9.)
                .gap(4.)
                .center_y()
                .radius(3.)
                .fill(c.rail.alpha(0.88))
                .child(label(words, body(12., 600.), c.ink).nowrap())
        };
        if !compare.covers() {
            let at = point((room.area[0] * compare.at).round());
            let height = point(room.area[1]);
            let page = compare.panes[0].page;
            return vec![
                el().key("divider")
                    .absolute(at - 1., 0.)
                    .size(2., height)
                    .fill(c.accent)
                    .inert(),
                row()
                    .key("divider-grip")
                    .role("slider")
                    .label(t("upscaling-compare"))
                    .range_value(compare.at * 100., 0., 100.)
                    .focusable(true)
                    .absolute(at - 14., height / 2. - 20.)
                    .size(28., 40.)
                    .center()
                    .radius(4.)
                    .fill(c.accent)
                    .shadow(2., 8., c.shadow)
                    .cursor(Cursor::ResizeEw)
                    .child(icon(&icons::COMPARE, 16.).color(c.on_accent))
                    .on_drag(|ui: &mut Ui, d, tx| {
                        tx.instant();
                        let x = d.window_point()[0];
                        act(ui, |r, _| {
                            let width = r.laid_for.get().points(r.laid_for.get().area[0]);
                            if let Some(compare) = &mut r.compare {
                                compare.at = f64::from(x / width.max(1.)).clamp(0.02, 0.98);
                            }
                        });
                    })
                    .on_step(|ui: &mut Ui, by, tx| {
                        tx.instant();
                        act(ui, |r, _| {
                            if let Some(compare) = &mut r.compare {
                                compare.at = (compare.at + f64::from(by) * 0.02).clamp(0.02, 0.98);
                            }
                        });
                    }),
                caption("left-name".into(), name(&compare.panes[0].version, page))
                    .pin(Some(10.), Some(10.), None, None)
                    .inert(),
                caption("right-name".into(), name(&compare.panes[1].version, page))
                    .pin(None, Some(10.), Some(48.), None)
                    .inert(),
            ];
        }
        let gray = compare
            .panes
            .first()
            .and_then(|p| self.engine.view(p.page))
            .is_none_or(|v| v.gray);
        let models = if compare.kind == Kind::Side {
            self.engine.models(gray)
        } else {
            Vec::new()
        };
        compare
            .panes
            .iter()
            .zip(compare.cells(&room))
            .enumerate()
            .map(|(i, (pane, cell))| {
                let mut line = row()
                    .key(format!("pane-name-{i}"))
                    .absolute(point(cell.corner[0]) + 8., point(cell.corner[1]) + 8.)
                    .gap(4.)
                    .center_y();
                if models.is_empty() {
                    line = line.child(caption(
                        format!("caption-{i}"),
                        name(&pane.version, pane.page),
                    ));
                } else {
                    // Any network that is here can be put against any other.
                    let mut names = vec![t("reader-version-original"), t("reader-version-better")];
                    names.extend(models.iter().map(|m| Cow::Owned(m.name.clone())));
                    let ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
                    let current = match &pane.version {
                        Version::Original => Some(0),
                        Version::Better => Some(1),
                        Version::Model(id) => ids.iter().position(|m| m == id).map(|n| n + 2),
                    };
                    line = line.child(select(
                        ui,
                        &format!("model-{i}"),
                        t("reader-version"),
                        names,
                        current,
                        190.,
                        move |ui, n| {
                            let version = match n {
                                0 => Version::Original,
                                1 => Version::Better,
                                n => Version::Model(ids[n - 2].clone()),
                            };
                            act(ui, |r, _| {
                                if let Some(pane) =
                                    r.compare.as_mut().and_then(|c| c.panes.get_mut(i))
                                {
                                    pane.version = version;
                                }
                                r.stale = true;
                            });
                        },
                    ));
                }
                if compare.kind == Kind::Pages {
                    let step = |suffix: &str, glyph, tip: &'static str, forward: bool| {
                        tool(format!("pane-{i}-{suffix}"), glyph, t(tip), move |ui, _| {
                            act(ui, |r, _| {
                                if let Some(compare) = &mut r.compare {
                                    compare.nudge(&r.books, i, forward);
                                }
                                r.stale = true;
                            });
                        })
                        .size(26., 26.)
                        .fill(c.rail.alpha(0.88))
                    };
                    line = line
                        .child(step("back", &icons::PREV, "command-reader-previous", false))
                        .child(step("on", &icons::NEXT, "command-reader-next", true));
                }
                line
            })
            .collect()
    }
}

/// Whole chapters missing between two numbers.
fn gap(before: f64, after: f64) -> Option<u32> {
    let missing = after.floor() - before.floor() - 1.;
    (1. ..1000.).contains(&missing).then_some(missing as u32)
}

/// A scroll can bring more of the page into sight without a redraw. Keep plain bands
/// underneath wherever the enhanced ones do not reach yet.
fn drawings<'a, T: Clone>(
    view: &'a View<T>,
    version: &Version,
    target: (u32, u32),
    rows: (u32, u32),
) -> [Option<Drawing<'a, T>>; 2] {
    let better = if *version == Version::Better && matches!(view.enhanced, Enhanced::Ready(_)) {
        view.better.best(target, rows)
    } else {
        None
    };
    let underneath = match &better {
        None => true,
        Some(Drawing::Full(_)) => false,
        Some(Drawing::Exact(f) | Drawing::Other(f)) => match &view.plain.fitted {
            Some(p) if p.size == f.size && view.plain.full.is_none() => {
                p.bands.iter().any(|b| !f.covers((b.from, b.to)))
            }
            _ => !f.covers((0, f.size.1)),
        },
    };
    let plain = if underneath {
        view.plain.best(target, rows)
    } else {
        None
    };
    [plain, better]
}

fn drawn(
    view: &View<PageTexture>,
    version: &Version,
    placed: &Placed,
    rows: (u32, u32),
    room: Room,
) -> Option<El> {
    let (w, h) = (room.points(placed.w), room.points(placed.h));
    let mut layers = drawings(view, version, placed.target(), rows)
        .into_iter()
        .flatten()
        .map(|drawing| match drawing {
            // Drawn at the size it was made for, not one pixel more or less.
            Drawing::Exact(f) => bands(f, f64::from(f.size.0), f64::from(f.size.1), room),
            Drawing::Other(f) => bands(f, placed.w, placed.h, room),
            Drawing::Full(image) => paint(image, w, h, room),
        });
    let page = layers.next()?;
    Some(match layers.next() {
        Some(above) => el()
            .size(w, h)
            .child(page.absolute(0., 0.))
            .child(above.absolute(0., 0.)),
        None => page,
    })
}
/// Ink drawn on nothing was meant for paper.
fn paint(image: &PageTexture, w: f32, h: f32, room: Room) -> El {
    let page = image.paint(w, h, room.scale as f32);
    if image.is_opaque() {
        page
    } else {
        el().size(w, h)
            .fill(Color::WHITE)
            .child(page.absolute(0., 0.))
    }
}
fn bands(f: &Fitted<PageTexture>, w: f64, h: f64, room: Room) -> El {
    let k = h / f64::from(f.size.1);
    let mut page = el().size(room.points(w), room.points(h));
    let snap = |v: u32| (f64::from(v) * k).round();
    for band in &f.bands {
        let (from, to) = (snap(band.from), snap(band.to));
        page = page.child(
            paint(&band.image, room.points(w), room.points(to - from), room)
                .absolute(0., room.points(from)),
        );
    }
    page
}
/// A page made by a chosen network, or the wait for it.
fn rendition(placed: &Placed, made: Option<&PageTexture>, room: Room, ground: Ground) -> El {
    let (w, h) = (room.points(placed.w), room.points(placed.h));
    let place = el()
        .absolute(room.points(placed.x), room.points(placed.y))
        .size(w, h);
    match made {
        Some(image) => place.child(image.paint(w, h, room.scale as f32)),
        None => place
            .center()
            .fill(ground.ink.alpha(0.045))
            .child(spinner(24., ground.ink2)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scrolling_past_an_enhanced_band_keeps_the_plain_page_underneath() {
        use sumiya_services::reading::{BAND, Band, Layers};

        let size = (900, 6 * BAND);
        let band = |from, image| Band {
            from,
            to: from + BAND,
            image,
        };
        let mut view = View {
            plain: Layers {
                fitted: Some(Fitted {
                    size,
                    bands: vec![band(0, 1), band(BAND, 2)],
                }),
                full: None,
            },
            better: Layers {
                fitted: Some(Fitted {
                    size,
                    bands: vec![band(0, 3)],
                }),
                full: None,
            },
            enhanced: Enhanced::Ready(2),
            ..View::default()
        };
        let rows = (BAND - 100, BAND + 100);
        let [Some(Drawing::Exact(plain)), Some(Drawing::Exact(better))] =
            drawings(&view, &Version::Better, size, rows)
        else {
            panic!("both versions should be visible");
        };
        assert!(plain.covers(rows));
        assert_eq!(better.bands[0].image, 3);
        view.better
            .fitted
            .as_mut()
            .unwrap()
            .bands
            .push(band(BAND, 4));
        let [None, Some(Drawing::Exact(better))] = drawings(&view, &Version::Better, size, rows)
        else {
            panic!("the enhanced page is complete");
        };
        assert!(better.covers(rows));
    }
    #[test]
    fn missing_chapters_are_counted() {
        assert_eq!(gap(3., 4.), None);
        assert_eq!(gap(3.5, 4.), None);
        assert_eq!(gap(3., 7.), Some(3));
        assert_eq!(gap(3.5, 5.), Some(1));
        assert_eq!(gap(9., 2.), None);
        assert_eq!(gap(1., 5000.), None);
    }
    #[test]
    fn words_can_be_read_on_any_ground() {
        for rgb in [0, 0x07080c, 0x464646, 0xffffff, 0xfaf0d2, 0x8a2010] {
            let g = Ground::new(rgb);
            let (a, b) = (g.fill.luminance(), g.ink.luminance());
            assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) > 4.5, "{rgb:06x}");
        }
    }
}
