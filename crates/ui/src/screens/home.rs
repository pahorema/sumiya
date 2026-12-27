//! Where one starts: what to go on with, and what is new.
use super::{
    Ctx,
    collections::{legend, mosaic, moved},
    library::{act, tiles, trouble},
    title::name_of,
};
use crate::{
    Reading, Route, Ui,
    kit::*,
    overlay::Item,
    state::{At, Screen},
};
use rune::{DragPayload, Image};
use std::{
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};
use sumiya_core::{Ctl, Error, Event, HomeSection, HomeSlot, MangaSummary, Priority, SortKey};
use sumiya_i18n::{Named, duration, number, relative, t, t_args, weekday_short};
use sumiya_services::{
    Backdrop,
    lists::{Gathered, HomePage, Reading as Resumed, Week},
};

/// Rows of covers may be long: a wide screen shows more of them.
const MAX: f32 = 2800.;

pub(super) struct MovedSection(pub HomeSection);

/// How far a row of covers is, and how much of it can be seen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Slide {
    at: f32,
    max: f32,
    view: f32,
}
impl Slide {
    /// Whether there is more on either side.
    fn ends(self) -> (bool, bool) {
        (self.at > 1., self.at < self.max - 1.)
    }
}

pub struct HomeScreen {
    ctx: Ctx,
    page: Option<Rc<HomePage>>,
    failed: Option<Error>,
    stale: bool,
    last: Instant,
    busy: bool,
    /// Sections are being put in order.
    editing: bool,
    landing: Option<usize>,
    place: Place,
    slides: HashMap<HomeSection, Slide>,
    wash: Option<((i64, Backdrop), Image)>,
    painting: Option<(i64, Backdrop)>,
}
fn screen(ui: &mut Ui, f: impl FnOnce(&mut HomeScreen, &mut Ui)) {
    ui.with::<HomeScreen, _>(f);
}
fn slots(ui: &Ui) -> Vec<HomeSlot> {
    HomeSlot::complete(&ui.settings().home)
}

