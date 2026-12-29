//! The room saved chapters take, and what can be done about it: check them, make them
//! smaller, take them somewhere else, make files of them, let the read ones go.
use super::{DownloadsScreen, delete, feed, reveal_chapter, screen};
use crate::{
    Route, Ui,
    kit::{chart::Part, *},
    overlay::{Dialog, Question, dialog},
    screens::{Ctx, library::trouble},
    system,
};
use std::path::{Path, PathBuf};
use sumiya_core::{ChapterId, Error, MangaId, NoticeLevel, PageFormat};
use sumiya_downloads::{Export, SpaceUsage, Target, TitleSpace};
use sumiya_i18n::{Named, bytes, message, number, t, t_args};
use sumiya_services::{CacheKind, Damaged, Finished, SavedCheck, TaskKind};

/// Titles listed before one asks for all of them.
const FIRST: usize = 12;

#[derive(Default)]
pub struct Space {
    usage: Option<SpaceUsage>,
    /// Files and bytes kept from reading online.
    online: (u64, u64),
    finished: Finished,
    failed: Option<Error>,
    busy: bool,
    pub stale: bool,
    version: u64,
    changing: bool,
    all: bool,
    check: Option<SavedCheck>,
    place: Place,
}

impl Space {
    pub fn load(&mut self, ui: &mut Ui, ctx: &Ctx) {
        if self.busy {
            self.stale = true;
            return;
        }
        self.busy = true;
        self.changing = changing_space(ui);
        self.stale = false;
        let (app, page) = (ui.app.clone(), ctx.page);
        let work = async move {
            Ok((
                app.downloads().usage().await?,
                app.downloads().online_usage().await?,
                app.finished_saved().await?,
            ))
        };
        ui.work(
            &ctx.scope,
            work,
            move |ui, result: sumiya_core::Result<_>, _| {
                ui.with_page::<DownloadsScreen, _>(page, |s, _| {
                    let s = &mut s.space;
                    s.busy = false;
                    match result {
                        Ok((usage, online, finished)) => {
                            s.failed = None;
                            s.usage = Some(usage);
                            s.version += 1;
                            s.online = online;
                            s.finished = finished;
                        }
                        Err(e) => s.failed = Some(e),
                    }
                });
            },
        );
    }
    /// A progress notification redraws the bar. Only the end of a disk operation
    /// calls for another inventory (which also flushes reading progress).
    pub(super) fn task_changed(&mut self, ui: &Ui) {
        let changing = changing_space(ui);
        self.stale |= self.changing && !changing;
        self.changing = changing;
    }
    pub fn tick(&mut self, ui: &mut Ui, ctx: &Ctx) {
        if self.stale && !self.busy {
            self.load(ui, ctx);
        }
    }

