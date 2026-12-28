//! What was read, day by day.
use super::{
    Ctx,
    feed::{self, Line, MAX, PAGE},
    library::{act, trouble},
};
use crate::{
    Reading, Route, Ui,
    kit::*,
    overlay::{self, Item, Question},
    state::{At, Screen},
};
use rune::{Key, KeyEvent, TextEdit};
use std::{collections::HashSet, rc::Rc, time::Duration};
use sumiya_core::{CancellationToken, Day, Error, Event, MangaId, Timestamp};
use sumiya_i18n::{duration, t, t_args, time};
use sumiya_library::Zone;
use sumiya_services::feed::{Cursor, Forget, Page, Visit};

const SCROLL: &str = "history-scroll";

pub struct HistoryScreen {
    ctx: Ctx,
    visits: Vec<Visit>,
    next: Option<Cursor>,
    /// The first answer is here.
    loaded: bool,
    /// Waiting for more, or for all of it again.
    busy: bool,
    stale: bool,
    failed: Option<Error>,
    asked: CancellationToken,
    search: TextEdit,
    open: HashSet<(Day, MangaId)>,
    lines: Rc<Vec<Line>>,
    version: u64,
    today: Day,
    place: Place,
}
fn screen(ui: &mut Ui, f: impl FnOnce(&mut HistoryScreen, &mut Ui)) {
    ui.with::<HistoryScreen, _>(f);
}
fn read(ui: &mut Ui, tx: &Tx, v: &Visit) {
    feed::open(
        ui,
        tx,
        Route::Read(Reading {
            chapter: v.entry.chapter,
            at: At::Resume,
        }),
    );
}
fn forget(ui: &mut Ui, what: Forget) {
    let app = ui.app.clone();
    ui.act(
        async move { app.forget_visits(what).await },
        |ui, (count, undo), _| {
            if count > 0 {
                act::done(
                    ui,
                    t_args("history-removed", &[("count", &count.to_string())]),
                    undo,
                );
            }
        },
    );
}
pub fn clear_all(ui: &mut Ui) {
    ui.confirm(
        Question::new(
            t("dialog-clear-history"),
            t("dialog-clear-history-body"),
            t("clear"),
            |ui, _| {
                let app = ui.app.clone();
                ui.act(
                    async move { app.query(|library| library.clear_history(None)).await },
                    |ui, count, _| {
                        ui.overlays().toast(
                            sumiya_core::NoticeLevel::Success,
                            t_args("history-removed", &[("count", &count.to_string())]),
                        );
                    },
                );
            },
        )
        .danger(),
    );
}
/// How far the reader got.
fn state(v: &Visit) -> String {
    let e = &v.entry;
    if e.finished {
        return t("chapter-read").into_owned();
    }
    match e.pages.filter(|p| *p > 0) {
        Some(pages) => t_args(
            "chapter-page-of",
            &[
                ("page", &e.progress.max(1).to_string()),
                ("pages", &pages.to_string()),
            ],
        ),
        None => t_args("history-page", &[("page", &e.progress.max(1).to_string())]),
    }
}
/// The same as a short bar, or a tick at the end.
fn reached(v: &Visit) -> El {
    let c = p();
    let e = &v.entry;
    let mut line = row().gap(9.).center_y();
    line = line.child(feed::quiet(state(v)));
    line.child(if e.finished {
        row()
            .w(44.)
            .justify_center()
            .child(icon(&icons::CHECK, 15.).color(c.ink3))
    } else {
        let part = e
            .pages
            .filter(|p| *p > 0)
            .map_or(0., |p| e.progress as f32 / p as f32);
        el().w(44.).child(meter_with(part, 3., c.accent))
    })
}