impl HomeScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx) -> Self {
        let mut s = Self {
            ctx,
            page: None,
            failed: None,
            stale: false,
            last: Instant::now(),
            busy: false,
            editing: false,
            landing: None,
            place: Place::default(),
            slides: HashMap::new(),
            wash: None,
            painting: None,
        };
        s.load(ui);
        s
    }
    fn load(&mut self, ui: &mut Ui) {
        self.stale = false;
        self.last = Instant::now();
        self.busy = true;
        let sections = slots(ui)
            .into_iter()
            .filter(|s| s.visible)
            .map(|s| s.section)
            .collect();
        let app = ui.app.clone();
        let page = self.ctx.page;
        ui.work(
            &self.ctx.scope,
            async move { app.home_page(sections).await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    s.busy = false;
                    match result {
                        Ok(found) => {
                            s.failed = None;
                            s.page = Some(Rc::new(found));
                        }
                        Err(e) => s.failed = Some(e),
                    }
                });
            },
        );
    }
    fn paint(&mut self, ui: &mut Ui) {
        let Some(first) = self.page.as_ref().and_then(|p| p.reading.first()) else {
            return;
        };
        let c = p();
        let wide = ((room() * frame().scale / 2.) as u32)
            .div_ceil(160)
            .clamp(2, 10)
            * 160;
        let look = Backdrop {
            width: wide,
            height: 220,
            ground: super::title::hex(c.bg),
            ink: super::title::hex(c.ink2),
        };
        let (id, key) = (
            first.title.id,
            (first.title.cover_revision ^ first.title.id.0 << 16, look),
        );
        if self.painting == Some(key) {
            return;
        }
        if self
            .wash
            .as_ref()
            .is_some_and(|((_, old), _)| old.ground != look.ground)
        {
            self.wash = None;
        }
        self.painting = Some(key);
        let app = ui.app.clone();
        let page = self.ctx.page;
        let ctl = Ctl::new(Priority::Visible).cancel_with(self.ctx.scope.clone());
        ui.work(
            &self.ctx.scope,
            async move { app.backdrop(id, look, &ctl).await },
            move |ui, result, _| {
                let image = result.ok().map(|picture| ui.covers.image(picture));
                ui.with_page::<Self, _>(page, |s, _| {
                    if s.painting == Some(key) {
                        s.wash = image.map(|image| (key, image));
                    }
                });
            },
        );
    }

    fn section(
        &self,
        ui: &Ui,
        page: &HomePage,
        section: HomeSection,
        width: f32,
        g: f32,
    ) -> Option<El> {
        let line = |m: &MangaSummary, words: String, w: f32| {
            let (press, middle, menu) = (m.clone(), m.id, m.id);
            tiles::ready(
                tiles::story(ui, format!("{}-{}", section.code(), m.id), m, w, words),
                m,
            )
            .on_press(move |ui: &mut Ui, tx: &mut Tx| tiles::press(ui, tx, &press))
            .on_middle_press(move |ui: &mut Ui| ui.open_tab(Route::Manga(middle), false))
            .on_secondary_press(move |ui: &mut Ui, at, _| {
                act::menu(ui, vec![menu], (at.x, at.y), act::From::Anywhere)
            })
        };
        let w = f32::from(ui.settings().appearance.cover_width)
            .clamp(120., 200.)
            .min(width * 0.4);
        let tiles: Vec<El> = match section {
            HomeSection::Continue | HomeSection::Statistics => return None,
            HomeSection::Releases => page
                .releases
                .iter()
                .map(|r| {
                    let words = if r.count > 1 {
                        t_args(
                            "home-new-count",
                            &[
                                ("count", &r.count.to_string()),
                                ("when", &relative(r.release.detected)),
                            ],
                        )
                    } else {
                        r.release.chapter_title.clone()
                    };
                    line(&r.title, words, w)
                })
                .collect(),
            HomeSection::Added => page
                .added
                .iter()
                .map(|m| line(m, m.added.map(relative).unwrap_or_default(), w))
                .collect(),
            HomeSection::Favourites => page
                .favourites
                .iter()
                .map(|m| line(m, tiles::left(m), w))
                .collect(),
            HomeSection::Suggestions => page
                .suggestions
                .iter()
                .map(|s| {
                    let why = match &s.because {
                        Some(title) => t_args("home-because", &[("title", title)]),
                        None => s.shared.join(", "),
                    };
                    line(&s.title, why, w)
                })
                .collect(),
            HomeSection::Collections => {
                let w = (w * 1.34).min(width * 0.7);
                page.collections.iter().map(|g| shelf(ui, g, w)).collect()
            }
        };
        if tiles.is_empty() {
            return None;
        }
        Some(self.strip(section, tiles, g))
    }

    /// A row that slides sideways: with Shift and the wheel, by dragging, with the arrows
    /// beside its title, and with the arrow keys.
    fn strip(&self, section: HomeSection, tiles: Vec<El>, g: f32) -> El {
        let slide = self.slides.get(&section).copied().unwrap_or_default();
        let key = format!("strip-{}", section.code());
        let arrow =
            |name: &'static str, glyph: &'static Icon, tip: &'static str, by: f32, on: bool| {
                let key = key.clone();
                tool(format!("{key}-{name}"), glyph, t(tip), move |ui, tx| {
                    let Some(s) = ui
                        .screen::<Self>()
                        .and_then(|s| s.slides.get(&section))
                        .copied()
                    else {
                        return;
                    };
                    tx.scroll_to(
                        key.clone(),
                        (s.at + by * s.view * 0.85).clamp(0., s.max),
                        0.,
                    );
                })
                .disabled(!on)
                .opacity(if on { 1. } else { 0.3 })
            };
        let all: Option<fn(&mut Ui, &mut Tx)> = match section {
            HomeSection::Releases => Some(|ui, _| ui.start(Route::Updates)),
            HomeSection::Collections => Some(|ui, _| ui.start(Route::Collections)),
            HomeSection::Added => Some(|ui, _| {
                ui.change(|s| {
                    s.library.sort = SortKey::Added;
                    s.library.descending = true;
                });
                ui.start(Route::Library);
            }),
            _ => None,
        };
        let mut tail = row().gap(2.).center_y();
        if let Some(all) = all {
            tail = tail.child(
                button(format!("{key}-all"), t("home-see-all"))
                    .quiet()
                    .on(all),
            );
        }
        if !frame().mobile && slide.max > 1. {
            let (back, on) = slide.ends();
            tail = tail
                .child(arrow("back", &icons::PREV, "previous", -1., back))
                .child(arrow("on", &icons::NEXT, "next", 1., on));
        }
        col()
            .key(format!("section-{}", section.code()))
            .w_full()
            .gap(10.)
            .child(heading(section, Some(tail)).px(g))
            .child(
                row()
                    .key(key)
                    .w_full()
                    .scroll_x()
                    .scroll_mouse_drag(true)
                    .scroll_margin(g)
                    .on_scroll_offset_state(move |ui: &mut Ui, at, tx| {
                        if frame().mobile {
                            tx.live_only();
                            return;
                        }
                        let now = Slide {
                            at: at.offset[0],
                            max: at.max[0],
                            view: at.viewport[0],
                        };
                        let changed = ui.with::<Self, _>(|s, _| {
                            let before = s.slides.insert(section, now).unwrap_or_default();
                            before.ends() != now.ends() || (before.max > 1.) != (now.max > 1.)
                        });
                        // Only the arrows depend on it, and only at the ends.
                        if changed != Some(true) {
                            tx.live_only();
                        }
                    })
                    .child(
                        row()
                            .px(g)
                            .pb(4.)
                            .pt(2.)
                            .gap(dense(22., 18., 14.))
                            .items_start()
                            .focus_group()
                            .children(tiles),
                    ),
            )
    }

    /// The band at the top: the book one was in the middle of, and the ones before it.
    fn resume(&self, ui: &Ui, list: &[Resumed], width: f32, g: f32) -> El {
        let c = p();
        let Some(first) = list.first() else {
            return el();
        };
        let mut band = el().key("resume").w_full();
        if let Some((_, image)) = &self.wash {
            band = band.child(
                el().key("wash")
                    .pin(Some(0.), Some(0.), Some(0.), Some(0.))
                    .pixels_fit(image.pixels(), rune::SurfaceFit::Stretch)
                    .transition(transition(false))
                    .inert()
                    .a11y_hidden(),
            );
        }
        let split = width >= 900.;
        let cover_w = match width {
            w if w >= 1300. => 236.,
            w if w >= 900. => 196.,
            w if w >= 520. => 156.,
            _ => 116.,
        };
        let m = &first.title;
        let pages = first.chapter.pages;
        let page = first.resume.page + 1;
        let (open, menu) = (m.clone(), m.id);
        let chapter = first.chapter.id;
        let place = if first.resume.started {
            match pages {
                Some(n) => t_args(
                    "home-page-left",
                    &[("page", &page.to_string()), ("pages", &n.to_string())],
                ),
                None => format!("{} {page}", t("page")),
            }
        } else {
            tiles::left(m)
        };
        let share = match pages {
            Some(n) if first.resume.started => page as f32 / n.max(1) as f32,
            _ => m.counts.fraction(),
        };
        let art = tiles::ready(el(), m)
            .key("resume-cover")
            .role("link")
            .label(m.title.clone())
            .focusable(true)
            .cursor(Cursor::Pointer)
            .radius(3.)
            .shadow(6., 18., c.shadow)
            .shadow(20., 50., c.shadow)
            .press_scale(0.985)
            .child(tiles::art(ui, m, cover_w, tiles::cover_height(cover_w)))
            .on_press(move |ui: &mut Ui, tx: &mut Tx| tiles::press(ui, tx, &open))
            .on_secondary_press(move |ui: &mut Ui, at, _| {
                act::menu(ui, vec![menu], (at.x, at.y), act::From::Anywhere)
            });
        let size = if width >= 1300. {
            38.
        } else if width >= 520. {
            30.
        } else {
            22.
        };
        let words = col()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .gap(8.)
            .child(label(t("home-section-continue"), body(12.5, 600.), c.ink2).truncate())
            .child(
                label(m.title.clone(), display(size, 650.), c.ink)
                    .role("heading")
                    .level(2)
                    .w_full()
                    .wrap()
                    .max_lines(3),
            )
            .child(
                label(name_of(&first.chapter), body(15., 560.), c.ink)
                    .w_full()
                    .wrap()
                    .max_lines(2),
            )
            .child(label(place, body(13., 480.), c.ink2))
            .child(
                el().w_full()
                    .max_w(360.)
                    .pt(4.)
                    .pb(10.)
                    .child(meter_with(share, 4., c.accent)),
            )
            .child(
                button(
                    "resume-read",
                    t(if first.resume.started {
                        "title-resume"
                    } else {
                        "title-go-on"
                    }),
                )
                .primary()
                .glyph(&icons::PLAY)
                .on(move |ui, _| {
                    ui.go(Route::Read(Reading {
                        chapter,
                        at: At::Resume,
                    }))
                })
                .self_start(),
            );
        let hero = row()
            .gap(if width >= 520. { 30. } else { 16. })
            .items_center()
            .child(art)
            .child(words);
        let others: Vec<El> = list
            .iter()
            .skip(1)
            .take(if width >= 2100. {
                8
            } else if split {
                6
            } else {
                4
            })
            .map(|r| next_up(ui, r))
            .collect();
        let content = if split && !others.is_empty() {
            // As many columns as fit, of at most four titles each.
            let room = if width >= 2100. {
                3
            } else if width >= 1400. {
                2
            } else {
                1
            };
            let cols = room.min(others.len().div_ceil(3)).max(1);
            let side = cols as f32 * 340. - 40.;
            let each = others.len().div_ceil(cols).min(4);
            let mut rest = others.into_iter();
            let lists: Vec<El> = (0..cols)
                .map(|_| {
                    col()
                        .grow(1.)
                        .shrink()
                        .min_w(0.)
                        .w_frac(1. / cols as f32)
                        .children(rest.by_ref().take(each))
                })
                .collect();
            row()
                .w_full()
                .gap(48.)
                .items_center()
                .child(hero.grow(1.).shrink().min_w(0.))
                .child(row().w(side).gap(24.).items_start().children(lists))
        } else {
            let mut block = col().w_full().gap(20.).child(hero.w_full());
            if !others.is_empty() {
                block = block.child(col().w_full().children(others));
            }
            block
        };
        band.child(el().w_full().px(g).pt(18.).pb(30.).child(content))
    }

    fn week(&self, week: &Week, width: f32, g: f32) -> El {
        let c = p();
        let fact = |value: String, name: String| {
            col()
                .gap(2.)
                .child(label(value, figures(27., 620.), c.ink).nowrap())
                .child(label(name, body(12.5, 460.), c.ink3).nowrap())
        };
        let most = week
            .days
            .iter()
            .map(|d| d.seconds)
            .max()
            .unwrap_or(0)
            .max(1);
        let bars = row()
            .gap(9.)
            .items_end()
            .role("img")
            .label(t("home-section-statistics"))
            .children(week.days.iter().map(|d| {
                let h = if d.seconds == 0 {
                    3.
                } else {
                    (d.seconds as f32 / most as f32 * 44.).max(6.)
                };
                col()
                    .items_center()
                    .justify_end()
                    .h(66.)
                    .gap(5.)
                    .help(duration(d.seconds))
                    .child(el().size(20., h).radius(2.).fill(if d.seconds == 0 {
                        c.line_strong
                    } else {
                        c.accent
                    }))
                    .child(label(
                        weekday_short(d.day.weekday()),
                        body(10.5, 500.),
                        c.ink3,
                    ))
            }));
        let mut line = row()
            .w_full()
            .gaps(18., if width < 700. { 30. } else { 56. })
            .center_y()
            .flex_wrap()
            .child(fact(
                duration(week.seconds),
                t("statistics-time").into_owned(),
            ))
            .child(fact(
                number(f64::from(week.chapters)),
                t("statistics-chapters").into_owned(),
            ))
            .child(fact(
                number(week.pages as f64),
                t("statistics-pages").into_owned(),
            ));
        if week.streak.current > 1 {
            line = line.child(fact(
                number(f64::from(week.streak.current)),
                t("statistics-streak").into_owned(),
            ));
        }
        line = line.child(el().grow(1.).min_w(0.)).child(bars);
        let tail = button("week-all", t("home-see-all"))
            .quiet()
            .on(|ui, _| ui.start(Route::Statistics));
        col()
            .key("section-week")
            .w_full()
            .px(g)
            .gap(14.)
            .child(heading(HomeSection::Statistics, Some(tail)))
            .child(line)
    }

    /// Sections as lines to be moved, shown or hidden.
    fn arrange(&self, ui: &Ui, g: f32) -> El {
        let c = p();
        let slots = slots(ui);
        let last = slots.len() - 1;
        let mut list = col().w_full().max_w(720.);
        for (i, slot) in slots.iter().enumerate() {
            let section = slot.section;
            let key = format!("slot-{}", section.code());
            let mut entry = line(key.clone())
                .focusable(true)
                .role("listitem")
                .label(section.name())
                .children((!frame().mobile).then(|| {
                    icon(&icons::DRAG, 16.)
                        .color(c.ink3)
                        .help(t("drag-to-reorder"))
                }))
                .child(
                    label(
                        section.name(),
                        body(14.5, 600.),
                        if slot.visible { c.ink } else { c.ink3 },
                    )
                    .grow(1.)
                    .shrink()
                    .truncate(),
                )
                .child(
                    tool(
                        format!("{key}-up"),
                        &icons::UP,
                        t("move-up"),
                        move |ui, _| place(ui, section, i.saturating_sub(1)),
                    )
                    .disabled(i == 0)
                    .opacity(if i == 0 { 0.3 } else { 1. }),
                )
                .child(
                    tool(
                        format!("{key}-down"),
                        &icons::DOWN,
                        t("move-down"),
                        move |ui, _| place(ui, section, i + 2),
                    )
                    .disabled(i == last)
                    .opacity(if i == last { 0.3 } else { 1. }),
                )
                .child(switch(
                    format!("{key}-show"),
                    section.name(),
                    slot.visible,
                    move |ui, on| set_visible(ui, section, on),
                ));
            if frame().mobile {
                list = list.child(entry);
                continue;
            }
            entry = entry
                .draggable(move |_: &Ui| Some(DragPayload::new(MovedSection(section))))
                .drag_preview_label(section.name())
                .accepts_payload(|_: &Ui, payload| payload.is::<MovedSection>())
                .on_payload_hover(move |ui: &mut Ui, hover, _| {
                    screen(ui, |s, _| {
                        s.landing = (hover.phase() != rune::PayloadHoverPhase::Leave).then_some(i)
                    });
                })
                .on_payload_drop_as(move |ui: &mut Ui, moved: &MovedSection, _, _| {
                    place(ui, moved.0, i)
                });
            if self.landing == Some(i) {
                entry = entry.child(
                    el().absolute(0., -1.5)
                        .size(720., 3.)
                        .fill(c.accent)
                        .inert(),
                );
            }
            list = list.child(entry);
        }
        scroller(
            "home-arrange",
            col()
                .w_full()
                .px(g)
                .pb(40.)
                .gap(14.)
                .child(
                    label(
                        t("home-edit-hint"),
                        body(13.5, 450.).lh((20. * frame().text).round()),
                        c.ink2,
                    )
                    .w_full()
                    .wrap(),
                )
                .child(list),
        )
    }
}