    pub fn view(&self, ui: &Ui, width: f32, g: f32) -> El {
        if let Some(e) = &self.failed {
            if self.busy {
                return col().w_full().px(g).child(skeleton());
            }
            return trouble(e, g, |ui, _| {
                screen(ui, |s, ui| {
                    let ctx = s.ctx.clone();
                    s.space.load(ui, &ctx);
                });
            });
        }
        let Some(usage) = &self.usage else {
            return col().w_full().px(g).child(skeleton());
        };
        let wide = width >= 900.;
        let side = if wide {
            ((width - 48.) * 0.42).floor()
        } else {
            width
        };
        let main = if wide { width - 48. - side } else { width };
        let mut body = if wide {
            row().w_full().gap(48.).items_start()
        } else {
            col().w_full().gap(12.)
        };
        let right = col().w(side).child(self.care(ui));
        body = if usage.chapters == 0 {
            body.child(right.w(width.min(760.)))
        } else {
            let left = col()
                .w(main)
                .gap(12.)
                .child(self.titles(usage))
                .child(self.sources(usage));
            body.child(left).child(right)
        };
        scroller_at(
            "space-scroll",
            &self.place,
            col()
                .w_full()
                .px(g)
                .pb(56.)
                .gap(22.)
                .child(self.facts(usage))
                .child(body),
        )
    }
    fn facts(&self, usage: &SpaceUsage) -> El {
        let c = p();
        let big = |value: String, name: &str| {
            col()
                .gap(1.)
                .child(label(value, figures(25., 620.), c.ink).nowrap())
                .child(label(t(name), body(12., 450.), c.ink3).nowrap())
        };
        let mut facts = row()
            .w_full()
            .gaps(14., 44.)
            .flex_wrap()
            .child(big(bytes(usage.bytes), "space-used"));
        if let Some(free) = usage.free {
            facts = facts.child(big(bytes(free), "space-free"));
        }
        facts
            .child(big(number(usage.chapters.into()), "chapters"))
            .child(big(number(usage.titles.len() as f64), "space-titles"))
            .child(big(bytes(self.online.1), "space-online"))
    }
    fn titles(&self, usage: &SpaceUsage) -> El {
        fn title(ui: &Ui, i: usize) -> Option<&TitleSpace> {
            ui.screen::<DownloadsScreen>()?
                .space
                .usage
                .as_ref()?
                .titles
                .get(i)
        }

        let count = usage.titles.len();
        let shown = if self.all { count } else { count.min(FIRST) };
        // The inventory is sorted by size. Even a row built far down the list
        // compares with the largest, not the first one in the viewport.
        let most = usage.titles.first().map_or(0., |one| one.bytes as f64);
        let tall = (46. * frame().text).round();
        let wide = (tall * 0.7).round();
        let height = tall + dense(12., 9., 6.);
        let list = rows(
            shown,
            height,
            (self.version, shown, height.to_bits()),
            |ui, i| title(ui, i).map_or_else(String::new, |one| format!("space-{}", one.manga)),
            move |ui, i| {
                let Some(one) = title(ui, i) else {
                    return el();
                };
                let id = one.manga;
                let entry = Part {
                    key: format!("space-{id}"),
                    name: one.title.clone(),
                    value: bytes(one.bytes),
                    detail: t_args("chapters-count", &[("count", &one.chapters.to_string())]),
                    amount: one.bytes as f64,
                    lead: Some(cover(ui.covers.get(id, 0, wide), &one.title, wide, tall)),
                    press: Some(Box::new(move |ui, tx| menu(ui, tx, id))),
                };
                col()
                    .w_full()
                    .h(height)
                    .child(chart::part(entry, most, i == 0))
            },
        )
        .key("space-titles")
        .role("list")
        .label(t("space-by-title"));
        let mut block = col()
            .w_full()
            .gap(14.)
            .child(group(t("space-by-title")))
            .child(list);
        if count > FIRST {
            let label = if self.all {
                t("less")
            } else {
                t_args("space-show-all", &[("count", &count.to_string())]).into()
            };
            block = block.child(row().child(button("space-all", label).quiet().on(|ui, tx| {
                screen(ui, |s, _| {
                    s.space.all ^= true;
                    if !s.space.all {
                        tx.scroll_into_view("space-titles".to_owned());
                    }
                });
            })));
        }
        block
    }
    fn sources(&self, usage: &SpaceUsage) -> El {
        if usage.sources.len() < 2 {
            return el();
        }
        let list = usage
            .sources
            .iter()
            .take(FIRST)
            .map(|one| Part {
                key: format!("space-source-{}", one.source),
                name: one.name.clone(),
                value: bytes(one.bytes),
                detail: t_args("chapters-count", &[("count", &one.chapters.to_string())]),
                amount: one.bytes as f64,
                lead: None,
                press: None,
            })
            .collect();
        col()
            .w_full()
            .gap(14.)
            .child(group(t("space-by-source")))
            .child(chart::parts(
                "space-sources",
                t("space-by-source").into_owned(),
                list,
            ))
    }

