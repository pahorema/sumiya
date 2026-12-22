//! Chapters on their way to the disk, and the room they take once there.
mod lines;
pub mod space;

use super::{
    Ctx, feed,
    library::{act, plan::Selection, trouble},
};
use crate::{
    Reading, Route, Ui,
    kit::*,
    overlay::{self, Item, Question},
    state::{At, Screen},
};
use lines::{Line, Part, RunKey};
use rune::{DragPayload, GrowthSpec, Key, KeyEvent, PayloadHoverPhase};
use space::Space;
use std::{
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};
use sumiya_core::{ChapterId, Download, DownloadState, Error, Event, Timestamp};
use sumiya_downloads::{Control, Hold, QueueProgress, Target};
use sumiya_i18n::{bytes, duration, number, rate, relative, t, t_args};

const MAX: f32 = 1180.;
const SCROLL: &str = "downloads-scroll";
/// Between two looks at the sums while chapters arrive.
const EVERY: Duration = Duration::from_millis(900);

/// Chapters carried to another place in the queue.
struct Carried(Vec<ChapterId>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Queue,
    Space,
}
pub struct DownloadsScreen {
    ctx: Ctx,
    view: View,
    jobs: Vec<Download>,
    sums: QueueProgress,
    loaded: bool,
    busy: bool,
    stale: bool,
    failed: Option<Error>,
    /// The last look at the sums, and whether one is on its way.
    looked: Instant,
    looking: bool,
    open: HashMap<RunKey, bool>,
    done_open: bool,
    lines: Rc<Vec<Line>>,
    version: u64,
    place: Place,
    selection: Selection<ChapterId>,
    /// The job others would be dropped before.
    landing: Option<ChapterId>,
    space: Space,
}
fn screen(ui: &mut Ui, f: impl FnOnce(&mut DownloadsScreen, &mut Ui)) {
    ui.with::<DownloadsScreen, _>(f);
}
fn control(ui: &mut Ui, target: Target, action: Control) {
    let app = ui.app.clone();
    ui.act(
        async move { app.downloads().control(target, action).await },
        |_, _, _| {},
    );
}
/// Chapters leave the queue. Many at once deserve a question.
fn cancel(ui: &mut Ui, chapters: Vec<ChapterId>) {
    if chapters.len() < 10 {
        return control(ui, Target::Chapters(chapters), Control::Cancel);
    }
    ui.confirm(Question::new(
        t_args(
            "dialog-cancel-downloads",
            &[("count", &chapters.len().to_string())],
        ),
        t("dialog-cancel-downloads-body"),
        t("downloads-cancel"),
        move |ui, _| control(ui, Target::Chapters(chapters), Control::Cancel),
    ));
}
fn arrange(ui: &mut Ui, order: Vec<ChapterId>) {
    let app = ui.app.clone();
    ui.act(
        async move { app.downloads().arrange(order).await },
        |_, (), _| {},
    );
}
pub fn reveal_chapter(ui: &mut Ui, chapter: ChapterId) {
    let app = ui.app.clone();
    ui.act(
        async move { app.chapter_place(chapter).await },
        |ui, path, tx| {
            if tx.reveal_path(&path).is_err() {
                let text = overlay::message(
                    "error-file-missing",
                    &[("path", path.display().to_string())],
                );
                ui.overlays().toast(sumiya_core::NoticeLevel::Error, text);
            }
        },
    );
}
/// Why a chapter failed. The first line saved with it is the name of a message.
fn why(job: &Download) -> String {
    let raw = job.error.as_deref().unwrap_or_default();
    let mut lines = raw.lines();
    let first = lines.next().unwrap_or_default().trim();
    let known = !first.is_empty()
        && first
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if known {
        t(first).into_owned()
    } else if first.is_empty() {
        t("error-internal").into_owned()
    } else {
        first.to_owned()
    }
}