/// Drop before the section at `to`, or at the end if there is none.
pub(super) fn place(ui: &mut Ui, section: HomeSection, to: usize) {
    ui.change(|s| {
        if let Some(&slot) = s.home.iter().find(|slot| slot.section == section) {
            s.home = moved(&s.home, slot, to);
        }
    });
    screen(ui, |s, _| s.landing = None);
}
fn set_visible(ui: &mut Ui, section: HomeSection, on: bool) {
    let mut slots = slots(ui);
    for slot in &mut slots {
        if slot.section == section {
            slot.visible = on;
        }
    }
    ui.change(|s| s.home = slots);
    screen(ui, |s, ui| s.load(ui));
}

/// The name of a section; a menu on it moves it or hides it.
fn heading(section: HomeSection, tail: Option<El>) -> El {
    crate::kit::section(section.name(), tail)
        .key(format!("heading-{}", section.code()))
        .on_secondary_press(move |ui: &mut Ui, at, _| {
            let slots = slots(ui);
            let i = slots.iter().position(|s| s.section == section).unwrap_or(0);
            let items = vec![
                Item::new("section-up", t("move-up"), move |ui, _| {
                    place(ui, section, i.saturating_sub(1))
                })
                .glyph(&icons::UP)
                .enabled(i > 0),
                Item::new("section-down", t("move-down"), move |ui, _| {
                    place(ui, section, i + 2)
                })
                .glyph(&icons::DOWN)
                .enabled(i + 1 < slots.len()),
                Item::new("section-hide", t("home-hide"), move |ui, _| {
                    set_visible(ui, section, false)
                })
                .glyph(&icons::EYE),
                Item::rule(),
                Item::new("section-edit", t("home-edit"), |ui, _| {
                    screen(ui, |s, _| s.editing = true)
                })
                .glyph(&icons::EDIT),
            ];
            ui.overlays().context_menu(at.x, at.y, items);
        })
}
fn shelf(ui: &Ui, g: &Gathered, w: f32) -> El {
    let id = g.collection.id;
    col()
        .key(format!("home-collection-{id}"))
        .role("button")
        .label(g.collection.name.clone())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w(w)
        .gap(8.)
        .hover_group()
        .press_scale(0.985)
        .child(mosaic(ui, &g.titles, w))
        .child(legend(&g.collection))
        .on_press(move |ui: &mut Ui, tx: &mut Tx| {
            if tx.mods().cmd {
                ui.open_tab(Route::Collection(id), false);
            } else {
                ui.go(Route::Collection(id));
            }
        })
        .on_middle_press(move |ui: &mut Ui| ui.open_tab(Route::Collection(id), false))
}
/// One of the titles read before the last one.
fn next_up(ui: &Ui, r: &Resumed) -> El {
    let c = p();
    let m = &r.title;
    let (chapter, id) = (r.chapter.id, m.id);
    let share = match r.chapter.pages {
        Some(n) if r.resume.started => (r.resume.page + 1) as f32 / n.max(1) as f32,
        _ => m.counts.fraction(),
    };
    row()
        .key(format!("next-{id}"))
        .role("button")
        .label(format!(
            "{}: {}, {}",
            t("title-resume"),
            m.title,
            name_of(&r.chapter)
        ))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .py(8.)
        .px(8.)
        .gap(14.)
        .center_y()
        .radius(4.)
        .hover(c.hover)
        .press(c.press)
        .child(tiles::art(ui, m, 46., 69.))
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .gap(4.)
                .child(label(m.title.clone(), body(13.5, 600.), c.ink).truncate())
                .child(label(name_of(&r.chapter), body(12., 450.), c.ink2).truncate())
                .child(el().w_full().pt(3.).child(meter(share))),
        )
        .on_press(move |ui: &mut Ui, tx: &mut Tx| {
            let to = Route::Read(Reading {
                chapter,
                at: At::Resume,
            });
            if tx.mods().cmd {
                ui.open_tab(to, false)
            } else {
                ui.go(to)
            }
        })
        .on_secondary_press(move |ui: &mut Ui, at, _| {
            act::menu(ui, vec![id], (at.x, at.y), act::From::Anywhere)
        })
}