    /// Checks, cleaning, moving, exporting.
    fn care(&self, ui: &Ui) -> El {
        let any = self.usage.as_ref().is_some_and(|u| u.chapters > 0);
        let mut block = col().w_full().child(group(t("space-care")));
        if any {
            block = block
                .child(self.verify(ui))
                .child(rule())
                .child(smaller(ui));
            let done = &self.finished;
            let mut note = if done.chapters.is_empty() {
                t("space-read-none").into_owned()
            } else {
                format!(
                    "{}, {}",
                    t_args(
                        "chapters-count",
                        &[("count", &done.chapters.len().to_string())]
                    ),
                    bytes(done.bytes)
                )
            };
            if done.kept > 0 {
                note = format!(
                    "{note}. {}",
                    t_args("space-read-kept", &[("count", &done.kept.to_string())])
                );
            }
            block = block.child(rule()).child(option(
                t("space-read"),
                note,
                button("space-delete-read", t("delete"))
                    .danger()
                    .disabled(done.chapters.is_empty())
                    .on(|ui, _| {
                        let done = ui
                            .screen::<DownloadsScreen>()
                            .map(|s| s.space.finished.clone())
                            .unwrap_or_default();
                        if !done.chapters.is_empty() {
                            delete(ui, done.chapters, done.bytes);
                        }
                    }),
            ));
        }
        block = block.child(rule()).child(option(
            t("space-online-title"),
            t_args("space-online-note", &[("size", &bytes(self.online.1))]),
            button("space-clear-online", t("cache-clear"))
                .disabled(self.online.1 == 0)
                .on(|ui, _| {
                    let app = ui.app.clone();
                    ui.act(
                        async move { app.clear_cache(CacheKind::Online).await },
                        |ui, freed, _| {
                            ui.overlays().toast(
                                NoticeLevel::Success,
                                t_args("cache-cleared", &[("size", &bytes(freed))]),
                            );
                            screen(ui, |s, _| s.space.stale = true);
                        },
                    );
                }),
        ));
        block = block.child(rule()).child(folder(ui));
        if any {
            block = block
                .child(rule())
                .child(match ui.app.task(TaskKind::Export) {
                    Some(task) => {
                        working_on("export", t("space-exporting"), task, TaskKind::Export)
                    }
                    None => option(
                        t("space-export"),
                        t("space-export-hint"),
                        button("space-export", t("export"))
                            .glyph(&icons::EXPORT)
                            .on(|ui, _| export(ui, vec![Target::All], None)),
                    ),
                });
            if let Some(task) = ui.app.task(TaskKind::Enhance) {
                block = block.child(rule()).child(working_on(
                    "enhance",
                    t("upscaling-preparing"),
                    task,
                    TaskKind::Enhance,
                ));
            }
        }
        block
    }
    fn verify(&self, ui: &Ui) -> El {
        let c = p();
        if let Some(task) = ui.app.task(TaskKind::Verify) {
            return working_on("verify", t("space-verifying"), task, TaskKind::Verify);
        }
        if let Some(task) = ui.app.task(TaskKind::Repair) {
            return working_on("repair", t("space-repairing"), task, TaskKind::Repair);
        }
        let start =
            button("space-verify", t("space-verify-start")).on(|ui, _| check(ui, Target::All));
        let Some(check) = &self.check else {
            return option(t("downloads-check"), t("space-verify-hint"), start);
        };
        let bad = check.damaged.len();
        let mut block = col().w_full().child(option(
            t("downloads-check"),
            t_args("downloads-check-done", &[("count", &bad.to_string())]),
            if bad == 0 {
                start
            } else {
                button("space-repair", t("space-repair"))
                    .primary()
                    .glyph(&icons::REFRESH)
                    .on(|ui, _| {
                        let list = ui
                            .screen::<DownloadsScreen>()
                            .and_then(|s| s.space.check.clone())
                            .map(|c| c.damaged)
                            .unwrap_or_default();
                        repair(ui, list);
                    })
            },
        ));
        for one in check.damaged.iter().take(8) {
            let missing = one.health.missing.len() + one.health.damaged.len();
            block = block.child(
                row()
                    .w_full()
                    .min_h((30. * frame().text).round())
                    .gap(10.)
                    .center_y()
                    .child(icon(&icons::WARNING, 14.).color(c.danger))
                    .child(
                        label(
                            format!("{} · {}", one.title, one.chapter_title),
                            body(12.5, 480.),
                            c.ink2,
                        )
                        .grow(1.)
                        .shrink()
                        .truncate(),
                    )
                    .child(
                        label(
                            t_args("pages-count", &[("count", &missing.to_string())]),
                            figures(13., 480.),
                            c.ink3,
                        )
                        .nowrap(),
                    ),
            );
        }
        if bad > 8 {
            block = block.child(label(
                t_args("space-more", &[("count", &(bad - 8).to_string())]),
                body(12.5, 450.),
                c.ink3,
            ));
        }
        block
    }
}

