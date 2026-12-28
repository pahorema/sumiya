//! New chapters of the titles in the library: as they came, and on a calendar.
mod calendar;
mod problems;

use super::{
    Ctx,
    feed::{self, Line, MAX, PAGE},
    library::{act, plan::Selection, trouble},
};
use crate::{
    Reading, Route, Ui,
    kit::*,
    overlay::{self, Item},
    state::{At, Screen},
};
use calendar::Calendar;
use rune::{Key, KeyEvent, TextEdit};
use std::{collections::HashSet, rc::Rc};
use sumiya_core::{CancellationToken, ChapterId, Day, Error, Event, MangaId};
use sumiya_downloads::Pick;
use sumiya_i18n::{number, relative, t, t_args, time};
use sumiya_library::{Mark, UpdateScope, Zone};
use sumiya_services::feed::{Arrival, Cursor as After, Page, UpdateOverview};

const SCROLL: &str = "updates-scroll";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum View {
    #[default]
    List,
    Calendar,
}
/// An update that is going on: titles done, titles in all, chapters found.
type Progress = Option<(u32, u32, u32)>;

pub struct UpdatesScreen {
    ctx: Ctx,
    view: View,
    arrivals: Vec<Arrival>,
    next: Option<After>,
    loaded: bool,
    busy: bool,
    stale: bool,
    failed: Option<Error>,
    asked: CancellationToken,
    search: TextEdit,
    /// Only what nobody has looked at yet.
    unseen: bool,
    open: HashSet<(Day, MangaId)>,
    lines: Rc<Vec<Line>>,
    version: u64,
    today: Day,
    place: Place,
    selection: Selection<ChapterId>,
    overview: UpdateOverview,
    overview_stale: bool,
    progress: Progress,
    calendar: Calendar,
}
fn screen(ui: &mut Ui, f: impl FnOnce(&mut UpdatesScreen, &mut Ui)) {
    ui.with::<UpdatesScreen, _>(f);
}
/// The reader dealt with these: they are no news any more.
fn see(ui: &mut Ui, chapters: Option<Vec<ChapterId>>) {
    let app = ui.app.clone();
    ui.act(
        async move {
            app.query(move |library| library.mark_releases_seen(chapters.as_deref()))
                .await
        },
        |_, (), _| {},
    );
}
fn read(ui: &mut Ui, tx: &Tx, chapter: ChapterId) {
    see(ui, Some(vec![chapter]));
    feed::open(
        ui,
        tx,
        Route::Read(Reading {
            chapter,
            at: At::Resume,
        }),
    );
}
fn mark(ui: &mut Ui, chapters: Vec<ChapterId>, what: Mark) {
    see(ui, Some(chapters.clone()));
    act::mark(ui, chapters, what);
}
fn download(ui: &mut Ui, chapters: Vec<ChapterId>) {
    see(ui, Some(chapters.clone()));
    act::download(ui, vec![Pick::Chapters(chapters)]);
}