/// The first page anyone sees: three ways to begin, and files can simply be dropped.
fn welcome(ui: &Ui, width: f32, g: f32) -> El {
    let c = p();
    let way = |key: &'static str,
               glyph: &'static Icon,
               title: &'static str,
               note: &'static str,
               primary: bool,
               run: fn(&mut Ui, &mut Tx)| {
        row()
            .key(key)
            .role("button")
            .label(t(title))
            .focusable(true)
            .cursor(Cursor::Pointer)
            .w_full()
            .min_h((76. * frame().text).round())
            .px(18.)
            .py(14.)
            .gap(18.)
            .center_y()
            .radius(5.)
            .fill(if primary { c.accent } else { c.surface })
            .border(1., if primary { c.accent } else { c.line })
            .hover(if primary {
                Color::BLACK.alpha(0.07)
            } else {
                c.hover
            })
            .press(c.press)
            .press_scale(0.99)
            .child(icon(glyph, 24.).color(if primary { c.on_accent } else { c.accent_ink }))
            .child(
                col()
                    .grow(1.)
                    .shrink()
                    .gap(3.)
                    .child(
                        label(
                            t(title),
                            body(15., 640.),
                            if primary { c.on_accent } else { c.ink },
                        )
                        .w_full()
                        .wrap(),
                    )
                    .child(
                        label(
                            t(note),
                            body(12.5, 460.).lh((18. * frame().text).round()),
                            if primary {
                                c.on_accent.alpha(0.78)
                            } else {
                                c.ink2
                            },
                        )
                        .w_full()
                        .wrap(),
                    ),
            )
            .child(icon(&icons::NEXT, 15.).color(if primary { c.on_accent } else { c.ink3 }))
            .on_press(run)
    };
    let words = col()
        .grow(1.)
        .shrink()
        .min_w(0.)
        .max_w(590.)
        .gap(12.)
        .children(
            frame()
                .mobile
                .then(|| row().w_full().justify_center().pb(8.).child(ui.brand(72.))),
        )
        .child(
            label(
                t("welcome-title"),
                display(
                    if frame().mobile {
                        28.
                    } else if width < 620. {
                        34.
                    } else {
                        48.
                    },
                    660.,
                ),
                c.ink,
            )
            .role("heading")
            .level(1)
            .w_full()
            .align(if frame().mobile {
                Align::Center
            } else {
                Align::Start
            })
            .wrap(),
        )
        .child(
            label(
                t("welcome-body"),
                body(15.5, 450.).lh((23. * frame().text).round()),
                c.ink2,
            )
            .w_full()
            .align(if frame().mobile {
                Align::Center
            } else {
                Align::Start
            })
            .wrap()
            .pb(14.),
        )
        .child(way(
            "welcome-folder",
            &icons::FOLDER_PLUS,
            "library-folder-add",
            "library-folders-hint",
            true,
            crate::files::follow,
        ))
        .child(way(
            "welcome-file",
            &icons::FILE,
            "open-file",
            "welcome-file-hint",
            false,
            |ui, tx| crate::files::open(ui, tx, false),
        ))
        .child(way(
            "welcome-sources",
            &icons::EXTENSIONS,
            "welcome-repository",
            "welcome-sources-hint",
            false,
            |ui, _| ui.start(Route::Extensions),
        ))
        .children((!frame().mobile).then(|| {
            label(t("welcome-drop"), body(13., 450.), c.ink3)
                .w_full()
                .wrap()
                .pt(8.)
        }));
    let mut block = row()
        .w_full()
        .gap(72.)
        .center_y()
        .justify_center()
        .child(words);
    if width >= 1000. {
        block = block.child(spines(ui, (width * 0.32).min(460.)));
    }
    scroller(
        "welcome",
        col()
            .w_full()
            .min_h(frame().page() + touch(0., BAR) - 1.)
            .justify_center()
            .px(g)
            .py(36.)
            .child(block),
    )
}
/// A shelf still to be filled: blank spines, and one in the spot colour coming forward.
fn spines(ui: &Ui, width: f32) -> El {
    let c = p();
    const BOOKS: [(f32, f32, u8); 11] = [
        (30., 0.78, 0),
        (22., 0.70, 1),
        (38., 0.86, 0),
        (26., 0.74, 2),
        (26., 0.74, 2),
        (44., 0.94, 3),
        (20., 0.66, 1),
        (34., 0.82, 0),
        (28., 0.72, 2),
        (24., 0.88, 1),
        (32., 0.76, 0),
    ];
    let total: f32 = BOOKS.iter().map(|b| b.0 + 4.).sum();
    let unit = width / total;
    let height = 380.;
    row()
        .w(width)
        .h(height)
        .gap(4. * unit)
        .items_end()
        .pb(3.)
        .border_sides([0., 0., 3., 0.], c.line_strong)
        .a11y_hidden()
        .children(BOOKS.into_iter().map(|(w, h, tone)| {
            let (w, h) = (w * unit, h * height);
            let (fill, ink) = match tone {
                0 => (c.surface, c.line_strong),
                1 => (c.raised, c.ink3),
                2 => (c.line, c.ink3),
                _ => (c.accent, c.on_accent),
            };
            let mut book = el()
                .size(w, h)
                .corners([2., 2., 0., 0.])
                .fill(fill)
                .child(
                    el().absolute(w * 0.2, h * 0.09)
                        .size(w * 0.6, 2.)
                        .fill(ink.alpha(0.6)),
                )
                .child(
                    el().absolute(w * 0.2, h * 0.87)
                        .size(w * 0.6, 2.)
                        .fill(ink.alpha(0.6)),
                );
            if tone == 3 {
                book = book
                    .mb(14.)
                    .child(ui.brand(w * 0.84).absolute(w * 0.08, h * 0.14));
            }
            book
        }))
}