impl DownloadsScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx) -> Self {
        let mut s = Self {
            ctx,
            view: View::Queue,
            jobs: Vec::new(),
            sums: QueueProgress::default(),
            loaded: false,
            busy: false,
            stale: false,
            failed: None,
            looked: Instant::now(),
            looking: false,
            open: HashMap::new(),
            done_open: false,
            lines: Rc::default(),
            version: 0,
            place: Place::default(),
            selection: Selection::default(),
            landing: None,
            space: Space::default(),
        };
        s.load(ui);
        s
    }
    fn load(&mut self, ui: &mut Ui) {
        self.stale = false;
        self.busy = true;
        let (app, page) = (ui.app.clone(), self.ctx.page);
        let work = async move {
            Ok((
                app.downloads().list().await?,
                app.downloads().progress().await?,
            ))
        };
        ui.work(
            &self.ctx.scope,
            work,
            move |ui, result: sumiya_core::Result<_>, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    s.busy = false;
                    s.loaded = true;
                    match result {
                        Ok((jobs, sums)) => {
                            s.failed = None;
                            s.jobs = jobs;
                            s.sums = sums;
                            s.looked = Instant::now();
                            let known: std::collections::HashSet<ChapterId> =
                                s.jobs.iter().map(|j| j.chapter).collect();
                            s.selection.retain(|id| known.contains(&id));
                            s.arrange();
                        }
                        Err(e) => s.failed = Some(e),
                    }
                });
            },
        );
    }
    /// The sums alone: speed, time left, why nothing moves.
    fn sum(&mut self, ui: &Ui) {
        self.looking = true;
        self.looked = Instant::now();
        let (app, page) = (ui.app.clone(), self.ctx.page);
        ui.work(
            &self.ctx.scope,
            async move { app.downloads().progress().await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    s.looking = false;
                    if let Ok(sums) = result {
                        s.sums = sums;
                    }
                });
            },
        );
    }
    fn arrange(&mut self) {
        self.lines = Rc::new(lines::arrange(&self.jobs, self.done_open, &self.open));
        self.version += 1;
    }
    /// Everything that still has to come, in its order.
    fn order(&self) -> Vec<ChapterId> {
        self.jobs
            .iter()
            .filter(|j| !matches!(j.state, DownloadState::Done | DownloadState::Failed))
            .map(|j| j.chapter)
            .collect()
    }
    fn chosen(&self) -> Vec<ChapterId> {
        self.selection.list(self.jobs.iter().map(|j| j.chapter))
    }
    fn of(&self, line: &Line) -> Vec<&Download> {
        match line {
            Line::Head(..) => Vec::new(),
            Line::Title { jobs, .. } => jobs.iter().filter_map(|i| self.jobs.get(*i)).collect(),
            Line::Job(i) => self.jobs.get(*i).into_iter().collect(),
        }
    }
    fn key_of(&self, line: &Line) -> Option<String> {
        match line {
            Line::Head(..) => None,
            Line::Title {
                key: (part, manga, first),
                ..
            } => Some(format!("run-{part:?}-{manga}-{first}")),
            Line::Job(i) => Some(format!("job-{}", self.jobs.get(*i)?.chapter)),
        }
    }
    fn keys(&self) -> Vec<Option<String>> {
        self.lines.iter().map(|l| self.key_of(l)).collect()
    }
    fn choose(&mut self, chapters: &[ChapterId], range: bool, add: bool) {
        if range && let Some(last) = chapters.last() {
            let order: Vec<ChapterId> = self.jobs.iter().map(|j| j.chapter).collect();
            if let Some(to) = order.iter().position(|c| c == last) {
                self.selection.extend(&order, to, add);
            }
            return;
        }
        let every = chapters.iter().all(|id| self.selection.has(*id));
        for id in chapters {
            if self.selection.has(*id) == every {
                self.selection.toggle(*id);
            }
        }
    }
    /// What a menu or a key pressed on these is about: the selection when they are in it.
    fn meant(&self, chapters: &[ChapterId]) -> Vec<ChapterId> {
        if chapters.iter().any(|id| self.selection.has(*id)) {
            self.chosen()
        } else {
            chapters.to_vec()
        }
    }

    // ── Lines ────────────────────────────────────────────────────────────────────────
    fn head(&self, part: Part, count: usize) -> El {
        let c = p();
        let (name, glyph) = match part {
            Part::Waiting => ("downloads-queue", None),
            Part::Failed => ("downloads-failed", Some(&icons::WARNING)),
            Part::Done => ("downloads-finished", None),
        };
        let mut head = row()
            .w_full()
            .h((50. * frame().text).round())
            .pb(8.)
            .gap(10.)
            .items_end()
            .fill(c.bg)
            .border_sides([0., 0., 1., 0.], c.line_strong);
        if let Some(glyph) = glyph {
            head = head.child(icon(glyph, 16.).color(c.danger).mb(2.));
        }
        head = head
            .child(
                label(t(name), display(17., 620.), c.ink)
                    .role("heading")
                    .level(2)
                    .nowrap(),
            )
            .child(label(number(count as f64), figures(14., 500.), c.ink3).nowrap())
            .child(el().grow(1.));
        head.children(match part {
            Part::Waiting => None,
            Part::Failed => Some(
                button("failed-retry", t("downloads-retry-all"))
                    .quiet()
                    .glyph(&icons::REFRESH)
                    .on(|ui, _| {
                        let failed = ui
                            .screen::<Self>()
                            .map(|s| s.with_state(DownloadState::Failed))
                            .unwrap_or_default();
                        control(ui, Target::Chapters(failed), Control::Resume);
                    }),
            ),
            Part::Done => Some(
                row()
                    .gap(2.)
                    .center_y()
                    .child(
                        button("done-clear", t("downloads-clear"))
                            .quiet()
                            .on(|ui, _| {
                                control(ui, Target::All, Control::ClearDone);
                            })
                            .help(t("downloads-clear-hint")),
                    )
                    .child(feed::fold(
                        "done-fold".to_owned(),
                        self.done_open,
                        |ui, _| {
                            screen(ui, |s, _| {
                                s.done_open ^= true;
                                s.arrange();
                            });
                        },
                    )),
            ),
        })
    }
    fn with_state(&self, state: DownloadState) -> Vec<ChapterId> {
        self.jobs
            .iter()
            .filter(|j| j.state == state)
            .map(|j| j.chapter)
            .collect()
    }

    fn title(&self, ui: &Ui, line: &Line, key: &RunKey, open: bool) -> El {
        let list = self.of(line);
        let Some(first) = list.first() else {
            return el();
        };
        let ids: Vec<ChapterId> = list.iter().map(|j| j.chapter).collect();
        let part = key.0;
        let name = self.key_of(line).unwrap_or_default();
        let (done, pages) = list.iter().fold((0u32, 0u32), |(d, n), j| {
            (
                d + j.completed.min(j.pages.unwrap_or(0)),
                n + j.pages.unwrap_or(0),
            )
        });
        let size: u64 = list.iter().map(|j| j.bytes).sum();
        let active = list
            .iter()
            .filter(|j| j.state == DownloadState::Active)
            .count();
        let paused = list
            .iter()
            .filter(|j| j.state == DownloadState::Paused)
            .count();
        let mut facts = vec![t_args(
            "chapters-count",
            &[("count", &list.len().to_string())],
        )];
        if part == Part::Waiting {
            if active > 0 {
                facts.push(t_args(
                    "downloads-active-count",
                    &[("count", &active.to_string())],
                ));
            }
            if paused > 0 {
                facts.push(t_args(
                    "downloads-paused-count",
                    &[("count", &paused.to_string())],
                ));
            }
        }
        if size > 0 {
            facts.push(bytes(size));
        }
        let detail = facts.join(" · ");
        let mut face = feed::title_line(
            ui,
            feed::TitleLine {
                key: name.clone(),
                id: first.manga,
                revision: 0,
                title: &first.title,
                spoken: format!("{}, {detail}", first.title),
                detail,
                fresh: false,
                dim: false,
                chosen: ids.iter().all(|id| self.selection.has(*id)),
            },
        );
        if part == Part::Waiting && room() >= 760. && pages > 0 {
            face = face.child(col().w(150.).child(meter(done as f32 / pages as f32)));
        }
        let mut actions = Vec::new();
        let on = |ids: &Vec<ChapterId>, action: Control| {
            let ids = ids.clone();
            move |ui: &mut Ui, _: &mut Tx| control(ui, Target::Chapters(ids.clone()), action)
        };
        match part {
            Part::Waiting => {
                let resume = paused == list.len();
                actions.push(if resume {
                    tool(
                        format!("{name}-resume"),
                        &icons::PLAY,
                        t("resume"),
                        on(&ids, Control::Resume),
                    )
                } else {
                    tool(
                        format!("{name}-pause"),
                        &icons::PAUSE,
                        t("pause"),
                        on(&ids, Control::Pause),
                    )
                });
                actions.push(tool(
                    format!("{name}-top"),
                    &icons::PRIORITY,
                    t("downloads-first"),
                    on(&ids, Control::Top),
                ));
            }
            Part::Failed => actions.push(tool(
                format!("{name}-retry"),
                &icons::REFRESH,
                t("retry"),
                on(&ids, Control::Resume),
            )),
            Part::Done => {}
        }
        let gone = ids.clone();
        actions.push(if part == Part::Done {
            tool(
                format!("{name}-clear"),
                &icons::CLOSE,
                t("downloads-clear-one"),
                on(&ids, Control::ClearDone),
            )
        } else {
            tool(
                format!("{name}-cancel"),
                &icons::CLOSE,
                t("downloads-cancel"),
                move |ui, _| cancel(ui, gone.clone()),
            )
        });
        let flip = *key;
        face = face.child(reveal(name.clone(), actions)).child(feed::fold(
            format!("{name}-fold"),
            open,
            move |ui, _| {
                screen(ui, |s, _| {
                    s.open.insert(flip, !open);
                    s.arrange();
                });
            },
        ));
        self.finish(
            face,
            name,
            first.chapter,
            ids,
            part == Part::Waiting,
            move |ui, _| {
                screen(ui, |s, _| {
                    s.open.insert(flip, !open);
                    s.arrange();
                });
            },
        )
    }

    fn job(&self, line: &Line) -> El {
        let c = p();
        let Some(&job) = self.of(line).first() else {
            return el();
        };
        let key = self.key_of(line).unwrap_or_default();
        let id = job.chapter;
        let (state, detail) = self.told(job);
        let tall = (dense(48., 42., 34.) * frame().text).round();
        let inset = 10. + ((feed::title_height() - 12.) * 0.7).round() - 16.;
        let glyph = match job.state {
            DownloadState::Active => spinner(16., c.accent_ink),
            DownloadState::Queued => icon(&icons::CLOCK, 16.).color(c.ink3),
            DownloadState::Paused => icon(&icons::PAUSE, 16.).color(c.ink3),
            DownloadState::Failed => icon(&icons::WARNING, 16.).color(c.danger),
            DownloadState::Done => icon(&icons::CHECK, 16.).color(c.ink3),
        };
        let chosen = self.selection.has(id);
        let mut face = row()
            .key(key.clone())
            .role("button")
            .label(format!("{}, {}, {detail}", job.chapter_title, t(state)))
            .focusable(true)
            .cursor(Cursor::Pointer)
            .w_full()
            .h(tall)
            .pl(inset)
            .pr(6.)
            .gap(14.)
            .center_y()
            .border_sides([0., 0., 1., 0.], c.line)
            .fill(if chosen {
                c.accent_soft
            } else {
                Color::TRANSPARENT
            })
            .hover(c.hover)
            .hover_group()
            .child(row().size(26., 26.).center().child(glyph))
            .child(
                label(job.chapter_title.clone(), body(13., 520.), c.ink)
                    .shrink()
                    .truncate()
                    .help_when_truncated(job.chapter_title.clone()),
            );
        if job.upscale {
            face = face.child(
                el().help(t("downloads-enhance"))
                    .child(icon(&icons::SPARK, 13.).color(c.ink3)),
            );
        }
        face = face.child(el().grow(1.).min_w(0.));
        let ink = if job.state == DownloadState::Failed {
            c.danger
        } else {
            c.ink3
        };
        let failed = job.state == DownloadState::Failed;
        let mut told = label(
            detail.clone(),
            if failed {
                body(12.5, 480.)
            } else {
                figures(13.5, 480.)
            },
            ink,
        )
        .truncate()
        .help_when_truncated(detail);
        if failed {
            told = told.shrink();
        }
        let mut actions = Vec::new();
        let act_on = |action: Control| {
            move |ui: &mut Ui, _: &mut Tx| control(ui, Target::Chapters(vec![id]), action)
        };
        match job.state {
            DownloadState::Queued | DownloadState::Active => {
                if job.state == DownloadState::Queued {
                    actions.push(tool(
                        format!("{key}-top"),
                        &icons::PRIORITY,
                        t("downloads-first"),
                        act_on(Control::Top),
                    ));
                }
                actions.push(tool(
                    format!("{key}-pause"),
                    &icons::PAUSE,
                    t("pause"),
                    act_on(Control::Pause),
                ));
            }
            DownloadState::Paused => actions.push(tool(
                format!("{key}-resume"),
                &icons::PLAY,
                t("resume"),
                act_on(Control::Resume),
            )),
            DownloadState::Failed => actions.push(tool(
                format!("{key}-retry"),
                &icons::REFRESH,
                t("retry"),
                act_on(Control::Resume),
            )),
            DownloadState::Done => {
                actions.push(tool(
                    format!("{key}-show"),
                    &icons::FOLDER,
                    t("show-in-folder"),
                    move |ui, _| reveal_chapter(ui, id),
                ));
            }
        }
        actions.push(if job.state == DownloadState::Done {
            tool(
                format!("{key}-clear"),
                &icons::CLOSE,
                t("downloads-clear-one"),
                act_on(Control::ClearDone),
            )
        } else {
            tool(
                format!("{key}-cancel"),
                &icons::CLOSE,
                t("downloads-cancel"),
                act_on(Control::Cancel),
            )
        });
        face = face.child(reveal(key.clone(), actions)).child(told);
        if matches!(job.state, DownloadState::Active | DownloadState::Paused) && room() >= 620. {
            let part = job
                .pages
                .filter(|p| *p > 0)
                .map_or(0., |p| job.completed as f32 / p as f32);
            let paused = job.state == DownloadState::Paused;
            face = face.child(el().w(120.).child(meter_with(
                part,
                3.,
                if paused { c.ink3 } else { c.accent },
            )));
        }
        face = face.child(el().w(6.));
        self.finish(
            face,
            key,
            id,
            vec![id],
            !matches!(job.state, DownloadState::Done | DownloadState::Failed),
            move |ui, tx| {
                feed::open(
                    ui,
                    tx,
                    Route::Read(Reading {
                        chapter: id,
                        at: At::Resume,
                    }),
                );
            },
        )
    }
    /// The state of a job in words, and the figures that go with it.
    fn told(&self, job: &Download) -> (&'static str, String) {
        let live = self.sums.chapters.iter().find(|p| p.chapter == job.chapter);
        match job.state {
            DownloadState::Active => {
                let mut parts = Vec::new();
                if let Some(pages) = job.pages {
                    parts.push(t_args(
                        "of-total",
                        &[
                            ("done", &number(job.completed.into())),
                            ("total", &number(pages.into())),
                        ],
                    ));
                }
                if let Some(p) = live.filter(|p| p.bytes_per_second > 0) {
                    parts.push(rate(p.bytes_per_second));
                }
                if parts.is_empty() {
                    parts.push(t("download-active").into_owned());
                }
                ("download-active", parts.join(" · "))
            }
            DownloadState::Queued => {
                // A retry waits for its moment.
                let later = job.ready.filter(|at| *at > Timestamp::now());
                let text = match later {
                    Some(at) => t_args("downloads-retry-at", &[("date", &relative(at))]),
                    None => job
                        .pages
                        .map(|n| t_args("pages-count", &[("count", &n.to_string())]))
                        .unwrap_or_default(),
                };
                ("download-queued", text)
            }
            DownloadState::Paused => {
                let text = match job.pages.filter(|_| job.completed > 0) {
                    Some(pages) => t_args(
                        "of-total",
                        &[
                            ("done", &number(job.completed.into())),
                            ("total", &number(pages.into())),
                        ],
                    ),
                    None => t("download-paused").into_owned(),
                };
                ("download-paused", text)
            }
            DownloadState::Failed => ("download-failed", why(job)),
            DownloadState::Done => (
                "download-done",
                if job.bytes > 0 {
                    bytes(job.bytes)
                } else {
                    String::new()
                },
            ),
        }
    }
    /// Selection, menus and carrying, the same for a chapter and for a run of them.
    fn finish(
        &self,
        mut face: El,
        key: String,
        first: ChapterId,
        ids: Vec<ChapterId>,
        movable: bool,
        press: impl Fn(&mut Ui, &mut Tx) + 'static,
    ) -> El {
        let c = p();
        let active = self.selection.is_active();
        let chosen = ids.iter().all(|id| self.selection.has(*id));
        let ticked = ids.clone();
        face = face.child(
            tick(format!("{key}-tick"), t("select"), chosen, move |ui, _| {
                screen(ui, |s, _| s.choose(&ticked, false, true))
            })
            .absolute(4., 4.)
            .focusable(false)
            .group_opacity(if active { 1. } else { 0. }, 1.),
        );
        if self.landing == Some(first) {
            face = face.child(
                el().absolute(0., -1.)
                    .w_full()
                    .h(2.)
                    .fill(c.accent)
                    .inert()
                    .a11y_hidden(),
            );
        }
        if movable {
            let carried = ids.clone();
            let count = ids.len();
            let own = ids.clone();
            face = face
                .draggable(move |ui: &Ui| {
                    let s = ui.screen::<Self>()?;
                    Some(DragPayload::new(Carried(s.meant(&carried))))
                })
                .drag_preview(move |ui: &Ui| {
                    let c = p();
                    let n = ui.screen::<Self>().map_or(count, |s| s.meant(&own).len());
                    row()
                        .h(36.)
                        .px(12.)
                        .gap(9.)
                        .center_y()
                        .radius(4.)
                        .fill(c.surface)
                        .border(1., c.line_strong)
                        .child(icon(&icons::DOWNLOAD, 16.).color(c.accent_ink))
                        .child(
                            label(
                                t_args("chapters-count", &[("count", &n.to_string())]),
                                body(13., 600.),
                                c.ink,
                            )
                            .nowrap(),
                        )
                })
                .accepts_payload(|_: &Ui, payload| payload.is::<Carried>())
                .on_payload_hover(move |ui: &mut Ui, hover, _| {
                    screen(ui, |s, _| {
                        s.landing = (hover.phase() != PayloadHoverPhase::Leave).then_some(first)
                    });
                })
                .on_payload_drop_as(move |ui: &mut Ui, carried: &Carried, _, _| {
                    let moved = carried.0.clone();
                    screen(ui, |s, ui| {
                        s.landing = None;
                        if let Some(order) = lines::reorder(&s.order(), &moved, first) {
                            arrange(ui, order);
                        }
                    });
                });
        }
        let (pressed, menu) = (ids.clone(), ids);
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
                press(ui, tx);
            }
        })
        .on_secondary_press(move |ui: &mut Ui, at, _| {
            let items = ui
                .screen::<Self>()
                .map(|s| s.menu(&s.meant(&menu)))
                .unwrap_or_default();
            ui.overlays().context_menu(at.x, at.y, items);
        })
    }
    fn menu(&self, ids: &[ChapterId]) -> Vec<Item> {
        let jobs: Vec<&Download> = self
            .jobs
            .iter()
            .filter(|j| ids.contains(&j.chapter))
            .collect();
        let any = |test: fn(DownloadState) -> bool| jobs.iter().any(|j| test(j.state));
        let on = |action: Control| {
            let ids = ids.to_vec();
            move |ui: &mut Ui, _: &mut Tx| control(ui, Target::Chapters(ids.clone()), action)
        };
        let mut items = Vec::new();
        if let [one] = jobs.as_slice() {
            let (chapter, manga) = (one.chapter, one.manga);
            items.push(
                Item::new("job-read", t("notify-read"), move |ui, _| {
                    ui.go(Route::Read(Reading {
                        chapter,
                        at: At::Resume,
                    }))
                })
                .glyph(&icons::PLAY),
            );
            items.push(
                Item::new("job-title", t("title-open"), move |ui, _| {
                    ui.go(Route::Manga(manga))
                })
                .glyph(&icons::LIBRARY),
            );
            if one.state == DownloadState::Done {
                items.push(
                    Item::new("job-show", t("show-in-folder"), move |ui, _| {
                        reveal_chapter(ui, chapter)
                    })
                    .glyph(&icons::FOLDER),
                );
            }
            items.push(Item::rule());
        }
        if any(|s| matches!(s, DownloadState::Paused)) {
            items.push(
                Item::new("jobs-resume", t("resume"), on(Control::Resume)).glyph(&icons::PLAY),
            );
        }
        if any(|s| s == DownloadState::Failed) {
            items.push(
                Item::new("jobs-retry", t("retry"), on(Control::Resume)).glyph(&icons::REFRESH),
            );
        }
        if any(|s| matches!(s, DownloadState::Queued | DownloadState::Active)) {
            items
                .push(Item::new("jobs-pause", t("pause"), on(Control::Pause)).glyph(&icons::PAUSE));
        }
        if any(|s| matches!(s, DownloadState::Queued | DownloadState::Paused)) {
            items.push(
                Item::new("jobs-top", t("downloads-first"), on(Control::Top))
                    .glyph(&icons::PRIORITY),
            );
            items.push(
                Item::new("jobs-bottom", t("downloads-last"), on(Control::Bottom))
                    .glyph(&icons::DOWN),
            );
        }
        items.push(Item::rule());
        if any(|s| s == DownloadState::Done) {
            items.push(
                Item::new(
                    "jobs-clear",
                    t("downloads-clear-one"),
                    on(Control::ClearDone),
                )
                .glyph(&icons::CLOSE),
            );
        }
        if any(|s| s != DownloadState::Done) {
            let ids: Vec<ChapterId> = jobs
                .iter()
                .filter(|j| j.state != DownloadState::Done)
                .map(|j| j.chapter)
                .collect();
            items.push(
                Item::new("jobs-cancel", t("downloads-cancel"), move |ui, _| {
                    cancel(ui, ids.clone())
                })
                .glyph(&icons::CLOSE)
                .danger(),
            );
        }
        items
    }

    // ── Around the list ──────────────────────────────────────────────────────────────
    /// How much there is, how fast it comes, how long it takes.
    fn band(&self) -> El {
        let c = p();
        let all = &self.sums.all;
        let big = |value: String, name: &str| {
            col()
                .gap(1.)
                .child(label(value, figures(23., 620.), c.ink).nowrap())
                .child(label(t(name), body(12., 450.), c.ink3).nowrap())
        };
        let mut facts = row().w_full().gaps(14., 40.).flex_wrap().items_end();
        facts = facts
            .child(big(number(all.active.into()), "downloads-active"))
            .child(big(
                number((all.queued + all.paused).into()),
                "downloads-waiting",
            ));
        if all.pages > 0 {
            let pages = t_args(
                "of-total",
                &[
                    ("done", &number(all.pages_done.into())),
                    ("total", &number(all.pages.into())),
                ],
            );
            facts = facts.child(big(pages, "pages"));
        }
        if all.bytes_per_second > 0 {
            facts = facts.child(big(rate(all.bytes_per_second), "downloads-rate"));
        }
        if let Some(left) = all.seconds_left.filter(|_| all.active > 0) {
            facts = facts.child(big(duration(u64::from(left.max(1))), "downloads-left"));
        }
        let part = if all.pages > 0 {
            all.pages_done as f32 / all.pages as f32
        } else {
            0.
        };
        col()
            .key("downloads-band")
            .w_full()
            .pb(18.)
            .gap(14.)
            .child(facts)
            .child(meter_with(part, 4., c.accent))
    }
    /// Why nothing starts, with the way to start anyway.
    fn hold(&self, ui: &Ui) -> Option<El> {
        let hold = self.sums.hold.filter(|_| self.sums.all.queued > 0)?;
        let (text, glyph): (Cow<'static, str>, _) = match hold {
            Hold::Offline => (t("downloads-offline"), &icons::CLOUD_OFF),
            Hold::Schedule => (t("downloads-outside-hours"), &icons::CLOCK),
            Hold::Battery => (t("downloads-battery"), &icons::BATTERY),
            Hold::Metered => (t("downloads-metered"), &icons::GLOBE),
            Hold::Space => (t("notice-download-space"), &icons::WARNING),
        };
        let action = match hold {
            Hold::Offline if ui.settings().network.offline => Some(
                button("hold-online", t("downloads-go-online"))
                    .on(|ui, _| ui.change(|s| s.network.offline = false)),
            ),
            Hold::Offline => None,
            Hold::Space => Some(button("hold-space", t("downloads-make-room")).on(|ui, _| {
                screen(ui, |s, ui| s.show(ui, View::Space));
            })),
            _ => Some(button("hold-force", t("downloads-go-anyway")).on(|ui, _| {
                ui.app.downloads().force();
                screen(ui, |s, ui| s.sum(ui));
            })),
        };
        Some(note("downloads-hold", glyph, text, action))
    }
    fn show(&mut self, ui: &mut Ui, view: View) {
        self.view = view;
        self.selection.clear();
        if view == View::Space {
            let ctx = self.ctx.clone();
            self.space.load(ui, &ctx);
        }
    }

    fn queue(&self, ui: &Ui, g: f32) -> El {
        if let Some(e) = &self.failed {
            return trouble(e, g, |ui, _| screen(ui, |s, ui| s.load(ui)));
        }
        if !self.loaded {
            return col().w_full().px(g).child(skeleton());
        }
        if self.jobs.is_empty() {
            let library = button("go-library", t("command-library"))
                .primary()
                .glyph(&icons::LIBRARY)
                .on(|ui, _| ui.start(Route::Library));
            return col().w_full().grow(1.).px(g).child(empty(
                t("empty-downloads"),
                t("empty-downloads-hint"),
                vec![library],
                false,
            ));
        }
        let all = &self.sums.all;
        let mut page = col().w_full().px(g).pb(if self.selection.is_active() {
            100.
        } else {
            48.
        });
        if let Some(hold) = self.hold(ui) {
            page = page.child(el().w_full().pb(16.).child(hold));
        }
        if all.active + all.queued + all.paused > 0 {
            page = page.child(self.band());
        }
        let heights = (
            (50. * frame().text).round(),
            feed::title_height(),
            (dense(48., 42., 34.) * frame().text).round(),
        );
        let (keys, rows, sizes) = (self.lines.clone(), self.lines.clone(), self.lines.clone());
        let list = col()
            .key("queue")
            .role("list")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                self.lines.len(),
                heights.1,
                move |ui: &Ui, i| {
                    let own = ui
                        .screen::<Self>()
                        .zip(keys.get(i))
                        .and_then(|(s, l)| s.key_of(l));
                    Cow::Owned(own.unwrap_or_else(|| match keys.get(i) {
                        Some(Line::Head(part, _)) => format!("part-{part:?}"),
                        _ => format!("line-{i}"),
                    }))
                },
                move |ui: &Ui, i| {
                    let Some(s) = ui.screen::<Self>() else {
                        return el();
                    };
                    match rows.get(i) {
                        Some(Line::Head(part, count)) => s.head(*part, *count),
                        Some(line @ Line::Title { key, open, .. }) => s.title(ui, line, key, *open),
                        Some(line) => s.job(line),
                        None => el(),
                    }
                },
            )
            .virtual_rows_version(self.version)
            .virtual_row_heights(move |_: &Ui, i| match sizes.get(i) {
                Some(Line::Head(..)) => heights.0,
                Some(Line::Job(_)) => heights.2,
                _ => heights.1,
            })
            .virtual_row_heights_version((self.version, heights.1.to_bits(), heights.2.to_bits()));
        page = page.on_key(|ui: &mut Ui, e: &KeyEvent, tx: &mut Tx| {
            let space = matches!(&e.key, Key::Text(k) if k == " ");
            let mut used = false;
            screen(ui, |s, _| {
                if let Some(i) = feed::focused(&s.keys(), tx).filter(|_| space) {
                    let ids: Vec<ChapterId> = s.of(&s.lines[i]).iter().map(|j| j.chapter).collect();
                    s.choose(&ids, e.mods.shift, true);
                    used = true;
                }
            });
            used
        });
        scroller_at(SCROLL, &self.place, page.child(list))
    }
    fn bulk(&self) -> El {
        let c = p();
        let ids = self.chosen();
        let n = ids.len();
        let states: Vec<DownloadState> = self
            .jobs
            .iter()
            .filter(|j| ids.contains(&j.chapter))
            .map(|j| j.state)
            .collect();
        let slim = room() < 860.;
        let entry = |key: &'static str, glyph: &'static Icon, name: &str, action: Control| {
            let ids = ids.clone();
            let press = move |ui: &mut Ui, _: &mut Tx| {
                screen(ui, |s, _| s.selection.clear());
                if action == Control::Cancel {
                    cancel(ui, ids.clone())
                } else {
                    control(ui, Target::Chapters(ids.clone()), action)
                }
            };
            if slim {
                tool(key, glyph, t(name), press)
            } else {
                button(key, t(name)).quiet().glyph(glyph).on(press)
            }
        };
        let any = |test: fn(&DownloadState) -> bool| states.iter().any(test);
        let mut slab = row()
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
            );
        if any(|s| matches!(s, DownloadState::Paused | DownloadState::Failed)) {
            slab = slab.child(entry(
                "bulk-resume",
                &icons::PLAY,
                "resume",
                Control::Resume,
            ));
        }
        if any(|s| matches!(s, DownloadState::Queued | DownloadState::Active)) {
            slab = slab.child(entry("bulk-pause", &icons::PAUSE, "pause", Control::Pause));
        }
        if any(|s| matches!(s, DownloadState::Queued | DownloadState::Paused)) {
            slab = slab
                .child(entry(
                    "bulk-top",
                    &icons::PRIORITY,
                    "downloads-first",
                    Control::Top,
                ))
                .child(entry(
                    "bulk-bottom",
                    &icons::DOWN,
                    "downloads-last",
                    Control::Bottom,
                ));
        }
        slab = slab.child(if any(|s| *s != DownloadState::Done) {
            entry(
                "bulk-cancel",
                &icons::TRASH,
                "downloads-cancel",
                Control::Cancel,
            )
        } else {
            entry(
                "bulk-clear",
                &icons::CLOSE,
                "downloads-clear-one",
                Control::ClearDone,
            )
        });
        row()
            .key("bulk-place")
            .pin(Some(0.), None, Some(0.), Some(20.))
            .justify_center()
            .transition(rise())
            .child(slab)
    }
}