impl HistoryScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx) -> Self {
        let mut s = Self {
            asked: ctx.scope.child_token(),
            ctx,
            visits: Vec::new(),
            next: None,
            loaded: false,
            busy: false,
            stale: false,
            failed: None,
            search: TextEdit::new(""),
            open: HashSet::new(),
            lines: Rc::default(),
            version: 0,
            today: Zone::local().today(),
            place: Place::default(),
        };
        s.load(ui);
        s
    }
    /// Ask again for as much as there is on the page.
    fn load(&mut self, ui: &mut Ui) {
        self.stale = false;
        let count = (self.visits.len() as u32).clamp(PAGE, 2000);
        self.ask(ui, None, count);
    }
    fn ask(&mut self, ui: &mut Ui, after: Option<Cursor>, count: u32) {
        self.asked.cancel();
        self.asked = self.ctx.scope.child_token();
        self.busy = true;
        let (app, page, typed) = (ui.app.clone(), self.ctx.page, self.search.text.clone());
        ui.work(
            &self.asked,
            async move { app.visits(typed, after, count).await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, _| s.arrived(after.is_some(), result));
            },
        );
    }
    fn arrived(&mut self, more: bool, result: sumiya_core::Result<Page<Visit>>) {
        self.busy = false;
        self.loaded = true;
        match result {
            Ok(page) => {
                self.failed = None;
                if !more {
                    self.visits.clear();
                }
                self.visits.extend(page.items);
                self.next = page.next;
                self.today = Zone::local().today();
                self.arrange();
            }
            Err(e) => self.failed = Some(e),
        }
    }
    fn arrange(&mut self) {
        let list: Vec<(Day, MangaId)> =
            self.visits.iter().map(|v| (v.day, v.entry.manga)).collect();
        self.lines = Rc::new(feed::arrange(&list, &self.open));
        self.version += 1;
    }
    fn key_of(&self, line: &Line) -> Option<String> {
        match line {
            Line::Day(..) => None,
            Line::Title { entries, .. } => {
                let v = &self.visits[*entries.first()?];
                Some(format!("title-{}-{}", v.day.0, v.entry.manga))
            }
            Line::Entry(i) => Some(format!("visit-{}", self.visits.get(*i)?.entry.chapter)),
        }
    }
    fn keys(&self) -> Vec<Option<String>> {
        self.lines.iter().map(|l| self.key_of(l)).collect()
    }
    /// The entries a line stands for.
    fn of(&self, line: &Line) -> Vec<&Visit> {
        let places = match line {
            Line::Day(_, all) => all.clone(),
            Line::Title { entries, .. } => entries.clone(),
            Line::Entry(i) => vec![*i],
        };
        places
            .into_iter()
            .filter_map(|i| self.visits.get(i))
            .collect()
    }
    fn toggle(&mut self, day: Day, id: MangaId) {
        if !self.open.remove(&(day, id)) {
            self.open.insert((day, id));
        }
        self.arrange();
    }

    fn line(&self, ui: &Ui, line: &Line) -> El {
        let list = self.of(line);
        let Some(&first) = list.first() else {
            return el();
        };
        let counted = ui.settings().privacy.statistics;
        let spent = |list: &[&Visit]| -> u64 { list.iter().map(|v| v.seconds).sum() };
        match line {
            Line::Day(day, _) => {
                let day = *day;
                // The last day on the page may go on in the next one.
                let whole = self.next.is_none() || self.visits.last().is_some_and(|v| v.day != day);
                let mut tail = Vec::new();
                if whole {
                    tail.push(t_args(
                        "chapters-count",
                        &[("count", &list.len().to_string())],
                    ));
                }
                let clear = tool(
                    format!("day-clear-{}", day.0),
                    if frame().mobile {
                        &icons::MORE
                    } else {
                        &icons::CLOSE
                    },
                    t("history-clear-day"),
                    move |ui, _| {
                        if frame().mobile {
                            ui.overlays().context_menu(
                                0.,
                                0.,
                                vec![
                                    Item::new("clear-day", t("history-clear-day"), move |ui, _| {
                                        forget(ui, Forget::Day(day))
                                    })
                                    .glyph(&icons::TRASH)
                                    .danger(),
                                ],
                            );
                        } else {
                            forget(ui, Forget::Day(day));
                        }
                    },
                );
                feed::day_line(day, self.today, tail.join(" · "), Some(clear))
            }
            Line::Title { entries, open } => {
                let many = entries.len() > 1;
                let last = list[list.len() - 1];
                let mut detail = if many {
                    format!(
                        "{} · {}",
                        t_args("chapters-count", &[("count", &entries.len().to_string())]),
                        feed::span(&last.entry.chapter_title, &first.entry.chapter_title)
                    )
                } else {
                    first.entry.chapter_title.clone()
                };
                let room = room();
                if room < 700. && !many {
                    detail = format!("{detail} · {}", state(first));
                }
                let key = self.key_of(line).unwrap_or_default();
                let spoken = format!(
                    "{}, {detail}, {}, {}",
                    first.entry.title,
                    state(first),
                    time(first.entry.visited)
                );
                let face = feed::title_line(
                    ui,
                    feed::TitleLine {
                        key: key.clone(),
                        id: first.entry.manga,
                        revision: first.entry.cover_revision,
                        title: &first.entry.title,
                        detail,
                        spoken,
                        fresh: false,
                        dim: false,
                        chosen: false,
                    },
                );
                let (day, id) = (first.day, first.entry.manga);
                let fold = many.then(|| {
                    feed::fold(format!("{key}-fold"), *open, move |ui, _| {
                        screen(ui, |s, _| s.toggle(day, id))
                    })
                });
                self.finish(
                    face,
                    key,
                    first,
                    if counted { spent(&list) } else { 0 },
                    fold,
                )
            }
            Line::Entry(_) => {
                let key = self.key_of(line).unwrap_or_default();
                let name = first.entry.chapter_title.clone();
                let spoken = format!("{name}, {}, {}", state(first), time(first.entry.visited));
                let face = feed::entry_line(key.clone(), name, spoken, false, false, false);
                self.finish(
                    face,
                    key,
                    first,
                    if counted { first.seconds } else { 0 },
                    None,
                )
            }
        }
    }
    /// The columns at the end and what pressing does.
    fn finish(&self, face: El, key: String, v: &Visit, seconds: u64, fold: Option<El>) -> El {
        let room = room();
        let (go, menu, at) = (v.clone(), v.clone(), key.clone());
        let more = v.clone();
        let actions = [
            tool(
                format!("{key}-resume"),
                &icons::PLAY,
                t("resume"),
                move |ui, tx| read(ui, tx, &go),
            ),
            tool(
                format!("{key}-more"),
                &icons::MORE,
                t("more"),
                move |_, tx| {
                    overlay::under(tx, &format!("{at}-more"), items(&more));
                },
            ),
        ];
        let face = if frame().phone() {
            // The row resumes. A long press always offers the menu, even on a group.
            face.child(feed::quiet(time(v.entry.visited)))
                .child(fold.unwrap_or_else(|| actions.into_iter().last().unwrap()))
        } else {
            let mut face = face.child(reveal(key, actions));
            if room >= 700. {
                face = face.child(feed::cell(172., reached(v)));
            }
            if room >= 860. {
                face = face.child(feed::cell(
                    76.,
                    if seconds > 0 {
                        feed::quiet(duration(seconds))
                    } else {
                        el()
                    },
                ));
            }
            face.child(feed::cell(46., feed::quiet(time(v.entry.visited))))
                .child(fold.unwrap_or_else(|| el().size(32., 1.)))
        };
        let (press, middle) = (v.clone(), v.entry.chapter);
        face.on_press(move |ui: &mut Ui, tx: &mut Tx| read(ui, tx, &press))
            .on_middle_press(move |ui: &mut Ui| {
                ui.open_tab(
                    Route::Read(Reading {
                        chapter: middle,
                        at: At::Resume,
                    }),
                    false,
                );
            })
            .on_secondary_press(move |ui: &mut Ui, at, _| {
                let items = items(&menu);
                ui.overlays().context_menu(at.x, at.y, items);
            })
    }
}
fn items(v: &Visit) -> Vec<Item> {
    let (id, chapter, visit, tab) = (v.entry.manga, v.entry.chapter, v.clone(), v.entry.chapter);
    vec![
        Item::new("visit-resume", t("resume"), move |ui, tx| {
            read(ui, tx, &visit)
        })
        .glyph(&icons::PLAY),
        Item::new("visit-tab", t("open-in-new-tab"), move |ui, _| {
            ui.open_tab(
                Route::Read(Reading {
                    chapter: tab,
                    at: At::Resume,
                }),
                false,
            );
        })
        .in_tab(),
        Item::new("visit-title", t("title-open"), move |ui, _| {
            ui.go(Route::Manga(id))
        })
        .glyph(&icons::LIBRARY),
        Item::rule(),
        Item::new("visit-remove", t("history-remove"), move |ui, _| {
            forget(ui, Forget::Chapters(vec![chapter]))
        })
        .glyph(&icons::CLOSE)
        .hint(t("key-delete")),
        Item::new(
            "visit-remove-title",
            t("history-remove-title"),
            move |ui, _| forget(ui, Forget::Title(id)),
        )
        .glyph(&icons::TRASH),
    ]
}