fn changing_space(ui: &Ui) -> bool {
    [
        TaskKind::Move,
        TaskKind::Repair,
        TaskKind::Compress,
        TaskKind::Export,
        TaskKind::Enhance,
    ]
    .into_iter()
    .any(|kind| ui.app.task(kind).is_some())
}

/// Long work: how far it is, and a way to stop it.
pub fn working_on(
    key: &str,
    title: Cow<'static, str>,
    task: sumiya_services::Task,
    kind: TaskKind,
) -> El {
    let c = p();
    let count = if task.total > 0 {
        t_args(
            "of-total",
            &[
                ("done", &number(task.done.into())),
                ("total", &number(task.total.into())),
            ],
        )
    } else {
        t("working").into_owned()
    };
    let block = col()
        .key(format!("task-{key}"))
        .w_full()
        .min_h(dense(56., 48., 40.))
        .justify_center()
        .py(8.)
        .gap(8.)
        .child(
            row()
                .w_full()
                .gap(10.)
                .center_y()
                .child(spinner(15., c.accent_ink))
                .child(
                    label(title.clone(), body(13.5, 560.), c.ink)
                        .truncate()
                        .shrink()
                        .help_when_truncated(title.clone()),
                )
                .child(el().grow(1.))
                .child(label(count, figures(13.5, 500.), c.ink2).nowrap())
                .child(tool(
                    format!("{key}-stop"),
                    &icons::CLOSE,
                    t("stop"),
                    move |ui, _| ui.app.stop_task(kind),
                )),
        );
    if task.total == 0 {
        block
    } else {
        block.child(
            meter(task.fraction())
                .role("progressbar")
                .label(title)
                .range_value(f64::from(task.done), 0., f64::from(task.total)),
        )
    }
}

fn check(ui: &mut Ui, target: Target) {
    let title = match &target {
        Target::Title(id) => Some(*id),
        _ => None,
    };
    let page = ui.page().key;
    let app = ui.app.clone();
    ui.act(
        async move { app.check_saved(target).await },
        move |ui, check, _| {
            let bad = check.damaged.len();
            let level = if bad == 0 {
                NoticeLevel::Success
            } else {
                NoticeLevel::Warning
            };
            ui.overlays().toast(
                level,
                t_args("downloads-check-done", &[("count", &bad.to_string())]),
            );
            ui.with_page::<DownloadsScreen, _>(page, |s, _| {
                if let (Some(id), Some(all)) = (title, &mut s.space.check) {
                    all.damaged.retain(|d| d.manga != id);
                    all.damaged.extend(check.damaged);
                } else {
                    s.space.check = Some(check);
                }
            });
        },
    );
}
fn repair(ui: &mut Ui, list: Vec<Damaged>) {
    let page = ui.page().key;
    let app = ui.app.clone();
    ui.act(
        async move { app.repair_saved(list).await },
        move |ui, (whole, failed), _| {
            if whole > 0 {
                ui.overlays().toast(
                    NoticeLevel::Success,
                    t_args("space-repaired", &[("count", &whole.to_string())]),
                );
            }
            if let Some((_, e)) = failed.first() {
                let text = format!(
                    "{} {}",
                    t_args(
                        "space-repair-failed",
                        &[("count", &failed.len().to_string())]
                    ),
                    sumiya_i18n::error(e)
                );
                ui.overlays().toast(NoticeLevel::Error, text);
            }
            ui.with_page::<DownloadsScreen, _>(page, |s, _| {
                if let Some(check) = &mut s.space.check {
                    check.damaged = failed.into_iter().map(|(one, _)| one).collect();
                }
            });
        },
    );
}