impl UpdatesScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx) -> Self {
        let today = Zone::local().today();
        let mut s = Self {
            asked: ctx.scope.child_token(),
            ctx,
            view: View::List,
            arrivals: Vec::new(),
            next: None,
            loaded: false,
            busy: false,
            stale: false,
            failed: None,
            search: TextEdit::new(""),
            unseen: false,
            open: HashSet::new(),
            lines: Rc::default(),
            version: 0,
            today,
            place: Place::default(),
            selection: Selection::default(),
            overview: UpdateOverview::default(),
            overview_stale: false,
            progress: None,
            calendar: Calendar::new(today),
        };
        s.load(ui);
        s.look(ui);
        s
    }
    fn load(&mut self, ui: &mut Ui) {
        self.stale = false;
        let count = (self.arrivals.len() as u32).clamp(PAGE, 2000);
        self.ask(ui, None, count);
        if self.view == View::Calendar {
            self.calendar.load(ui, &self.ctx);
        }
    }
    fn ask(&mut self, ui: &mut Ui, after: Option<After>, count: u32) {
        self.asked.cancel();
        self.asked = self.ctx.scope.child_token();
        self.busy = true;
        let (app, page, typed, unseen) = (
            ui.app.clone(),
            self.ctx.page,
            self.search.text.clone(),
            self.unseen,
        );
        ui.work(
            &self.asked,
            async move { app.arrivals(typed, unseen, after, count).await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, _| s.arrived(after.is_some(), result));
            },
        );
    }
    fn arrived(&mut self, more: bool, result: sumiya_core::Result<Page<Arrival>>) {
        self.busy = false;
        self.loaded = true;
        match result {
            Ok(page) => {
                self.failed = None;
                if !more {
                    self.arrivals.clear();
                }
                self.arrivals.extend(page.items);
                self.next = page.next;
                self.today = Zone::local().today();
                let known: HashSet<ChapterId> =
                    self.arrivals.iter().map(|a| a.release.chapter).collect();
                self.selection.retain(|id| known.contains(&id));
                self.arrange();
            }
            Err(e) => self.failed = Some(e),
        }
    }
    /// When the library was last looked at, and what went wrong.
    fn look(&self, ui: &Ui) {
        let (app, page) = (ui.app.clone(), self.ctx.page);
        ui.work(
            &self.ctx.scope,
            async move { app.update_overview().await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, _| match result {
                    Ok(overview) => {
                        if !overview.running {
                            s.progress = None;
                        }
                        s.overview = overview;
                    }
                    Err(e) => tracing::warn!("updates: {e:#}"),
                });
            },
        );
    }
    fn arrange(&mut self) {
        let list: Vec<(Day, MangaId)> = self
            .arrivals
            .iter()
            .map(|a| (a.day, a.release.manga))
            .collect();
        self.lines = Rc::new(feed::arrange(&list, &self.open));
        self.version += 1;
    }
    fn key_of(&self, line: &Line) -> Option<String> {
        match line {
            Line::Day(..) => None,
            Line::Title { entries, .. } => {
                let a = &self.arrivals[*entries.first()?];
                Some(format!("title-{}-{}", a.day.0, a.release.manga))
            }
            Line::Entry(i) => Some(format!(
                "release-{}",
                self.arrivals.get(*i)?.release.chapter
            )),
        }
    }
    fn keys(&self) -> Vec<Option<String>> {
        self.lines.iter().map(|l| self.key_of(l)).collect()
    }
    fn of(&self, line: &Line) -> Vec<&Arrival> {
        let places = match line {
            Line::Day(_, all) => all.clone(),
            Line::Title { entries, .. } => entries.clone(),
            Line::Entry(i) => vec![*i],
        };
        places
            .into_iter()
            .filter_map(|i| self.arrivals.get(i))
            .collect()
    }
    fn chosen(&self) -> Vec<ChapterId> {
        self.selection
            .list(self.arrivals.iter().map(|a| a.release.chapter))
    }
    fn toggle(&mut self, day: Day, id: MangaId) {
        if !self.open.remove(&(day, id)) {
            self.open.insert((day, id));
        }
        self.arrange();
    }
    /// All of them in, or all of them out.
    fn choose(&mut self, chapters: &[ChapterId], range: bool, add: bool) {
        let order: Vec<ChapterId> = self.arrivals.iter().map(|a| a.release.chapter).collect();
        if range
            && let Some(to) = chapters
                .last()
                .and_then(|id| order.iter().position(|o| o == id))
        {
            self.selection.extend(&order, to, add);
            return;
        }
        let every = chapters.iter().all(|id| self.selection.has(*id));
        for id in chapters {
            if self.selection.has(*id) == every {
                self.selection.toggle(*id);
            }
        }
    }

    fn line(&self, ui: &Ui, line: &Line) -> El {
        let list = self.of(line);
        let Some(&first) = list.first() else {
            return el();
        };
        let ids: Vec<ChapterId> = list.iter().map(|a| a.release.chapter).collect();
        let last = list[list.len() - 1];
        let key = self.key_of(line).unwrap_or_default();
        let chosen = ids.iter().all(|id| self.selection.has(*id));
        let done = list.iter().all(|a| a.release.finished);
        let fresh = !done && list.iter().any(|a| !a.seen);
        let face = match line {
            Line::Day(day, _) => {
                let whole =
                    self.next.is_none() || self.arrivals.last().is_some_and(|a| a.day != *day);
                let tail = if whole {
                    t_args("chapters-count", &[("count", &list.len().to_string())])
                } else {
                    String::new()
                };
                let all = ids.clone();
                let seen = (list.iter().any(|a| !a.seen)).then(|| {
                    tool(
                        format!("day-seen-{}", day.0),
                        &icons::EYE,
                        t("updates-mark-day"),
                        move |ui, _| see(ui, Some(all.clone())),
                    )
                });
                return feed::day_line(*day, self.today, tail, seen);
            }
            Line::Title { entries, .. } => {
                let names = feed::span(&last.release.chapter_title, &first.release.chapter_title);
                let detail = if entries.len() > 1 {
                    format!(
                        "{} · {names}",
                        t_args("chapters-count", &[("count", &entries.len().to_string())])
                    )
                } else {
                    names
                };
                let state = if done {
                    "chapter-read"
                } else if fresh {
                    "chapter-new"
                } else {
                    "chapter-unread"
                };
                feed::title_line(
                    ui,
                    feed::TitleLine {
                        key: key.clone(),
                        id: first.release.manga,
                        revision: first.release.cover_revision,
                        title: &first.release.title,
                        spoken: format!("{}, {detail}, {}", first.release.title, t(state)),
                        detail,
                        fresh,
                        dim: done,
                        chosen,
                    },
                )
            }
            Line::Entry(_) => {
                let r = &first.release;
                let state = if done {
                    "chapter-read"
                } else if fresh {
                    "chapter-new"
                } else {
                    "chapter-unread"
                };
                let spoken = format!("{}, {}", r.chapter_title, t(state));
                feed::entry_line(
                    key.clone(),
                    r.chapter_title.clone(),
                    spoken,
                    fresh,
                    done,
                    chosen,
                )
            }
        };
        self.finish(face, key, line, &list, ids, chosen)
    }
    /// States, time, actions, and what pressing does.
    fn finish(
        &self,
        mut face: El,
        key: String,
        line: &Line,
        list: &[&Arrival],
        ids: Vec<ChapterId>,
        chosen: bool,
    ) -> El {
        let c = p();
        let first = list[0];
        // The oldest that was not read is the one to go on with.
        let next = list
            .iter()
            .rev()
            .find(|a| !a.release.finished)
            .unwrap_or(&first)
            .release
            .chapter;
        let done = list.iter().all(|a| a.release.finished);
        let saved = list.iter().filter(|a| a.release.offline).count();
        let mut actions = if frame().phone() {
            Vec::new()
        } else {
            vec![tool(
                format!("{key}-read"),
                &icons::PLAY,
                t("notify-read"),
                move |ui, tx| read(ui, tx, next),
            )]
        };
        if saved < list.len() && !frame().phone() {
            let ids = ids.clone();
            actions.push(tool(
                format!("{key}-download"),
                &icons::DOWNLOAD,
                t("chapter-download"),
                move |ui, _| download(ui, ids.clone()),
            ));
        }
        if room() >= 520. && !frame().phone() {
            let ids = ids.clone();
            actions.push(if done {
                tool(
                    format!("{key}-mark"),
                    &icons::RESTORE,
                    t("chapter-mark-unread"),
                    move |ui, _| mark(ui, ids.clone(), Mark::Unread),
                )
            } else {
                tool(
                    format!("{key}-mark"),
                    &icons::CHECK,
                    t("chapter-mark-read"),
                    move |ui, _| mark(ui, ids.clone(), Mark::Read),
                )
            });
        }
        if !actions.is_empty() {
            face = face.child(reveal(key.clone(), actions));
        }
        if room() >= 620. {
            let mut states = row().gap(8.).center_y();
            if saved > 0 {
                let name = if saved == list.len() {
                    t("chapter-saved").into_owned()
                } else {
                    format!("{} {}", t("chapter-saved"), saved)
                };
                states = states.child(
                    el().help(name)
                        .child(icon(&icons::DOWNLOAD, 15.).color(c.ink3)),
                );
            }
            if done {
                states = states.child(
                    el().help(t("chapter-read"))
                        .child(icon(&icons::CHECK, 15.).color(c.ink3)),
                );
            }
            face = face.child(feed::cell(46., states));
        }
        let when = feed::quiet(time(first.release.detected));
        face = face.child(if frame().phone() {
            when
        } else {
            feed::cell(46., when)
        });
        let id = first.release.manga;
        let more = || {
            let targets = ids.clone();
            tool(
                format!("{key}-more"),
                &icons::MORE,
                t("more"),
                move |ui, _| {
                    ui.overlays()
                        .context_menu(0., 0., items(id, next, targets.clone()));
                },
            )
        };
        if let Line::Title { entries, open } = line {
            let (day, id) = (first.day, first.release.manga);
            face = face.child(if entries.len() > 1 {
                feed::fold(format!("{key}-fold"), *open, move |ui, _| {
                    screen(ui, |s, _| s.toggle(day, id))
                })
            } else if frame().phone() {
                more()
            } else {
                el().size(32., 32.)
            });
            let active = self.selection.is_active();
            if active && frame().mobile {
                face = face
                    .checked(chosen)
                    .child(tick_mark(chosen.then_some(true)).absolute(4., 4.).inert());
            } else if !frame().mobile {
                let ticked = ids.clone();
                face = face.child(
                    tick(format!("{key}-tick"), t("select"), chosen, move |ui, _| {
                        screen(ui, |s, _| s.choose(&ticked, false, true));
                    })
                    .absolute(4., 4.)
                    .focusable(false)
                    .group_opacity(if active { 1. } else { 0. }, 1.),
                );
            }
        } else {
            face = face.child(if frame().phone() {
                more()
            } else {
                el().size(32., 1.)
            });
        }
        let (pressed, held, menu) = (ids.clone(), next, ids);
        face.on_press(move |ui: &mut Ui, tx: &mut Tx| {
            let mods = tx.mods();
            let mut opens = false;
            screen(ui, |s, _| {
                if mods.shift || mods.cmd || s.selection.is_active() {
                    s.choose(&pressed, mods.shift, mods.cmd);
                } else {
                    opens = true;
                }
            });
            if opens {
                read(ui, tx, next);
            }
        })
        .on_middle_press(move |ui: &mut Ui| {
            ui.open_tab(
                Route::Read(Reading {
                    chapter: held,
                    at: At::Resume,
                }),
                false,
            )
        })
        .on_secondary_press(move |ui: &mut Ui, at, _| {
            let ids = match ui.screen::<Self>() {
                Some(s) if menu.iter().any(|id| s.selection.has(*id)) => s.chosen(),
                _ => menu.clone(),
            };
            ui.overlays().context_menu(at.x, at.y, items(id, next, ids));
        })
    }

    /// The last update and the next one, or how the one going on is doing.
    fn status(&self) -> El {
        let c = p();
        let line = row()
            .key("update-status")
            .w_full()
            .min_h((30. * frame().text).round())
            .gaps(4., 18.)
            .center_y()
            .flex_wrap();
        if let Some((done, total, found)) =
            self.progress.or(self.overview.running.then_some((0, 0, 0)))
        {
            let mut text = if total > 0 {
                t_args(
                    "library-updating",
                    &[
                        ("done", &number(done.into())),
                        ("total", &number(total.into())),
                    ],
                )
            } else {
                t("updates-starting").into_owned()
            };
            if found > 0 {
                text = format!(
                    "{text} · {}",
                    t_args("badge-updates", &[("count", &found.to_string())])
                );
            }
            return line
                .child(
                    row()
                        .gap(9.)
                        .center_y()
                        .child(spinner(15., c.accent_ink))
                        .child(
                            label(text, body(13., 540.), c.ink)
                                .nowrap()
                                .live_region(rune::LiveRegion::Polite),
                        ),
                )
                .child(el().w(200.).child(meter(if total > 0 {
                    done as f32 / total as f32
                } else {
                    0.
                })));
        }
        let quiet = |text: String| label(text, body(12.5, 450.), c.ink3).nowrap();
        let last = &self.overview.last;
        let mut line = line.child(quiet(match last {
            Some(last) => t_args("updates-last", &[("date", &relative(last.at))]),
            None => t("updates-never").into_owned(),
        }));
        line = line.child(quiet(match self.overview.next {
            Some(next) => t_args("updates-next", &[("date", &relative(next))]),
            None => t("updates-by-hand").into_owned(),
        }));
        let problems = last.as_ref().map_or(0, |l| l.problems.len());
        if problems > 0 {
            line = line.child(
                row()
                    .key("updates-problems")
                    .role("button")
                    .label(t_args(
                        "updates-problems",
                        &[("count", &problems.to_string())],
                    ))
                    .focusable(true)
                    .h((26. * frame().text).round())
                    .px(8.)
                    .gap(7.)
                    .center_y()
                    .radius(3.)
                    .hover(c.hover)
                    .cursor(Cursor::Pointer)
                    .child(icon(&icons::WARNING, 14.).color(c.danger))
                    .child(
                        label(
                            t_args("updates-problems", &[("count", &problems.to_string())]),
                            body(12.5, 560.),
                            c.ink2,
                        )
                        .nowrap(),
                    )
                    .on_press(|ui: &mut Ui| problems::open(ui)),
            );
        }
        line
    }
    /// The button that looks for new chapters, or stops looking.
    fn update_button(&self, ui: &Ui) -> El {
        if self.progress.is_some() || self.overview.running {
            return button("update-stop", t("stop"))
                .glyph(&icons::CLOSE)
                .on(|ui, _| ui.app.stop_update());
        }
        let mut scopes = vec![
            Item::new("update-library", t("updates-scope-library"), |ui, _| {
                act::update(ui, UpdateScope::Library)
            })
            .glyph(&icons::LIBRARY)
            .hint(number(self.overview.titles.into())),
        ];
        let categories: Vec<_> = self
            .overview
            .categories
            .iter()
            .filter(|c| c.count > 0)
            .collect();
        if !categories.is_empty() {
            scopes.push(Item::rule());
        }
        let limit = if frame().mobile { categories.len() } else { 14 };
        scopes.extend(categories.into_iter().take(limit).map(|c| {
            let name = c.name.clone();
            Item::new(
                format!("update-{}", c.name),
                c.name.clone(),
                move |ui, _| {
                    act::update(ui, UpdateScope::Category(name.clone()));
                },
            )
            .hint(number(c.count.into()))
        }));
        overlay::menu(ui, "update-menu", Align::End, scopes);
        if frame().mobile {
            return tool(
                "update-menu",
                &icons::REFRESH,
                t("library-update"),
                |ui, _| ui.overlays().toggle("update-menu"),
            );
        }
        button("update-menu", t("library-update"))
            .primary()
            .glyph(&icons::REFRESH)
            .menu()
            .on(|ui, _| {
                ui.overlays().toggle("update-menu");
            })
    }

    fn bulk(&self) -> El {
        let c = p();
        let n = self.selection.len();
        if frame().mobile {
            return selection_bar(
                n,
                |ui| screen(ui, |s, _| s.selection.clear()),
                |ui| {
                    screen(ui, |s, _| {
                        s.selection
                            .all(s.arrivals.iter().map(|a| a.release.chapter))
                    })
                },
                |ui, _| {
                    let item = |key: &'static str,
                                text: &'static str,
                                glyph,
                                run: fn(&mut Ui, Vec<ChapterId>)| {
                        Item::new(key, t(text), move |ui, _| {
                            screen(ui, |s, ui| {
                                run(ui, s.chosen());
                                s.selection.clear();
                            })
                        })
                        .glyph(glyph)
                    };
                    let items = vec![
                        item("bulk-seen", "updates-mark-seen", &icons::EYE, |ui, ids| {
                            see(ui, Some(ids))
                        }),
                        item(
                            "bulk-read",
                            "chapter-mark-read",
                            &icons::CHECK_ALL,
                            |ui, ids| mark(ui, ids, Mark::Read),
                        ),
                        item(
                            "bulk-unread",
                            "chapter-mark-unread",
                            &icons::RESTORE,
                            |ui, ids| mark(ui, ids, Mark::Unread),
                        ),
                        item(
                            "bulk-download",
                            "chapter-download",
                            &icons::DOWNLOAD,
                            download,
                        ),
                    ];
                    ui.overlays().context_menu(0., 0., items);
                },
            );
        }
        let slim = room() < 820.;
        let entry = |key: &'static str,
                     glyph: &'static Icon,
                     name: Cow<'static, str>,
                     run: fn(&mut Ui, Vec<ChapterId>)| {
            let press = move |ui: &mut Ui, _: &mut Tx| {
                let ids = ui.screen::<Self>().map(Self::chosen).unwrap_or_default();
                run(ui, ids);
                screen(ui, |s, _| s.selection.clear());
            };
            if slim {
                tool(key, glyph, name, press)
            } else {
                button(key, name).quiet().glyph(glyph).on(press)
            }
        };
        let slab = row()
            .key("bulk")
            .role("toolbar")
            .label(t_args("selected-count", &[("count", &n.to_string())]))
            .h(48.)
            .px(8.)
            .gap(2.)
            .center_y()
            .radius(6.)
            .fill(c.surface)
            .border(1., c.line_strong)
            .shadow(2., 6., c.shadow)
            .shadow(16., 40., c.shadow)
            .child(tool(
                "bulk-close",
                &icons::CLOSE,
                t("select-none"),
                |ui, _| screen(ui, |s, _| s.selection.clear()),
            ))
            .child(
                label(
                    t_args("selected-count", &[("count", &n.to_string())]),
                    body(13., 620.),
                    c.ink,
                )
                .nowrap()
                .px(6.)
                .live_region(rune::LiveRegion::Polite),
            )
            .child(entry(
                "bulk-seen",
                &icons::EYE,
                t("updates-mark-seen"),
                |ui, ids| see(ui, Some(ids)),
            ))
            .child(entry(
                "bulk-read",
                &icons::CHECK_ALL,
                t("chapter-mark-read"),
                |ui, ids| mark(ui, ids, Mark::Read),
            ))
            .child(entry(
                "bulk-unread",
                &icons::RESTORE,
                t("chapter-mark-unread"),
                |ui, ids| mark(ui, ids, Mark::Unread),
            ))
            .child(entry(
                "bulk-download",
                &icons::DOWNLOAD,
                t("chapter-download"),
                download,
            ));
        row()
            .key("bulk-place")
            .pin(Some(0.), None, Some(0.), Some(20.))
            .justify_center()
            .transition(rise())
            .child(slab)
    }

    fn feed(&self, g: f32) -> El {
        let typed = !self.search.text.trim().is_empty();
        if let Some(e) = &self.failed {
            return trouble(e, g, |ui, _| screen(ui, |s, ui| s.load(ui)));
        }
        if !self.loaded {
            return col().w_full().px(g).child(skeleton());
        }
        if self.arrivals.is_empty() {
            let (title, hint) = match (typed, self.unseen) {
                (true, _) => ("empty-search", "updates-search-none"),
                (_, true) => ("updates-all-seen", "updates-all-seen-hint"),
                _ => ("empty-updates", "empty-updates-hint"),
            };
            let mut actions = Vec::new();
            if !typed && self.unseen {
                actions.push(
                    button("show-all", t("updates-show-all"))
                        .on(|ui, _| screen(ui, |s, ui| s.show_unseen(ui, false))),
                );
            }
            return col()
                .w_full()
                .grow(1.)
                .px(g)
                .child(empty(t(title), t(hint), actions, false));
        }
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
        let mut inside = col()
            .w_full()
            .px(g)
            .pb(if self.selection.is_active() {
                100.
            } else {
                48.
            })
            // Before the line takes Space for a press.
            .on_key(|ui: &mut Ui, e: &KeyEvent, tx: &mut Tx| {
                let space = matches!(&e.key, Key::Text(k) if k == " ");
                let mut used = false;
                screen(ui, |s, _| {
                    if let Some(i) = feed::focused(&s.keys(), tx).filter(|_| space) {
                        let ids: Vec<ChapterId> = s
                            .of(&s.lines[i])
                            .iter()
                            .map(|a| a.release.chapter)
                            .collect();
                        s.choose(&ids, e.mods.shift, true);
                        used = true;
                    }
                });
                used
            })
            .child(list);
        if self.next.is_some() {
            inside = inside.child(feed::more(true));
        }
        page_scroll(SCROLL, &self.place, inside, feed::day_height())
    }
    fn show_unseen(&mut self, ui: &mut Ui, only: bool) {
        self.unseen = only;
        self.place.forget();
        self.ask(ui, None, PAGE);
    }
}

