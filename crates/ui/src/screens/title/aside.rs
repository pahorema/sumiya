//! What stands beside the chapters: time, places on the shelves, other sources, marked
//! pages, notes.
use super::{TitleScreen, migrate, screen};
use crate::{
    Reading, Route, Ui,
    kit::*,
    screens::library::{
        assign::{Assign, Kind},
        filters::pick_of,
        show, tiles,
    },
    state::At,
};
use std::time::Instant;
use sumiya_core::{MangaId, MarkKind, NoticeLevel, RuleField};
use sumiya_i18n::{date, day, duration, number, t, t_args};

impl TitleScreen {
    pub(super) fn aside(&self, ui: &Ui, width: f32) -> El {
        let c = p();
        let Some(page) = &self.page else {
            return col().w(width);
        };
        let m = &page.title;
        let id = self.id;
        let mut side = col().w_full().pt(10.).pb(28.).gap(26.);

        let time = &page.time;
        let mut facts: Vec<(Cow<'static, str>, String)> = Vec::new();
        if time.totals.seconds > 0 {
            facts.push((t("title-time"), duration(time.totals.seconds)));
            if time.totals.pages_per_minute > 0. {
                let pace = t_args(
                    "title-pace-value",
                    &[(
                        "pages",
                        &number(f64::from(
                            (time.totals.pages_per_minute * 10.).round() / 10.,
                        )),
                    )],
                );
                facts.push((t("title-pace"), pace));
            }
            if let Some(left) = time.left {
                facts.push((
                    t("title-time-left"),
                    t_args("title-about", &[("time", &duration(left))]),
                ));
            }
        }
        facts.extend(time.first.map(|at| (t("title-first-read"), date(at))));
        facts.extend(m.counts.visited.map(|at| (t("sort-last-read"), date(at))));
        if let Some(next) = &page.next {
            facts.push((
                t("title-next-release"),
                t_args("title-about", &[("time", &day(next.day))]),
            ));
        }
        if m.counts.total > 0 {
            side = side.child(
                block(t("title-progress"), None)
                    .child(tiles::progress(m))
                    .child(table(facts)),
            );
        }

        let shelf = |kind: Kind, names: &[String], field: RuleField| {
            let key = format!("{kind:?}").to_lowercase();
            let mut line = row().w_full().gaps(6., 6.).flex_wrap();
            for (i, name) in names.iter().enumerate() {
                let value = name.clone();
                line = line.child(
                    row()
                        .key(format!("{key}-{i}"))
                        .role("link")
                        .label(name.clone())
                        .focusable(true)
                        .h((26. * frame().text).round())
                        .px(9.)
                        .center()
                        .radius(3.)
                        .fill(c.accent_soft)
                        .hover(c.hover)
                        .cursor(Cursor::Pointer)
                        .child(
                            label(name.clone(), body(12., 580.), c.accent_ink)
                                .nowrap()
                                .max_w(width - 24.)
                                .truncate(),
                        )
                        .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                            show(ui, tx, pick_of(field, &value, None))
                        }),
                );
            }
            line.child(add(format!("{key}-add"), move |ui, tx| {
                Assign::open(ui, tx, vec![id], kind)
            }))
        };
        side = side.child(block(t("rules-categories"), None).child(shelf(
            Kind::Category,
            &m.categories,
            RuleField::Category,
        )));
        side = side.child(block(t("rules-tags"), None).child(shelf(
            Kind::Tag,
            &m.tags,
            RuleField::Tag,
        )));