/// The format and the quality new downloads get, for a sentence. None if they stay as they come.
fn chosen(ui: &Ui) -> Option<[(&'static str, String); 2]> {
    let d = &ui.settings().downloads;
    (d.format != PageFormat::Original).then(|| {
        [
            ("format", d.format.name().into_owned()),
            ("quality", number(d.quality().into())),
        ]
    })
}
fn smaller(ui: &Ui) -> El {
    if let Some(task) = ui.app.task(TaskKind::Compress) {
        return working_on("compress", t("space-compressing"), task, TaskKind::Compress);
    }
    match chosen(ui) {
        Some(args) => option(
            t("space-compress"),
            t_args(
                "space-compress-hint",
                &args.each_ref().map(|(k, v)| (*k, v.as_str())),
            ),
            button("space-compress", t("space-compress-start"))
                .on(|ui, _| compress(ui, Target::All)),
        ),
        None => option(
            t("space-compress"),
            t("space-compress-choose"),
            button("space-compress-choose", t("nav-settings"))
                .quiet()
                .on(|ui, _| ui.go(Route::Settings(Some("downloads")))),
        ),
    }
}
/// The pages that came from the site go away, so it asks first.
fn compress(ui: &mut Ui, target: Target) {
    let Some(args) = chosen(ui) else { return };
    ui.confirm(Question::new(
        t("dialog-compress"),
        t_args(
            "dialog-compress-body",
            &args.each_ref().map(|(k, v)| (*k, v.as_str())),
        ),
        t("space-compress-start"),
        move |ui, _| {
            let app = ui.app.clone();
            ui.act(
                async move { app.compress_saved(target).await },
                |ui, done, _| {
                    let text = t_args(
                        "space-compressed",
                        &[
                            ("count", &done.chapters.to_string()),
                            ("size", &bytes(done.freed)),
                        ],
                    );
                    match done.failed.first() {
                        None => ui.overlays().toast(NoticeLevel::Success, text),
                        Some((_, e)) => {
                            let more = t_args(
                                "space-move-failed",
                                &[("count", &done.failed.len().to_string())],
                            );
                            let text = format!("{text}. {more} {}", sumiya_i18n::error(e));
                            ui.overlays().toast(NoticeLevel::Error, text);
                        }
                    }
                    screen(ui, |s, _| s.space.stale = true);
                },
            );
        },
    ));
}

/// What can be done with the saved chapters of one title.
fn menu(ui: &mut Ui, tx: &mut Tx, id: MangaId) {
    use crate::overlay::Item;
    let with = move |run: fn(&mut Ui, MangaId)| move |ui: &mut Ui, _: &mut Tx| run(ui, id);
    let mut items = vec![
        Item::new("space-open", t("title-open"), move |ui, tx| {
            feed::open(ui, tx, Route::Manga(id))
        })
        .glyph(&icons::LIBRARY),
    ];
    if system::SHOWS_FOLDERS {
        items.push(
            Item::new(
                "space-show",
                t("show-in-folder"),
                with(|ui, id| {
                    let app = ui.app.clone();
                    ui.act(async move { app.saved_of(id).await }, |ui, list, _| {
                        if let Some(first) = list.first() {
                            reveal_chapter(ui, *first);
                        }
                    });
                }),
            )
            .glyph(&icons::FOLDER),
        );
    }
    items.extend([
        Item::rule(),
        Item::new(
            "space-check",
            t("downloads-check"),
            with(|ui, id| check(ui, Target::Title(id))),
        )
        .glyph(&icons::CHECK_ALL),
    ]);
    if chosen(ui).is_some() {
        items.push(Item::new(
            "space-compress-title",
            t("space-compress-start"),
            with(|ui, id| compress(ui, Target::Title(id))),
        ));
    }
    items.extend([
        Item::new(
            "space-cbz",
            t("chapter-export"),
            with(|ui, id| {
                let name = ui
                    .screen::<DownloadsScreen>()
                    .and_then(|s| {
                        s.space
                            .usage
                            .as_ref()?
                            .titles
                            .iter()
                            .find(|x| x.manga == id)
                    })
                    .map(|x| x.title.clone());
                export(ui, vec![Target::Title(id)], name);
            }),
        )
        .glyph(&icons::EXPORT),
        Item::rule(),
        Item::new(
            "space-delete",
            t("chapter-download-delete"),
            with(|ui, id| {
                let size = ui
                    .screen::<DownloadsScreen>()
                    .and_then(|s| {
                        s.space
                            .usage
                            .as_ref()?
                            .titles
                            .iter()
                            .find(|x| x.manga == id)
                    })
                    .map_or(0, |x| x.bytes);
                let app = ui.app.clone();
                ui.act(async move { app.saved_of(id).await }, move |ui, list, _| {
                    if !list.is_empty() {
                        delete(ui, list, size);
                    }
                });
            }),
        )
        .glyph(&icons::TRASH)
        .danger(),
    ]);
    let at = tx.press_point().map(|e| (e.x, e.y));
    match at {
        Some((x, y)) => ui.overlays().context_menu(x, y, items),
        // From the keyboard: under the line.
        None => crate::overlay::under(tx, &format!("space-{id}"), items),
    }
}

// ── The folder of the downloads ──────────────────────────────────────────────────────
/// Where new chapters go, and a way to change it. The settings show the same.
pub fn folder(ui: &Ui) -> El {
    if let Some(task) = ui.app.task(TaskKind::Move) {
        return working_on("move", t("space-moving"), task, TaskKind::Move);
    }
    let own = ui.settings().downloads.folder.clone();
    let shown = crate::files::destination(own.as_deref(), ui.app.paths().chapters());
    let controls = if frame().mobile {
        row().w_full()
    } else {
        row()
    };
    let mut buttons = controls.gaps(6., 6.).center_y().flex_wrap().child(
        button("downloads-folder", t("choose-folder"))
            .glyph(&icons::FOLDER)
            .on(choose_folder),
    );
    if own.is_some() {
        buttons = buttons.child(
            button("downloads-folder-reset", t("downloads-folder-profile"))
                .quiet()
                .on(|ui, _| set_folder(ui, None)),
        );
    }
    if system::SHOWS_FOLDERS {
        let open = own.unwrap_or_else(|| ui.app.paths().chapters());
        buttons = buttons.child(tool(
            "downloads-folder-open",
            &icons::OPEN,
            t("open-folder"),
            move |ui, tx| open_folder(ui, tx, &open),
        ));
    } else {
        buttons = buttons.child(
            button("downloads-folder-move", t("downloads-move-here"))
                .quiet()
                .on(|ui, _| offer_move(ui, None)),
        );
    }
    option(t("set-downloads-folder"), shown, buttons)
}
pub fn open_folder(ui: &mut Ui, tx: &mut Tx, path: &Path) {
    // Nothing was saved yet, so nobody made the folder.
    if tx.open_path(path).is_err() {
        let text = message(
            "error-file-missing",
            &[("path", path.display().to_string())],
        );
        ui.overlays().toast(NoticeLevel::Error, text);
    }
}
fn choose_folder(ui: &mut Ui, tx: &mut Tx) {
    crate::files::writable(ui, tx, "set-downloads-folder", |ui, path, _| {
        set_folder(ui, Some(path))
    });
}
fn set_folder(ui: &mut Ui, path: Option<PathBuf>) {
    let previous = ui.settings().downloads.folder.clone();
    if previous != path {
        ui.change(move |s| s.downloads.folder = path);
    } else if system::SHOWS_FOLDERS {
        return;
    } else {
        ui.app.downloads().nudge();
    }
    offer_move(ui, previous);
}
fn offer_move(ui: &mut Ui, previous: Option<PathBuf>) {
    let app = ui.app.clone();
    ui.act(
        async move { app.downloads().remaining_move().await },
        move |ui, (chapters, size), _| {
            if chapters == 0 {
                if !system::SHOWS_FOLDERS {
                    ui.overlays()
                        .toast(NoticeLevel::Info, t("downloads-none-to-move").into_owned());
                }
                return;
            }
            ui.confirm(Question::new(
                t("dialog-move-downloads"),
                t_args(
                    "dialog-move-downloads-body",
                    &[("count", &chapters.to_string()), ("size", &bytes(size))],
                ),
                t("dialog-move-downloads-yes"),
                move |ui, _| {
                    let app = ui.app.clone();
                    ui.act(
                        async move { app.move_saved(previous).await },
                        |ui, report, _| {
                            let text =
                                t_args("space-moved", &[("count", &report.moved.to_string())]);
                            match report.failed.first() {
                                None => ui.overlays().toast(NoticeLevel::Success, text),
                                Some((_, e)) => {
                                    let more = t_args(
                                        "space-move-failed",
                                        &[("count", &report.failed.len().to_string())],
                                    );
                                    let text = format!("{text}. {more} {}", sumiya_i18n::error(e));
                                    ui.overlays().toast(NoticeLevel::Error, text);
                                }
                            }
                            screen(ui, |s, _| s.space.stale = true);
                        },
                    );
                },
            ));
        },
    );
}

/// Make the pages of these saved chapters better now, for later.
pub fn prepare(ui: &mut Ui, chapters: Vec<ChapterId>) {
    ui.overlays()
        .toast(NoticeLevel::Info, t("upscaling-preparing-hint"));
    let app = ui.app.clone();
    ui.act(
        async move { app.prepare_chapters(chapters).await },
        |ui, pages, _| {
            ui.overlays().toast(
                NoticeLevel::Success,
                t_args("upscaling-prepared", &[("count", &pages.to_string())]),
            );
        },
    );
}

// ── Export ───────────────────────────────────────────────────────────────────────────
struct Exporting {
    targets: Vec<Target>,
    /// The title they belong to, when it is only one.
    name: Option<String>,
    folder: Option<PathBuf>,
    per_volume: bool,
    /// Pages made better on the graphics card, instead of the ones that were saved.
    enhanced: bool,
}
pub fn export(ui: &mut Ui, targets: Vec<Target>, name: Option<String>) {
    ui.overlays().show(Exporting {
        targets,
        name,
        folder: None,
        per_volume: false,
        enhanced: false,
    });
}
impl Dialog for Exporting {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let title = match &self.name {
            Some(name) => t_args("export-title-of", &[("title", name)]).into(),
            None => t("space-export"),
        };
        let mut content = col().w_full();
        if system::SHOWS_FOLDERS {
            let place = match &self.folder {
                Some(path) => path.display().to_string(),
                None => t("export-no-folder").into_owned(),
            };
            content = content
                .child(option(
                    t("export-where"),
                    place,
                    button("export-folder", t("choose-folder"))
                        .glyph(&icons::FOLDER)
                        .on(|ui, tx| {
                            let options = crate::files::options("export-where");
                            system::ask_save_folder(ui, tx, options, |ui, path, _| {
                                if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                                    d.folder = Some(path);
                                }
                            });
                        }),
                ))
                .child(rule());
        }
        dialog(
            "export",
            title,
            520.,
            content
                .child(option(
                    t("export-per-volume"),
                    t("export-per-volume-hint"),
                    switch(
                        "export-per-volume",
                        t("export-per-volume"),
                        self.per_volume,
                        |ui, on| {
                            if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                                d.per_volume = on;
                            }
                        },
                    ),
                ))
                .children(ui.app.can_enhance().then(|| {
                    option(
                        t("export-enhanced"),
                        t("export-enhanced-hint"),
                        switch(
                            "export-enhanced",
                            t("export-enhanced"),
                            self.enhanced,
                            |ui, on| {
                                if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                                    d.enhanced = on;
                                }
                            },
                        ),
                    )
                }))
                .child(
                    label(
                        t("export-note"),
                        body(12.5, 450.).lh((18. * frame().text).round()),
                        c.ink3,
                    )
                    .w_full()
                    .wrap()
                    .pt(10.),
                ),
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                button("export-go", t("export"))
                    .primary()
                    .glyph(&icons::EXPORT)
                    .disabled(system::SHOWS_FOLDERS && self.folder.is_none())
                    .on(write_export),
            ],
        )
    }
}
fn write_export(ui: &mut Ui, tx: &mut Tx) {
    let Some(d) = ui.overlays().dialog_mut::<Exporting>() else {
        return;
    };
    let folder = d.folder.take();
    let targets = std::mem::take(&mut d.targets);
    let (per_volume, enhanced) = (d.per_volume, d.enhanced);
    ui.overlays().close_dialog();
    let write = move |ui: &mut Ui, folder: PathBuf, _: &mut Tx| {
        let app = ui.app.clone();
        let job = Export {
            targets,
            folder: folder.clone(),
            per_volume,
            pages: enhanced.then(|| app.enhanced_pages()),
        };
        ui.act(
            async move { app.export_saved(job).await },
            move |ui, report, _| {
                if let Some((_, e)) = report.failed.first() {
                    let more = t_args(
                        "export-failed",
                        &[("count", &report.failed.len().to_string())],
                    );
                    ui.overlays().toast(
                        NoticeLevel::Error,
                        format!("{more} {}", sumiya_i18n::error(e)),
                    );
                }
                let text = t_args("export-done", &[("count", &report.files.len().to_string())]);
                if !report.files.is_empty() {
                    system::saved(ui, folder, |ui, folder| system::written(ui, text, folder));
                } else if report.failed.is_empty() {
                    ui.overlays().toast(NoticeLevel::Info, text);
                }
            },
        );
    };
    match folder {
        Some(folder) => write(ui, folder, tx),
        None => system::ask_save_folder(ui, tx, crate::files::options("export-where"), write),
    }
}