impl Screen for DownloadsScreen {
    fn title(&self, _: &Ui) -> String {
        t("nav-downloads").into_owned()
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let g = gutter(MAX);
        let mut sheet = Sheet::new(Screen::title(self, ui), el()).max(MAX);
        let all = &self.sums.all;
        let left = all.active + all.queued + all.paused;
        if self.view == View::Queue && left > 0 {
            sheet = sheet.count(left as usize);
        }
        sheet = sheet.tool(segmented(
            "downloads-view",
            &[t("downloads-queue"), t("downloads-space-view")],
            Some(usize::from(self.view == View::Space)),
            92.,
            |ui, i| {
                screen(ui, |s, ui| {
                    s.show(ui, if i == 1 { View::Space } else { View::Queue })
                })
            },
        ));
        if self.view == View::Queue && left > 0 {
            let paused = all.active + all.queued == 0;
            sheet = sheet.tool(if paused {
                button("downloads-resume-all", t("downloads-resume-all"))
                    .primary()
                    .glyph(&icons::PLAY)
                    .on(|ui, _| {
                        let paused = ui
                            .screen::<Self>()
                            .map(|s| s.with_state(DownloadState::Paused))
                            .unwrap_or_default();
                        control(ui, Target::Chapters(paused), Control::Resume);
                    })
            } else {
                button("downloads-pause-all", t("downloads-pause-all"))
                    .glyph(&icons::PAUSE)
                    .on(|ui, _| control(ui, Target::All, Control::Pause))
            });
        }
        sheet = sheet.tool(tool(
            "downloads-settings",
            &icons::SETTINGS,
            t("nav-settings"),
            |ui, _| ui.go(Route::Settings(Some("downloads"))),
        ));
        let mut body = col()
            .w_full()
            .grow(1.)
            .shrink()
            .min_h(0.)
            .pt(4.)
            .child(match self.view {
                View::Queue => self.queue(ui, g),
                View::Space => self.space.view(ui, room() - 2. * g, g),
            });
        if self.view == View::Queue && self.selection.is_active() {
            body = body.child(self.bulk());
        }
        sheet.body = body;
        sheet.build()
    }
    fn event(&mut self, ui: &mut Ui, event: &Event) {
        match event {
            Event::Queue => self.stale = true,
            Event::Download(d) => {
                if let Some(job) = self.jobs.iter_mut().find(|j| j.chapter == d.chapter) {
                    if job.state == d.state {
                        job.completed = d.completed;
                        job.pages = d.pages.or(job.pages);
                        job.bytes = d.bytes;
                    } else {
                        // It goes to another part of the page.
                        self.stale = true;
                    }
                }
            }
            Event::Library | Event::Chapters(..) | Event::Settings if self.view == View::Space => {
                self.space.stale = true
            }
            Event::Status | Event::Settings if !self.looking => self.sum(ui),
            _ => {}
        }
        if matches!(event, Event::Queue | Event::Task) && self.view == View::Space {
            self.space.stale = true;
        }
    }
    fn tick(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        let mut drawn = false;
        if self.stale && !self.busy {
            self.load(ui);
            drawn = true;
        }
        if self.view == View::Space {
            let ctx = self.ctx.clone();
            self.space.tick(ui, &ctx);
        }
        if self.sums.all.active > 0 {
            if !self.looking && self.looked.elapsed() >= EVERY {
                self.sum(ui);
            }
            tx.wake_after(EVERY);
        }
        drawn
    }
    fn shown(&mut self, ui: &mut Ui) {
        self.load(ui);
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        if self.view == View::Space || tx.text_focused() {
            return false;
        }
        let keys = self.keys();
        let here: Vec<ChapterId> = feed::focused(&keys, tx)
            .map(|i| self.of(&self.lines[i]).iter().map(|j| j.chapter).collect())
            .unwrap_or_default();
        let meant = self.meant(&here);
        match &e.key {
            Key::Escape if self.selection.is_active() => self.selection.clear(),
            Key::Command('a') => self.selection.all(self.jobs.iter().map(|j| j.chapter)),
            Key::Up | Key::Down if e.mods.alt && !meant.is_empty() => {
                if let Some(order) = lines::nudge(&self.order(), &meant, e.key == Key::Down) {
                    arrange(ui, order);
                }
            }
            Key::Delete if !meant.is_empty() => {
                let done = self
                    .jobs
                    .iter()
                    .filter(|j| meant.contains(&j.chapter))
                    .all(|j| j.state == DownloadState::Done);
                if done {
                    control(ui, Target::Chapters(meant), Control::ClearDone)
                } else {
                    cancel(ui, meant)
                }
            }
            _ if e.mods.cmd || e.mods.alt => return false,
            _ => return feed::step(&keys, e, tx),
        }
        true
    }
}
/// The files of these chapters go for good: say how much, then ask.
pub fn delete(ui: &mut Ui, chapters: Vec<ChapterId>, size: u64) {
    ui.confirm(
        Question::new(
            t_args(
                "dialog-delete-chapters",
                &[("count", &chapters.len().to_string())],
            ),
            format!(
                "{} {}",
                t_args(
                    "dialog-remove-component-body-short",
                    &[("size", &bytes(size))]
                ),
                t("dialog-delete-chapters-body")
            ),
            t("delete"),
            move |ui, _| act::delete_files(ui, chapters),
        )
        .danger(),
    );
}