        if !page.marks.is_empty() {
            let mut list = col().w_full();
            for mark in page.marks.iter().take(8) {
                let (chapter, at) = (mark.chapter, mark.page);
                let line = t_args(
                    "mark-place",
                    &[
                        ("chapter", &mark.chapter_title),
                        ("page", &(at + 1).to_string()),
                    ],
                );
                let glyph = if mark.kind == MarkKind::Favourite {
                    &icons::HEART_ON
                } else {
                    &icons::BOOKMARK_ON
                };
                list = list.child(
                    row()
                        .key(format!("mark-{}", mark.id))
                        .role("link")
                        .label(line.clone())
                        .focusable(true)
                        .w_full()
                        .min_h(34.)
                        .py(5.)
                        .gap(10.)
                        .center_y()
                        .radius(3.)
                        .hover(c.hover)
                        .cursor(Cursor::Pointer)
                        .child(icon(glyph, 14.).color(c.accent_ink))
                        .child(
                            col()
                                .grow(1.)
                                .shrink()
                                .min_w(0.)
                                .gap(1.)
                                .child(label(line, body(12.5, 520.), c.ink).truncate())
                                .children((!mark.note.is_empty()).then(|| {
                                    label(mark.note.clone(), body(12., 440.), c.ink3).truncate()
                                })),
                        )
                        .on_press(move |ui: &mut Ui| {
                            ui.go(Route::Read(Reading {
                                chapter,
                                at: At::Page(at),
                            }))
                        }),
                );
            }
            side = side.child(
                block(
                    t("nav-marks"),
                    Some(link("marks-all", t("home-see-all"), |ui, _| {
                        ui.go(Route::Marks)
                    })),
                )
                .child(list),
            );
        }

        if !page.details.editions.is_empty() || !m.source.is_local() {
            let mut list = col().w_full();
            for other in &page.details.editions {
                let (to, seed) = (other.id, other.clone());
                let first = page.preferred == Some(to);
                let detail = format!(
                    "{}  ·  {}",
                    other
                        .language
                        .as_deref()
                        .map(sumiya_i18n::language_name)
                        .unwrap_or_default(),
                    t_args(
                        "chapters-count",
                        &[("count", &other.counts.total.to_string())]
                    )
                );
                list = list.child(
                    row()
                        .key(format!("edition-{to}"))
                        .role("link")
                        .label(tiles::source(other))
                        .focusable(true)
                        .w_full()
                        .min_h(52.)
                        .gap(11.)
                        .center_y()
                        .radius(3.)
                        .hover(c.hover)
                        .hover_group()
                        .cursor(Cursor::Pointer)
                        .child(tiles::art(ui, other, 28., 42.))
                        .child(words(
                            tiles::source(other),
                            detail.trim_start_matches("  ·  ").to_owned(),
                        ))
                        .children(first.then(preferred_mark))
                        .child(reveal(
                            format!("edition-{to}"),
                            [
                                Some(tool_state(
                                    format!("edition-prefer-{to}"),
                                    &icons::STAR,
                                    t("title-prefer"),
                                    first,
                                    move |ui, _| prefer(ui, to),
                                )),
                                m.favorite.then(|| {
                                    tool(
                                        format!("edition-move-{to}"),
                                        &icons::MIGRATE,
                                        t("title-migrate-here"),
                                        move |ui, _| migrate::to(ui, id, to),
                                    )
                                }),
                                Some(tool(
                                    format!("edition-part-{to}"),
                                    &icons::LINK,
                                    t("title-unlink"),
                                    move |ui, _| part(ui, to),
                                )),
                            ]
                            .into_iter()
                            .flatten(),
                        ))
                        .on_press(move |ui: &mut Ui, tx: &mut Tx| tiles::press(ui, tx, &seed)),
                );
            }
            let name = m.title.clone();
            list = list.child(
                button("editions-find", t("title-editions-find"))
                    .quiet()
                    .glyph(&icons::SEARCH)
                    .on(move |ui, _| ui.go(Route::Search(name.clone())))
                    .self_start()
                    .ml(-11.),
            );
            let tail = match page.preferred {
                Some(first) if first == id => Some(preferred_mark()),
                Some(_) => Some(link(
                    "edition-prefer",
                    t("title-prefer-this"),
                    move |ui, _| prefer(ui, id),
                )),
                None => None,
            };
            side = side.child(block(t("title-editions"), tail).child(list));
        }