impl Screen for HomeScreen {
    fn is_loaded(&self) -> bool {
        self.page.is_some()
    }
    fn title(&self, _: &Ui) -> String {
        t("nav-home").into_owned()
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let g = gutter(MAX);
        let width = (room() - 2. * g).floor();
        if let Some(e) = &self.failed {
            return col()
                .w_full()
                .h_full()
                .pt(24.)
                .pb(24.)
                .child(trouble(e, g, |ui, _| {
                    screen(ui, |s, ui| {
                        s.failed = None;
                        s.load(ui);
                    });
                }));
        }
        if self.editing {
            return Sheet::new(t("home-edit"), self.arrange(ui, g))
                .max(MAX)
                .tool(button("home-done", t("done")).primary().on(|ui, _| {
                    screen(ui, |s, ui| {
                        s.editing = false;
                        s.load(ui);
                    });
                }))
                .build();
        }
        let Some(page) = &self.page else {
            return col().w_full().px(g).pt(40.).child(skeleton());
        };
        if page.kept == 0 && page.reading.is_empty() {
            return welcome(ui, width, g);
        }
        let mut content = col().w_full().pb(44.).gap(dense(42., 36., 26.));
        let mut any = false;
        for (i, slot) in slots(ui).into_iter().filter(|s| s.visible).enumerate() {
            let block = match slot.section {
                HomeSection::Continue if !page.reading.is_empty() => {
                    Some(self.resume(ui, &page.reading, width, g))
                }
                HomeSection::Statistics => page.week.as_ref().map(|w| self.week(w, width, g)),
                section => self.section(ui, page, section, width, g),
            };
            let Some(block) = block else { continue };
            // The band goes up to the edge; anything else needs some air.
            let air = i == 0 && slot.section != HomeSection::Continue;
            content = content.child(if air || (!any && slot.section != HomeSection::Continue) {
                block.pt(26.)
            } else {
                block
            });
            any = true;
        }
        if !any {
            content = content.child(el().w_full().px(g).pt(90.).child(empty(
                t("empty-home"),
                t("empty-home-library"),
                vec![
                        button("to-library", t("nav-library"))
                            .primary()
                            .glyph(&icons::LIBRARY)
                            .on(|ui, _| ui.start(Route::Library)),
                    ],
                false,
            )));
        }
        content = content.child(
            row().w_full().px(g).child(
                button("home-edit", t("home-edit"))
                    .quiet()
                    .glyph(&icons::ADJUST)
                    .on(|ui, _| screen(ui, |s, _| s.editing = true))
                    .ml(-11.),
            ),
        );
        crate::shell::home(
            ui,
            el().w_full()
                .h_full()
                .child(col().w_full().h_full().child(scroller_at(
                    "home-scroll",
                    &self.place,
                    content,
                ))),
        )
    }
    fn event(&mut self, _: &mut Ui, event: &Event) {
        if matches!(
            event,
            Event::Library | Event::Manga(_) | Event::Chapters(..) | Event::Collections
        ) {
            self.stale = true;
        }
    }
    fn takes_back(&self) -> bool {
        self.editing
    }
    fn key(&mut self, ui: &mut Ui, e: &rune::KeyEvent, _: &mut Tx) -> bool {
        if frame().mobile && self.editing && e.key == rune::Key::Escape {
            self.editing = false;
            self.load(ui);
            return true;
        }
        false
    }
    fn tick(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        if self.stale && !self.busy && !self.editing {
            // The whole page is asked again: not at every step of a long update.
            const REST: Duration = Duration::from_millis(700);
            match REST.checked_sub(self.last.elapsed()) {
                Some(wait) if !wait.is_zero() => tx.wake_after(wait),
                _ => self.load(ui),
            }
        }
        self.paint(ui);
        false
    }
    fn shown(&mut self, _: &mut Ui) {
        self.stale = true;
    }
}
