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
    overlay::{Item, Question},
    state::{At, Screen},
};
use lines::{Line, Part, RunKey};
use rune::{DragPayload, GrowthSpec, Key, KeyEvent, PayloadHoverPhase};
use space::Space;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};
use sumiya_core::{ChapterId, Download, DownloadState, Error, Event, Timestamp};
use sumiya_downloads::{Control, Hold, QueueProgress, Target};
use sumiya_i18n::{bytes, duration, message, number, rate, t, t_args};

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
    /// Keep retry countdowns moving even when no job is running.
    retry_until: Option<Timestamp>,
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
                let text = message(
                    "error-file-missing",
                    &[("path", path.display().to_string())],
                );
                ui.overlays().toast(sumiya_core::NoticeLevel::Error, text);
            }
        },
    );
}
/// The queue saves a message key on the first line and technical details below.
/// Older rows may name a message whose arguments were never saved.
pub(super) fn why(error: Option<&str>) -> String {
    let key = error
        .and_then(|s| s.lines().next())
        .unwrap_or_default()
        .trim();
    if key.starts_with("error-")
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        let text = t(key);
        if text != key && !text.contains('{') {
            return text.into_owned();
        }
    }
    t(match key {
        "error-rate-limited-for" => "error-rate-limited",
        _ if key.starts_with("error-source-") => "error-network",
        _ => "error-internal",
    })
    .into_owned()
}

fn narrow() -> bool {
    room() - 2. * gutter(MAX) < 680. * frame().text
}

fn job_height() -> f32 {
    let height = if narrow() {
        dense(62., 56., 50.)
    } else {
        dense(48., 42., 34.)
    };
    (height * frame().text).round().max(touch(34., 48.))
}

fn retry_notice(job: &Download, now: Timestamp) -> Option<String> {
    let ready = job.ready.filter(|at| *at > now)?;
    Some(t_args(
        "downloads-retry-in",
        &[("time", &duration(ready.0.abs_diff(now.0)))],
    ))
}

/// Resume, retry and skip the wait all use the same service command. Keep their
/// targets distinct in a mixed selection, including in the confirmation count.
struct JobAction {
    key: &'static str,
    label: &'static str,
    glyph: &'static Icon,
    control: Control,
    applies: fn(&Download) -> bool,
}

const ACTIONS: &[JobAction] = &[
    JobAction {
        key: "resume",
        label: "resume",
        glyph: &icons::PLAY,
        control: Control::Resume,
        applies: |j| j.state == DownloadState::Paused,
    },
    JobAction {
        key: "retry",
        label: "retry",
        glyph: &icons::REFRESH,
        control: Control::Resume,
        applies: |j| {
            j.state == DownloadState::Failed
                || (j.state == DownloadState::Queued && j.ready.is_some())
        },
    },
    JobAction {
        key: "pause",
        label: "pause",
        glyph: &icons::PAUSE,
        control: Control::Pause,
        applies: |j| matches!(j.state, DownloadState::Queued | DownloadState::Active),
    },
    JobAction {
        key: "top",
        label: "downloads-first",
        glyph: &icons::PRIORITY,
        control: Control::Top,
        applies: |j| matches!(j.state, DownloadState::Queued | DownloadState::Paused),
    },
    JobAction {
        key: "bottom",
        label: "downloads-last",
        glyph: &icons::DOWN,
        control: Control::Bottom,
        applies: |j| matches!(j.state, DownloadState::Queued | DownloadState::Paused),
    },
    JobAction {
        key: "clear",
        label: "downloads-clear-one",
        glyph: &icons::CLOSE,
        control: Control::ClearDone,
        applies: |j| j.state == DownloadState::Done,
    },
    JobAction {
        key: "cancel",
        label: "downloads-cancel",
        glyph: &icons::TRASH,
        control: Control::Cancel,
        applies: |j| j.state != DownloadState::Done,
    },
];