#[cfg(test)]
#[path = "../../../../files/tests/common/mod.rs"]
mod documents;

#[test]
fn unavailable_downloads_are_forgotten_only_after_confirmation() {
    use crate::screens::testing::until;

    crate::test_window(Route::Downloads, |window| {
        let drive = documents::provide();
        drive.lock().unwrap().absent = true;
        let app = window.state.app.clone();
        let db = app.database();
        db.write(|tx| {
            tx.execute_batch(
                "INSERT INTO manga(id,package,source,url,title) VALUES(1,'source',1,'/a','A');
                 INSERT INTO chapter(id,manga,url,position,title,offline,location,pages,progress)
                 VALUES(1,1,'/a/1',1,'One',1,'/documents/b8ec/Drive/book.cbz',5,2);",
            )?;
            Ok(())
        })
        .unwrap();
        let saved = || {
            db.read(|db| {
                Ok(db.query_row(
                    "SELECT offline,progress FROM chapter WHERE id=1",
                    [],
                    |row| Ok((row.get::<_, bool>(0)?, row.get::<_, i64>(1)?)),
                )?)
            })
            .unwrap()
        };
        window.frame(0.);
        for answer in ["dismiss", "confirm"] {
            window.update(|ui, _| delete(ui, vec![ChapterId(1)], 500));
            until(window, "delete confirmation", |w| {
                w.find("confirm").is_some()
            });
            window.click("confirm");
            until(window, "forget confirmation", |w| {
                w.find("confirm").is_some()
                    && w.state
                        .overlays()
                        .dialog_mut::<Question>()
                        .is_some_and(|q| q.yes == t("dialog-forget-downloads-yes"))
            });
            assert_eq!(saved(), (true, 2));
            window.click(answer);
        }
        until(window, "download forgotten", |_| !saved().0);
        assert_eq!(saved(), (false, 2));
    });
}