fn items(id: MangaId, next: ChapterId, ids: Vec<ChapterId>) -> Vec<Item> {
    let with = |run: fn(&mut Ui, Vec<ChapterId>)| {
        let ids = ids.clone();
        move |ui: &mut Ui, _: &mut Tx| run(ui, ids.clone())
    };
    vec![
        Item::new("release-read", t("notify-read"), move |ui, tx| {
            read(ui, tx, next)
        })
        .glyph(&icons::PLAY),
        Item::new("release-tab", t("open-in-new-tab"), move |ui, _| {
            ui.open_tab(
                Route::Read(Reading {
                    chapter: next,
                    at: At::Resume,
                }),
                false,
            );
        })
        .in_tab(),
        Item::new("release-title", t("title-open"), move |ui, _| {
            ui.go(Route::Manga(id))
        })
        .glyph(&icons::LIBRARY),
        Item::rule(),
        Item::new(
            "release-select",
            t("select"),
            with(|ui, ids| {
                screen(ui, |s, _| s.choose(&ids, false, true));
            }),
        )
        .glyph(&icons::SELECT)
        .when(frame().mobile),
        Item::new("release-download", t("chapter-download"), with(download))
            .glyph(&icons::DOWNLOAD),
        Item::new(
            "release-done",
            t("chapter-mark-read"),
            with(|ui, ids| mark(ui, ids, Mark::Read)),
        )
        .glyph(&icons::CHECK_ALL),
        Item::new(
            "release-undone",
            t("chapter-mark-unread"),
            with(|ui, ids| mark(ui, ids, Mark::Unread)),
        )
        .glyph(&icons::RESTORE),
        Item::new(
            "release-seen",
            t("updates-mark-seen"),
            with(|ui, ids| see(ui, Some(ids))),
        )
        .glyph(&icons::EYE),
    ]
}