        let notes = area(
            Field {
                key: "title-notes",
                glyph: None,
                hint: t("title-notes-hint"),
                edit: &self.notes,
            },
            84.,
            |ui: &mut Ui| ui.edit::<Self>(|s| &mut s.notes),
            |ui, _| screen(ui, |s, _| s.noted = Some(Instant::now())),
        )
        .on_focus_within_change(|ui: &mut Ui, on, _| {
            screen(ui, |s, _| s.notes_focused = on);
        });
        side = side.child(block(t("title-notes"), None).child(notes));

        let mut about: Vec<(Cow<'static, str>, String)> = Vec::new();
        about.extend(
            page.details
                .manga
                .publisher
                .clone()
                .map(|v| (t("title-publisher"), v)),
        );
        about.extend(m.added.map(|at| (t("sort-added"), date(at))));
        about.extend(
            page.details
                .manga
                .refreshed
                .map(|at| (t("title-refreshed"), date(at))),
        );
        about.extend(
            m.path
                .as_ref()
                .map(|path| (t("folder"), path.display().to_string())),
        );
        if !about.is_empty() {
            side = side.child(block(t("details"), None).child(table(about)));
        }
        side
    }
}

/// This edition is the one to open when only the work is asked for.
fn prefer(ui: &mut Ui, id: MangaId) {
    let app = ui.app.clone();
    ui.act(
        async move { app.query(move |library| library.prefer_edition(id)).await },
        |ui, (), _| {
            screen(ui, |s, ui| s.load(ui));
        },
    );
}
fn preferred_mark() -> El {
    icon(&icons::STAR_ON, 14.)
        .color(p().accent_ink)
        .role("img")
        .label(t("title-preferred"))
        .help(t("title-preferred"))
}
fn part(ui: &mut Ui, id: MangaId) {
    let app = ui.app.clone();
    ui.act(
        async move { app.query(move |library| library.separate_edition(id)).await },
        |ui, (), _| {
            ui.overlays()
                .toast(NoticeLevel::Success, t("notice-edition-parted"));
            screen(ui, |s, ui| s.load(ui));
        },
    );
}
fn block(title: Cow<'static, str>, tail: Option<El>) -> El {
    let c = p();
    col().w_full().gap(11.).child(
        row()
            .w_full()
            .center_y()
            .child(
                label(title, display(16., 620.), c.ink)
                    .role("heading")
                    .level(2)
                    .grow(1.)
                    .shrink()
                    .truncate(),
            )
            .children(tail),
    )
}
fn table(facts: Vec<(Cow<'static, str>, String)>) -> El {
    let c = p();
    col()
        .w_full()
        .gap(7.)
        .children(facts.into_iter().map(|(name, value)| {
            row()
                .w_full()
                .gap(14.)
                .items_start()
                .child(label(name, body(12.5, 450.), c.ink3).nowrap())
                .child(el().grow(1.).min_w(0.))
                .child(
                    label(value.clone(), body(12.5, 540.), c.ink2)
                        .shrink()
                        .align(Align::End)
                        .wrap_anywhere()
                        .max_lines(3)
                        .help_when_truncated(value)
                        .selectable(true),
                )
        }))
}
/// A square with a plus after a row of labels.
fn add(key: String, press: impl Fn(&mut Ui, &mut Tx) + 'static) -> El {
    let c = p();
    row()
        .key(key)
        .role("button")
        .label(t("edit"))
        .help(t("edit"))
        .focusable(true)
        .size((26. * frame().text).round(), (26. * frame().text).round())
        .center()
        .radius(3.)
        .border(1., c.line)
        .hover(c.hover)
        .cursor(Cursor::Pointer)
        .child(icon(&icons::PLUS, 13.).color(c.ink3))
        .on_press(press)
}
fn link(key: &str, title: Cow<'static, str>, press: impl Fn(&mut Ui, &mut Tx) + 'static) -> El {
    let c = p();
    row()
        .key(key.to_owned())
        .role("link")
        .label(title.clone())
        .focusable(true)
        .px(4.)
        .radius(3.)
        .cursor(Cursor::Pointer)
        .hover(c.hover)
        .child(label(title, body(12.5, 560.), c.accent_ink).nowrap())
        .on_press(press)
}