impl JobAction {
    fn targets<'a>(&self, jobs: impl Iterator<Item = &'a Download>) -> Vec<ChapterId> {
        jobs.filter(|j| (self.applies)(j))
            .map(|j| j.chapter)
            .collect()
    }
    fn run(&self, ui: &mut Ui, ids: Vec<ChapterId>) {
        if self.control == Control::Cancel {
            cancel(ui, ids);
        } else {
            control(ui, Target::Chapters(ids), self.control);
        }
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
            retry_until: None,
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
        let work = async move { app.downloads().snapshot().await };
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
                            s.retry_until = s
                                .jobs
                                .iter()
                                .filter(|j| j.state == DownloadState::Queued)
                                .filter_map(|j| j.ready)
                                .max();
                            if s.selection.is_active() {
                                let known: HashSet<_> = s.jobs.iter().map(|j| j.chapter).collect();
                                s.selection.retain(|id| known.contains(&id));
                            }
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
        if self.looking || self.busy || self.stale || self.failed.is_some() {
            return;
        }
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
    fn of<'a>(&'a self, line: &'a Line) -> impl Iterator<Item = &'a Download> {
        line.indices().iter().filter_map(move |i| self.jobs.get(*i))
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
            let order = lines::chapter_order(&self.lines, &self.jobs);
            if let Some(to) = order.iter().position(|c| c == last) {
                self.selection.extend(&order, to, add);
                self.selection.all(chapters.iter().copied());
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
        let retry = |ui: &mut Ui, _: &mut Tx| {
            let failed = ui
                .screen::<Self>()
                .map(|s| s.with_state(DownloadState::Failed))
                .unwrap_or_default();
            control(ui, Target::Chapters(failed), Control::Resume);
        };
        let clear = |ui: &mut Ui, _: &mut Tx| control(ui, Target::All, Control::ClearDone);
        head.children(match part {
            Part::Waiting => None,
            Part::Failed => Some(if narrow() {
                tool(
                    "failed-retry",
                    &icons::REFRESH,
                    t("downloads-retry-all"),
                    retry,
                )
            } else {
                button("failed-retry", t("downloads-retry-all"))
                    .quiet()
                    .glyph(&icons::REFRESH)
                    .on(retry)
            }),
            Part::Done => Some(
                row()
                    .gap(2.)
                    .center_y()
                    .child(if frame().mobile {
                        button("done-clear", t("downloads-clear"))
                            .quiet()
                            .on(move |ui, _| {
                                ui.confirm(Question::new(
                                    t("downloads-clear"),
                                    t("downloads-clear-hint"),
                                    t("downloads-clear"),
                                    clear,
                                ));
                            })
                    } else if narrow() {
                        tool("done-clear", &icons::CLOSE, t("downloads-clear"), clear).help(
                            format!("{}. {}", t("downloads-clear"), t("downloads-clear-hint")),
                        )
                    } else {
                        button("done-clear", t("downloads-clear"))
                            .quiet()
                            .on(clear)
                            .help(t("downloads-clear-hint"))
                    })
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
        let Some(first) = self.of(line).next() else {
            return el();
        };
        let part = key.0;
        let name = self.key_of(line).unwrap_or_default();
        let mut ids = Vec::with_capacity(line.indices().len());
        let (mut active, mut paused, mut size) = (0usize, 0usize, 0u64);
        let (mut done, mut pages) = (0u64, 0u64);
        let mut known = part == Part::Waiting && !narrow();
        for job in self.of(line) {
            ids.push(job.chapter);
            size += job.bytes;
            active += usize::from(job.state == DownloadState::Active);
            paused += usize::from(job.state == DownloadState::Paused);
            if known {
                if let Some(total) = job.pages.filter(|n| *n > 0) {
                    done += u64::from(job.completed.min(total));
                    pages += u64::from(total);
                } else {
                    known = false;
                }
            }
        }
        let ids = Rc::new(ids);
        let mut facts = vec![t_args(
            "chapters-count",
            &[("count", &ids.len().to_string())],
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
        if known {
            face = face.child(col().w(150.).child(meter(done as f32 / pages as f32)));
        }
        let flip = *key;
        let fold = move |ui: &mut Ui, _: &mut Tx| {
            screen(ui, |s, _| {
                s.open.insert(flip, !open);
                s.arrange();
            });
        };
        if frame().mobile {
            face = face.child(feed::fold(format!("{name}-fold"), open, fold));
            return self.finish(face, name, first.chapter, ids, part == Part::Waiting, fold);
        }
        let mut actions = Vec::new();
        let on = |action: Control| {
            let ids = ids.clone();
            move |ui: &mut Ui, _: &mut Tx| control(ui, Target::Chapters(ids.to_vec()), action)
        };
        match part {
            Part::Waiting => {
                let resume = paused == ids.len();
                actions.push(if resume {
                    tool(
                        format!("{name}-resume"),
                        &icons::PLAY,
                        t("resume"),
                        on(Control::Resume),
                    )
                } else {
                    tool(
                        format!("{name}-pause"),
                        &icons::PAUSE,
                        t("pause"),
                        on(Control::Pause),
                    )
                });
                actions.push(tool(
                    format!("{name}-top"),
                    &icons::PRIORITY,
                    t("downloads-first"),
                    on(Control::Top),
                ));
            }
            Part::Failed => actions.push(tool(
                format!("{name}-retry"),
                &icons::REFRESH,
                t("retry"),
                on(Control::Resume),
            )),
            Part::Done => {}
        }
        let gone = ids.clone();
        actions.push(if part == Part::Done {
            tool(
                format!("{name}-clear"),
                &icons::CLOSE,
                t("downloads-clear-one"),
                on(Control::ClearDone),
            )
        } else {
            tool(
                format!("{name}-cancel"),
                &icons::CLOSE,
                t("downloads-cancel"),
                move |ui, _| cancel(ui, gone.to_vec()),
            )
        });
        face = face.child(reveal(name.clone(), actions)).child(feed::fold(
            format!("{name}-fold"),
            open,
            fold,
        ));
        self.finish(face, name, first.chapter, ids, part == Part::Waiting, fold)
    }

    fn job(&self, line: &Line) -> El {
        let c = p();
        let Some(job) = self.of(line).next() else {
            return el();
        };
        let key = self.key_of(line).unwrap_or_default();
        let id = job.chapter;
        let (state, detail) = self.told(job);
        let compact = narrow();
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
            .h(job_height())
            .pl(inset)
            .pr(6.)
            .gap(if compact { 8. } else { 14. })
            .center_y()
            .border_sides([0., 0., 1., 0.], c.line)
            .fill(if chosen {
                c.accent_soft
            } else {
                Color::TRANSPARENT
            })
            .hover(c.hover)
            .hover_group()
            .child(row().size(26., 26.).center().child(glyph));
        let title = label(job.chapter_title.clone(), body(13., 520.), c.ink)
            .shrink()
            .min_w(0.)
            .truncate()
            .help_when_truncated(job.chapter_title.clone());
        let ink = if job.state == DownloadState::Failed {
            c.danger
        } else {
            c.ink3
        };
        let failed = job.state == DownloadState::Failed;
        let mut told = (!detail.is_empty()).then(|| {
            label(
                detail.clone(),
                if failed {
                    body(12.5, 480.)
                } else {
                    figures(13.5, 480.)
                },
                ink,
            )
            .truncate()
            .help_when_truncated(detail)
        });
        let mut progress = job
            .pages
            .filter(|pages| {
                *pages > 0 && matches!(job.state, DownloadState::Active | DownloadState::Paused)
            })
            .map(|pages| {
                let done = job.completed.min(pages);
                meter_with(
                    done as f32 / pages as f32,
                    3.,
                    if job.state == DownloadState::Paused {
                        c.ink3
                    } else {
                        c.accent
                    },
                )
                .role("progressbar")
                .label(job.chapter_title.clone())
                .range_value(f64::from(done), 0., f64::from(pages))
            });
        if compact {
            face = face.child(
                col()
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .gap(2.)
                    .child(title)
                    .children(told.take())
                    .children(progress.take()),
            );
        } else {
            face = face.child(title);
        }
        if job.upscale {
            face = face.child(
                el().help(t("downloads-enhance"))
                    .child(icon(&icons::SPARK, 13.).color(c.ink3)),
            );
        }
        if !compact {
            face = face.child(el().grow(1.).min_w(0.));
        }
        let actions = if frame().mobile {
            el()
        } else {
            self.job_actions(job, &key)
        };
        face = face
            .child(actions)
            .children(told.map(|text| text.shrink().max_w((room() - 2. * gutter(MAX)) * 0.46)))
            .children(progress.map(|bar| el().w(120.).child(bar)));
        self.finish(
            face,
            key,
            id,
            Rc::new(vec![id]),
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
    fn job_actions(&self, job: &Download, key: &str) -> El {
        let id = job.chapter;
        let mut actions = Vec::new();
        let act_on = |action: Control| {
            move |ui: &mut Ui, _: &mut Tx| control(ui, Target::Chapters(vec![id]), action)
        };
        match job.state {
            DownloadState::Queued | DownloadState::Active => {
                if job.state == DownloadState::Queued {
                    actions.push(if job.ready.is_some() {
                        tool(
                            format!("{key}-retry"),
                            &icons::REFRESH,
                            t("retry"),
                            act_on(Control::Resume),
                        )
                    } else {
                        tool(
                            format!("{key}-top"),
                            &icons::PRIORITY,
                            t("downloads-first"),
                            act_on(Control::Top),
                        )
                    });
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
            DownloadState::Done if crate::system::SHOWS_FOLDERS => {
                actions.push(tool(
                    format!("{key}-show"),
                    &icons::FOLDER,
                    t("show-in-folder"),
                    move |ui, _| reveal_chapter(ui, id),
                ));
            }
            DownloadState::Done => {}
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
        reveal(key, actions)
    }
    /// The state of a job in words, and the figures that go with it.
    fn told(&self, job: &Download) -> (&'static str, String) {
        let pages = job.pages.filter(|p| *p > 0);
        let count = |total: u32| {
            t_args(
                "of-total",
                &[
                    ("done", &number(job.completed.min(total).into())),
                    ("total", &number(total.into())),
                ],
            )
        };
        match job.state {
            DownloadState::Active => {
                let mut parts = Vec::new();
                if let Some(total) = pages {
                    parts.push(count(total));
                }
                if let Some(p) = self
                    .sums
                    .chapters
                    .iter()
                    .find(|p| p.chapter == job.chapter && p.bytes_per_second > 0)
                {
                    parts.push(rate(p.bytes_per_second));
                }
                if parts.is_empty() {
                    parts.push(t("download-active").into_owned());
                }
                ("download-active", parts.join(" · "))
            }
            DownloadState::Queued => {
                let text = match retry_notice(job, Timestamp::now()) {
                    Some(notice) => notice,
                    None => match pages {
                        Some(n) if job.completed > 0 => count(n),
                        Some(n) => t_args("pages-count", &[("count", &n.to_string())]),
                        None => t("download-queued").into_owned(),
                    },
                };
                ("download-queued", text)
            }
            DownloadState::Paused if job.error.as_deref() == Some("error-challenge") => {
                ("download-paused", why(job.error.as_deref()))
            }
            DownloadState::Paused => {
                let text = match pages.filter(|_| job.completed > 0) {
                    Some(total) => count(total),
                    None => t("download-paused").into_owned(),
                };
                ("download-paused", text)
            }
            DownloadState::Failed => ("download-failed", why(job.error.as_deref())),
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
        ids: Rc<Vec<ChapterId>>,
        movable: bool,
        press: impl Fn(&mut Ui, &mut Tx) + 'static,
    ) -> El {
        let c = p();
        let active = self.selection.is_active();
        let chosen = ids.iter().all(|id| self.selection.has(*id));
        if frame().mobile {
            let menu = ids.clone();
            face = face.checked(chosen).press(c.press).child(tool(
                format!("{key}-more"),
                &icons::MORE,
                t("more"),
                move |ui, _| {
                    screen(ui, |s, ui| {
                        ui.overlays().context_menu(0., 0., s.menu(&s.meant(&menu)));
                    });
                },
            ));
            if active {
                face = face.child(tick_mark(chosen.then_some(true)).absolute(4., 4.).inert());
            }
        } else {
            let ticked = ids.clone();
            face = face.child(
                tick(format!("{key}-tick"), t("select"), chosen, move |ui, _| {
                    screen(ui, |s, _| s.choose(&ticked, false, true))
                })
                .absolute(4., 4.)
                .focusable(false)
                .group_opacity(if active { 1. } else { 0. }, 1.),
            );
        }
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
                    screen(ui, |s, ui| {
                        s.landing = None;
                        if let Some(order) = lines::reorder(&s.order(), &carried.0, first) {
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
    fn jobs_for(&self, ids: &[ChapterId]) -> Vec<&Download> {
        if let [id] = ids {
            return self
                .jobs
                .iter()
                .find(|j| j.chapter == *id)
                .into_iter()
                .collect();
        }
        let ids: HashSet<_> = ids.iter().copied().collect();
        self.jobs
            .iter()
            .filter(|j| ids.contains(&j.chapter))
            .collect()
    }
    fn menu(&self, ids: &[ChapterId]) -> Vec<Item> {
        let jobs = self.jobs_for(ids);
        let mut items = Vec::new();
        if frame().mobile && !self.selection.is_active() {
            let selected = ids.to_vec();
            items.push(
                Item::new("jobs-select", t("select"), move |ui, _| {
                    screen(ui, |s, _| s.choose(&selected, false, true));
                })
                .glyph(&icons::SELECT),
            );
        }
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
            if crate::system::SHOWS_FOLDERS && one.state == DownloadState::Done {
                items.push(
                    Item::new("job-show", t("show-in-folder"), move |ui, _| {
                        reveal_chapter(ui, chapter)
                    })
                    .glyph(&icons::FOLDER),
                );
            }
            items.push(Item::rule());
        }
        let mut separate = false;
        for action in ACTIONS {
            let ids = action.targets(jobs.iter().copied());
            if ids.is_empty() {
                continue;
            }
            let item = Item::new(
                format!("jobs-{}", action.key),
                t(action.label),
                move |ui, _| action.run(ui, ids.clone()),
            )
            .glyph(action.glyph);
            if matches!(action.control, Control::Cancel | Control::ClearDone) {
                if separate {
                    items.push(Item::rule());
                    separate = false;
                }
            } else {
                separate = true;
            }
            items.push(if action.control == Control::Cancel {
                item.danger()
            } else {
                item
            });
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
        facts = facts.child(big(number(all.active.into()), "downloads-active"));
        if all.queued > 0 || all.paused == 0 {
            facts = facts.child(big(number(all.queued.into()), "downloads-waiting"));
        }
        if all.paused > 0 {
            facts = facts.child(big(number(all.paused.into()), "download-paused"));
        }
        let known = all.pages > 0 && all.unknown == 0;
        if known {
            let pages = t_args(
                "of-total",
                &[
                    ("done", &number(all.pages_done.into())),
                    ("total", &number(all.pages.into())),
                ],
            );
            facts = facts.child(big(pages, "pages"));
        } else if all.pages_done > 0 {
            facts = facts.child(big(number(all.pages_done.into()), "pages"));
        }
        if all.active > 0 && all.bytes_per_second > 0 {
            facts = facts.child(big(rate(all.bytes_per_second), "downloads-rate"));
        }
        if let Some(left) = all.seconds_left.filter(|_| all.active > 0) {
            facts = facts.child(big(duration(u64::from(left.max(1))), "downloads-left"));
        }
        col()
            .key("downloads-band")
            .w_full()
            .pb(18.)
            .gap(14.)
            .child(facts)
            .children(known.then(|| {
                meter_with(all.pages_done as f32 / all.pages as f32, 4., c.accent)
                    .role("progressbar")
                    .label(t("pages"))
                    .range_value(f64::from(all.pages_done), 0., f64::from(all.pages))
            }))
    }
    /// Why nothing starts, with the way to start anyway.
    fn hold(&self, ui: &Ui) -> Option<El> {
        let hold = self.sums.hold.filter(|_| self.sums.all.queued > 0)?;
        let (text, glyph): (Cow<'static, str>, _) = match hold {
            Hold::Offline => (t("downloads-offline"), &icons::CLOUD_OFF),
            Hold::Away => (t("downloads-away"), &icons::CLOCK),
            Hold::Schedule => (t("downloads-outside-hours"), &icons::CLOCK),
            Hold::Battery => (t("downloads-battery"), &icons::BATTERY),
            Hold::Metered => (t("downloads-metered"), &icons::GLOBE),
            Hold::Space => (t("notice-download-space"), &icons::WARNING),
            Hold::Folder => (t("error-download-place"), &icons::WARNING),
        };
        let action = match hold {
            Hold::Offline if ui.settings().network.offline => Some(
                button("hold-online", t("downloads-go-online"))
                    .on(|ui, _| ui.change(|s| s.network.offline = false)),
            ),
            Hold::Offline | Hold::Away => None,
            Hold::Folder => Some(button("hold-folder", t("choose-folder")).on(|ui, _| {
                screen(ui, |s, ui| s.show(ui, View::Space));
            })),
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
        if self.view == view {
            return;
        }
        self.view = view;
        self.selection.clear();
        match view {
            View::Space => self.space.load(ui, &self.ctx),
            View::Queue => self.stale = true,
        }
    }

    fn queue(&self, ui: &Ui, g: f32) -> El {
        if !self.loaded || self.failed.is_some() && self.busy {
            return col().w_full().px(g).child(skeleton());
        }
        if let Some(e) = &self.failed {
            return trouble(e, g, |ui, _| screen(ui, |s, ui| s.load(ui)));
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
            job_height(),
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
            if !matches!(&e.key, Key::Text(k) if k == " ") {
                return false;
            }
            let mut used = false;
            screen(ui, |s, _| {
                if let Some(i) = feed::focused(&s.keys(), tx) {
                    let ids: Vec<ChapterId> = s.of(&s.lines[i]).map(|j| j.chapter).collect();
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
        let n = self.selection.len();
        if frame().mobile {
            return selection_bar(
                n,
                |ui| screen(ui, |s, _| s.selection.clear()),
                |ui| screen(ui, |s, _| s.selection.all(s.jobs.iter().map(|j| j.chapter))),
                |ui, _| {
                    screen(ui, |s, ui| {
                        ui.overlays().context_menu(0., 0., s.menu(&s.chosen()))
                    });
                },
            );
        }
        let slim = room() < 1080. * frame().text;
        let selected = t_args("selected-count", &[("count", &n.to_string())]);
        let mut offered = [false; ACTIONS.len()];
        for job in self.jobs.iter().filter(|j| self.selection.has(j.chapter)) {
            for (show, action) in offered.iter_mut().zip(ACTIONS) {
                *show = *show || (action.applies)(job);
            }
        }
        let mut buttons = row().gap(2.).center_y();
        for (show, action) in offered.into_iter().zip(ACTIONS) {
            if !show {
                continue;
            }
            let key = format!("bulk-{}", action.key);
            let press = move |ui: &mut Ui, _: &mut Tx| {
                screen(ui, |s, ui| {
                    let ids = action.targets(s.jobs.iter().filter(|j| s.selection.has(j.chapter)));
                    // Removed jobs leave the selection on reload. Dismissing a
                    // confirmation must not lose the selection instead.
                    if !matches!(action.control, Control::Cancel | Control::ClearDone) {
                        s.selection.clear();
                    }
                    action.run(ui, ids);
                });
            };
            buttons = buttons.child(if slim {
                tool(key, action.glyph, t(action.label), press)
            } else {
                button(key, t(action.label))
                    .quiet()
                    .glyph(action.glyph)
                    .on(press)
            });
        }
        let slab = row()
            .key("bulk")
            .role("toolbar")
            .label(selected.clone())
            .max_w(room() - 24.)
            .min_h(48.)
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
                label(selected, body(13., 620.), c.ink)
                    .nowrap()
                    .px(6.)
                    .live_region(rune::LiveRegion::Polite),
            )
            .child(
                row()
                    .shrink()
                    .min_w(0.)
                    .scroll_x()
                    .scroll_x_wheel(true)
                    .child(buttons),
            );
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
        let queue = self.view == View::Queue && self.failed.is_none();
        if queue && left > 0 {
            sheet = sheet.count(left as usize);
        }
        let mut toolbar = Vec::with_capacity(2);
        toolbar.push(segmented(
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
        if queue && left > 0 {
            let paused = all.active + all.queued == 0;
            toolbar.push(if paused {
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
        sheet = if narrow() {
            sheet.bar(toolbar)
        } else {
            sheet.tools(toolbar)
        };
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
        if queue && self.selection.is_active() {
            body = body.child(self.bulk());
        }
        sheet.body = body;
        sheet.build()
    }
    fn event(&mut self, ui: &mut Ui, event: &Event) {
        match event {
            Event::Queue => {
                self.stale = true;
                self.space.stale = true;
            }
            Event::Download(d) if self.view == View::Queue && !self.stale => {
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
            Event::Task if self.view == View::Space => self.space.task_changed(ui),
            Event::Status | Event::Settings
                if self.view == View::Queue && ui.page().key == self.ctx.page =>
            {
                self.sum(ui)
            }
            _ => {}
        }
    }
    fn tick(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        if self.view == View::Space {
            self.space.tick(ui, &self.ctx);
            return false;
        }
        if self.stale && !self.busy && !self.looking {
            self.load(ui);
            return true;
        }
        if self.failed.is_some() {
            return false;
        }
        if self.sums.all.active > 0 {
            if self.looked.elapsed() >= EVERY {
                self.sum(ui);
            }
            tx.wake_after(EVERY);
        } else if let Some(until) = self.retry_until {
            tx.wake_after(EVERY);
            if self.looked.elapsed() >= EVERY {
                self.looked = Instant::now();
                if until <= Timestamp::now() {
                    self.retry_until = None;
                }
                return true;
            }
        }
        false
    }
    fn shown(&mut self, _: &mut Ui) {
        self.stale = true;
        self.space.stale = true;
    }
    fn takes_back(&self) -> bool {
        self.selection.is_active()
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        if e.key == Key::Escape && self.selection.is_active() {
            self.selection.clear();
            return true;
        }
        if self.view == View::Space
            || tx.text_focused()
            || self.failed.is_some()
            || self.jobs.is_empty()
        {
            return false;
        }
        match &e.key {
            Key::Command('a') => self.selection.all(self.jobs.iter().map(|j| j.chapter)),
            Key::Delete | Key::Up | Key::Down if e.key == Key::Delete || e.mods.alt => {
                let ids = if self.selection.is_active() {
                    self.chosen()
                } else if let Some(i) = feed::focused(&self.keys(), tx) {
                    self.of(&self.lines[i]).map(|j| j.chapter).collect()
                } else {
                    return false;
                };
                if e.key == Key::Delete {
                    let pending: Vec<_> = self
                        .jobs_for(&ids)
                        .into_iter()
                        .filter(|j| j.state != DownloadState::Done)
                        .map(|j| j.chapter)
                        .collect();
                    if pending.is_empty() {
                        control(ui, Target::Chapters(ids), Control::ClearDone)
                    } else {
                        cancel(ui, pending)
                    }
                } else if let Some(order) = lines::nudge(&self.order(), &ids, e.key == Key::Down) {
                    arrange(ui, order);
                }
            }
            _ if e.mods.cmd || e.mods.alt => return false,
            _ => return feed::step(&self.keys(), e, tx),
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