impl Screen for UpdatesScreen {
    fn title(&self, _: &Ui) -> String {
        t("nav-updates").into_owned()
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let calendar = self.view == View::Calendar;
        let max = if calendar { 1560. } else { MAX };
        let g = gutter(max);
        let mut sheet = Sheet::new(self.title(ui), el()).max(max);
        let unseen = ui.app.status().new_releases;
        if unseen > 0 {
            sheet = sheet.count(unseen as usize);
        }
        let change_view = |ui: &mut Ui, i: usize| {
            screen(ui, |s, ui| {
                s.view = if i == 1 { View::Calendar } else { View::List };
                s.selection.clear();
                if i == 1 {
                    let ctx = s.ctx.clone();
                    s.calendar.load(ui, &ctx);
                }
            });
        };
        let view = if frame().mobile {
            let items = vec![
                Item::new("updates-view-list", t("updates-view-list"), move |ui, _| {
                    change_view(ui, 0)
                })
                .glyph(&icons::LIST)
                .checked(!calendar),
                Item::new(
                    "updates-view-calendar",
                    t("updates-view-calendar"),
                    move |ui, _| change_view(ui, 1),
                )
                .glyph(&icons::CALENDAR)
                .checked(calendar),
                Item::rule(),
                Item::new("updates-unseen", t("updates-only-unseen"), |ui, _| {
                    screen(ui, |s, ui| s.show_unseen(ui, !s.unseen))
                })
                .checked(self.unseen)
                .when(!calendar),
                Item::new("updates-seen", t("updates-mark-all"), |ui, _| see(ui, None))
                    .glyph(&icons::EYE)
                    .when(unseen > 0),
                Item::new("updates-select", t("select"), |ui, _| {
                    screen(ui, |s, _| s.selection.mode = true)
                })
                .glyph(&icons::SELECT)
                .when(!calendar && !self.arrivals.is_empty()),
            ];
            overlay::menu(ui, "updates-view", Align::End, items);
            tool_state(
                "updates-view",
                &icons::MORE,
                t("more"),
                self.unseen,
                |ui, _| ui.overlays().toggle("updates-view"),
            )
        } else {
            segmented_icons(
                "updates-view",
                &[
                    ("list", &icons::LIST, t("updates-view-list")),
                    ("calendar", &icons::CALENDAR, t("updates-view-calendar")),
                ],
                Some(usize::from(calendar)),
                change_view,
            )
        };
        sheet = if frame().mobile {
            sheet.tool(self.update_button(ui)).tool(view)
        } else {
            sheet.tool(view).tool(self.update_button(ui))
        };
        let narrow = room() < 620.;
        if calendar {
            sheet = sheet.bar(self.calendar.controls());
        } else if self.loaded
            && (!self.arrivals.is_empty() || self.unseen || !self.search.text.is_empty())
        {
            let mut bar = vec![
                field(
                    Field {
                        key: "updates-search",
                        glyph: Some(&icons::SEARCH),
                        hint: t("updates-search"),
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
                .max_w(if narrow { 4000. } else { 360. }),
            ];
            if !frame().mobile {
                bar.push(chip(
                    "updates-unseen",
                    t("updates-only-unseen"),
                    self.unseen,
                    |ui, _| {
                        screen(ui, |s, ui| s.show_unseen(ui, !s.unseen));
                    },
                ));
            }
            if unseen > 0 && !frame().mobile {
                bar.push(el().grow(1.).min_w(0.));
                bar.push(
                    button("updates-seen", t("updates-mark-all"))
                        .quiet()
                        .glyph(&icons::EYE)
                        .on(|ui, _| see(ui, None)),
                );
            }
            sheet = sheet.bar(bar);
        }
        let mut page = col()
            .key("updates-page")
            .w_full()
            .grow(1.)
            .shrink()
            .min_h(0.)
            .children(
                (!frame().mobile
                    || self.progress.is_some()
                    || self.overview.running
                    || self.overview.last.is_some()
                    || self.overview.next.is_some())
                .then(|| under_heading(row().w_full().px(g).pb(6.).child(self.status()))),
            );
        page = page.child(if calendar {
            self.calendar.view(ui, room() - 2. * g, g)
        } else {
            self.feed(g)
        });
        if self.selection.is_active() {
            page = page.child(self.bulk());
        }
        sheet.body = page;
        sheet.build()
    }
    fn event(&mut self, _: &mut Ui, event: &Event) {
        match event {
            Event::LibraryUpdate { done, total, found } => {
                self.progress = (done < total).then_some((*done, *total, *found));
                self.overview.running = done < total;
                if done >= total {
                    self.overview_stale = true;
                    self.stale = true;
                }
            }
            Event::Library | Event::Chapters(..) | Event::Queue => self.stale = true,
            Event::Settings | Event::Categories | Event::Status => self.overview_stale = true,
            _ => {}
        }
    }
    fn tick(&mut self, ui: &mut Ui, _: &mut Tx) -> bool {
        if std::mem::take(&mut self.overview_stale) {
            self.look(ui);
        }
        if self.stale && !self.busy {
            self.load(ui);
            return true;
        }
        false
    }
    fn takes_back(&self) -> bool {
        self.selection.is_active()
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        if self.view == View::Calendar {
            return self.calendar.key(ui, &self.ctx, e, tx);
        }
        if e.key == Key::Command('f') && !e.mods.shift {
            tx.focus_when_shown("updates-search", true);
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
        match &e.key {
            Key::Escape if self.selection.is_active() => self.selection.clear(),
            Key::Command('a') => self
                .selection
                .all(self.arrivals.iter().map(|a| a.release.chapter)),
            _ if e.mods.cmd || e.mods.alt => return false,
            _ => return feed::step(&self.keys(), e, tx),
        }
        true
    }
}