impl Screen for HistoryScreen {
    fn title(&self, _: &Ui) -> String {
        t("nav-history").into_owned()
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let g = gutter(MAX);
        let since = |hours: u64| {
            move |ui: &mut Ui, _: &mut Tx| {
                forget(
                    ui,
                    Forget::Since(Timestamp::now().minus(Duration::from_secs(hours * 3600))),
                );
            }
        };
        let today = self.today;
        overlay::menu(
            ui,
            "history-clear",
            Align::End,
            vec![
                Item::new("clear-hour", t("history-clear-hour"), since(1)),
                Item::new("clear-today", t("history-clear-today"), move |ui, _| {
                    forget(ui, Forget::Day(today))
                }),
                Item::new("clear-week", t("history-clear-week"), since(7 * 24)),
                Item::rule(),
                Item::new("clear-all", t("history-clear-all"), |ui, _| clear_all(ui)).danger(),
            ],
        );
        let typed = !self.search.text.trim().is_empty();
        let bare = self.loaded && self.visits.is_empty() && !typed;
        let mut sheet = Sheet::new(self.title(ui), el())
            .max(MAX)
            .busy(self.busy && self.loaded && self.visits.is_empty());
        if !bare {
            sheet = sheet
                .bar([field(
                    Field {
                        key: "history-search",
                        glyph: Some(&icons::SEARCH),
                        hint: t("history-search"),
                        edit: &self.search,
                    }
                    .search(),
                    |ui: &mut Ui| ui.edit::<Self>(|s| &mut s.search),
                    |ui, _| {
                        screen(ui, |s, ui| {
                            s.place.forget();
                            s.ask(ui, None, PAGE);
                        });
                    },
                    |_, _| {},
                )
                .max_w(if room() < 620. { 4000. } else { 360. })])
                .tool(if frame().mobile {
                    tool(
                        "history-clear",
                        &icons::MORE,
                        t("history-clear"),
                        |ui, _| ui.overlays().toggle("history-clear"),
                    )
                } else {
                    button("history-clear", t("history-clear"))
                        .quiet()
                        .glyph(&icons::TRASH)
                        .menu()
                        .on(|ui, _| {
                            ui.overlays().toggle("history-clear");
                        })
                });
        }
        let mut page = col()
            .key("history-page")
            .w_full()
            .grow(1.)
            .shrink()
            .min_h(0.);
        if ui.settings().privacy.incognito {
            page = page.child(under_heading(
                row().w_full().px(g).pb(14.).child(note(
                    "history-paused",
                    &icons::INCOGNITO,
                    t("history-paused"),
                    Some(
                        button("incognito-off", t("press-to-turn-off-short"))
                            .on(|ui, _| ui.change(|s| s.privacy.incognito = false)),
                    ),
                )),
            ));
        }
        page = page.child(if let Some(e) = &self.failed {
            trouble(e, g, |ui, _| screen(ui, |s, ui| s.load(ui)))
        } else if !self.loaded {
            col().w_full().px(g).child(skeleton())
        } else if self.visits.is_empty() {
            let (title, hint) = if typed {
                ("empty-search", "history-search-none")
            } else {
                ("empty-history", "empty-history-hint")
            };
            let mut actions = Vec::new();
            if !typed {
                actions.push(
                    button("go-library", t("command-library"))
                        .primary()
                        .glyph(&icons::LIBRARY)
                        .on(|ui, _| ui.start(Route::Library)),
                );
            }
            col()
                .w_full()
                .grow(1.)
                .px(g)
                .child(empty(t(title), t(hint), actions, false))
        } else {
            let list = feed::list(
                &self.lines,
                self.version,
                |ui, line, i| {
                    let own = ui.screen::<Self>().and_then(|s| s.key_of(line));
                    own.unwrap_or_else(|| {
                        if let Line::Day(d, _) = line {
                            format!("day-{}", d.0)
                        } else {
                            format!("{i}")
                        }
                    })
                },
                |ui, line, _| ui.screen::<Self>().map_or_else(el, |s| s.line(ui, line)),
                |ui, seen| {
                    let mut asked = false;
                    screen(ui, |s, ui| {
                        if !s.busy && s.next.is_some() && seen.end + 20 >= s.lines.len() {
                            let after = s.next;
                            s.ask(ui, after, PAGE);
                            asked = true;
                        }
                    });
                    asked
                },
            );
            let mut inside = col().w_full().px(g).pb(48.).child(list);
            if self.next.is_some() {
                inside = inside.child(feed::more(true));
            }
            page_scroll(SCROLL, &self.place, inside, feed::day_height())
        });
        sheet.body = page;
        sheet.build()
    }
    fn event(&mut self, ui: &mut Ui, event: &Event) {
        if matches!(event, Event::Library | Event::Chapters(..)) {
            if ui.page().key == self.ctx.page && !self.busy {
                self.load(ui);
            } else {
                self.stale = true;
            }
        }
    }
    fn tick(&mut self, ui: &mut Ui, _: &mut Tx) -> bool {
        // Something changed while an answer was on its way.
        if self.stale && !self.busy {
            self.load(ui);
            return true;
        }
        false
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        if e.key == Key::Command('f') && !e.mods.shift {
            tx.focus_when_shown("history-search", true);
            return true;
        }
        if tx.text_focused() {
            if e.key == Key::Down && !self.lines.is_empty() {
                tx.blur();
                return feed::step(
                    &self.keys(),
                    &KeyEvent {
                        key: Key::Home,
                        mods: e.mods,
                    },
                    tx,
                );
            }
            return false;
        }
        if e.key == Key::Delete {
            let keys = self.keys();
            let Some(i) = feed::focused(&keys, tx) else {
                return false;
            };
            let chapters = self
                .of(&self.lines[i])
                .iter()
                .map(|v| v.entry.chapter)
                .collect();
            // The keyboard goes on from the line that takes its place.
            if let Some(next) = keys
                .iter()
                .skip(i + 1)
                .chain(keys[..i].iter().rev())
                .flatten()
                .next()
            {
                tx.focus_when_shown(next.clone(), true);
            }
            forget(ui, Forget::Chapters(chapters));
            return true;
        }
        if e.mods.cmd || e.mods.alt {
            return false;
        }
        feed::step(&self.keys(), e, tx)
    }
}
