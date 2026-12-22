//! Backups, synchronisation between computers, and the profiles on this one.
use super::{SettingsScreen, heading, line, screen};
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, Question, dialog},
    screens::Ctx,
};
use rune::TextEdit;
use std::path::PathBuf;
use sumiya_core::{NoticeLevel, Result};
use sumiya_i18n::{bytes, date_time, number, relative, t, t_args};
use sumiya_services::{
    AutomaticBackup, BackupContents, BackupOptions, Choice, LogEntry, MihonContents, Profile, Rule,
    SyncStatus, TaskKind,
};

pub struct Data {
    automatic: AutomaticBackup,
    copies: Vec<PathBuf>,
    sync: Option<SyncStatus>,
    log: Vec<LogEntry>,
    syncing: bool,
    target: TextEdit,
    user: TextEdit,
    password: TextEdit,
    words: TextEdit,
    profiles: Option<(Vec<Profile>, Profile)>,
}
impl Default for Data {
    fn default() -> Self {
        let empty = || TextEdit::new("");
        Self {
            automatic: AutomaticBackup::default(),
            copies: Vec::new(),
            sync: None,
            log: Vec::new(),
            syncing: false,
            target: empty(),
            user: empty(),
            password: empty(),
            words: empty(),
            profiles: None,
        }
    }
}
/// An address, rather than a folder.
fn is_address(target: &str) -> bool {
    let lower = target.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

impl Data {
    pub fn load(&mut self, ui: &Ui, ctx: &Ctx) {
        if self.target.text.is_empty() {
            let saved = ui.settings().backup.sync_target.clone().unwrap_or_default();
            self.target = TextEdit::new(&saved);
        }
        let (app, page) = (ui.app.clone(), ctx.page);
        let work = async move {
            let ctl = sumiya_core::Ctl::new(sumiya_core::Priority::Visible);
            Ok((
                app.backups().automatic_state().await?,
                app.backups().automatic(&ctl).await?,
                app.sync().status().await?,
                app.sync().log().await?,
                app.profiles().await?,
            ))
        };
        ui.work(&ctx.scope, work, move |ui, result: Result<_>, _| {
            ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                Ok((automatic, copies, sync, log, profiles)) => {
                    let d = &mut s.data;
                    (d.automatic, d.copies, d.log) = (automatic, copies, log);
                    (d.sync, d.profiles) = (Some(sync), Some(profiles));
                }
                Err(e) => ui.report(&e),
            });
        });
    }
    pub fn event(&mut self, ui: &Ui, ctx: &Ctx) {
        if self.sync.is_some() {
            self.load(ui, ctx);
        }
    }
}
fn reload(ui: &mut Ui) {
    screen(ui, |s, ui| {
        let ctx = s.ctx.clone();
        s.data.load(ui, &ctx);
    });
}
fn done(ui: &mut Ui, text: String) {
    ui.overlays().toast(NoticeLevel::Success, text);
    reload(ui);
}

// ── Backups ──────────────────────────────────────────────────────────────────────────
fn create(ui: &mut Ui, tx: &mut Tx) {
    let mut options = crate::files::options("backup-create");
    options.file_name = Some(ui.app.backups().suggest_name());
    tx.save_file(options, |ui: &mut Ui, answer, _| {
        let Ok(Some(path)) = answer else { return };
        let app = ui.app.clone();
        let what = BackupOptions {
            covers: true,
            ..BackupOptions::default()
        };
        ui.act(
            async move { app.make_backup(path, what).await },
            |ui, made, _| {
                done(
                    ui,
                    format!("{}, {}", t("backup-created"), bytes(made.bytes)),
                );
            },
        );
    });
}
fn open(ui: &mut Ui, tx: &mut Tx) {
    let mut options = crate::files::options("backup-restore");
    options.directory = Some(ui.app.backups().folder());
    tx.open_file(options, |ui: &mut Ui, answer, _| {
        let Ok(Some(path)) = answer else { return };
        look(ui, path);
    });
}
fn look(ui: &mut Ui, path: PathBuf) {
    let app = ui.app.clone();
    ui.act(
        async move { app.look_at_backup(path).await },
        |ui, contents, _| {
            ui.overlays().show(Restore {
                contents,
                rule: Rule::Combine,
            });
        },
    );
}
struct Restore {
    contents: BackupContents,
    rule: Rule,
}
impl Dialog for Restore {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let b = &self.contents;
        let fact = |name: &str, value: String| {
            row()
                .w_full()
                .py(5.)
                .gap(12.)
                .child(label(t(name), body(13., 450.), c.ink2).grow(1.))
                .child(label(value, figures(14., 560.), c.ink).nowrap())
        };
        let replace = self.rule == Rule::Replace;
        dialog(
            "backup-contents",
            t("backup-contents"),
            500.,
            col()
                .w_full()
                .gap(2.)
                .child(fact("backup-made", date_time(b.created)))
                .child(fact("backup-titles", number(b.titles.into())))
                .child(fact("backup-read", number(b.read_chapters.into())))
                .child(fact("backup-extensions", number(b.extensions.len() as f64)))
                .child(el().h(10.))
                .child(segmented(
                    "backup-rule",
                    &[t("backup-merge"), t("backup-replace")],
                    Some(usize::from(replace)),
                    210.,
                    |ui: &mut Ui, i| {
                        if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                            d.rule = if i == 1 { Rule::Replace } else { Rule::Combine };
                        }
                    },
                ))
                .child(
                    label(
                        t(if replace {
                            "backup-replace-hint"
                        } else {
                            "backup-merge-hint"
                        }),
                        body(12.5, 450.).lh(18.),
                        c.ink3,
                    )
                    .w_full()
                    .wrap()
                    .pt(6.),
                ),
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                button("backup-restore-go", t("restore"))
                    .primary()
                    .on(|ui, _| {
                        let Some((path, rule)) = ui
                            .overlays()
                            .dialog::<Self>()
                            .map(|d| (d.contents.path.clone(), d.rule))
                        else {
                            return;
                        };
                        ui.overlays().close_dialog();
                        let app = ui.app.clone();
                        let choice = Choice {
                            rule,
                            ..Choice::default()
                        };
                        ui.act(
                            async move { app.restore(path, choice).await },
                            |ui, r, _| {
                                restored(ui, r.titles_added + r.titles_changed, r.without_source);
                            },
                        );
                    }),
            ],
        )
    }
}
fn restored(ui: &mut Ui, titles: u32, without: u32) {
    let mut text = t_args("backup-restored", &[("count", &titles.to_string())]);
    if without > 0 {
        text = format!(
            "{text}. {}",
            t_args("backup-without-source", &[("count", &without.to_string())])
        );
    }
    done(ui, text);
}

pub fn backups(s: &SettingsScreen, ui: &Ui) -> El {
    let c = p();
    let d = &s.data;
    let task = ui.app.task(TaskKind::Backup);
    let last = match (&d.automatic.last, &d.automatic.error) {
        (_, Some(e)) => t(e.lines().next().unwrap_or("error-internal")).into_owned(),
        (Some(at), None) => t_args("backup-last", &[("date", &relative(*at))]),
        (None, None) => t("backup-none").into_owned(),
    };
    let bad = d.automatic.error.is_some();
    let mut block = col().w_full().child(
        row()
            .w_full()
            .py(16.)
            .gaps(10., 14.)
            .center_y()
            .flex_wrap()
            .border_sides([0., 0., 1., 0.], c.line)
            .child(
                icon(
                    if bad {
                        &icons::WARNING
                    } else {
                        &icons::RESTORE
                    },
                    22.,
                )
                .color(if bad { c.danger } else { c.ink2 }),
            )
            .child(
                label(last, body(13.5, 540.), if bad { c.danger } else { c.ink })
                    .grow(1.)
                    .shrink()
                    .min_w(180.)
                    .wrap(),
            )
            .child(button("backup-open", t("backup-restore")).quiet().on(open))
            .child(
                button("backup-create", t("backup-create"))
                    .primary()
                    .busy(task.is_some())
                    .on(create),
            ),
    );
    if let Some(task) = task.filter(|x| x.total > 0) {
        block = block.child(el().w_full().py(10.).child(meter(task.fraction())));
    }
    for path in d.copies.iter().take(5) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let pick = path.clone();
        block = block.child(
            row()
                .key(format!("copy-{name}"))
                .w_full()
                .py(5.)
                .gap(12.)
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line)
                .child(
                    label(name.clone(), body(12.5, 480.), c.ink2)
                        .grow(1.)
                        .shrink()
                        .min_w(0.)
                        .truncate(),
                )
                .child(
                    button(format!("copy-{name}-restore"), t("restore"))
                        .quiet()
                        .on(move |ui, _| look(ui, pick.clone())),
                ),
        );
    }
    block
}
/// Where automatic copies go.
pub fn backup_folder(ui: &Ui) -> El {
    let folder = ui.app.backups().folder();
    let own = ui.settings().backup.folder.is_some();
    line(
        "backup.folder",
        t("set-backup-folder"),
        folder.display().to_string().into(),
        &[],
        own.then(|| -> crate::kit::chart::Press {
            Box::new(|ui, _| ui.change(|s| s.backup.folder = None))
        }),
        button("backup-folder", t("choose-folder"))
            .glyph(&icons::FOLDER)
            .on(|_, tx| {
                tx.open_folder(
                    crate::files::options("set-backup-folder"),
                    |ui: &mut Ui, answer, _| {
                        if let Ok(Some(path)) = answer {
                            ui.change(|s| s.backup.folder = Some(path));
                            reload(ui);
                        }
                    },
                );
            }),
    )
}

struct Mihon {
    path: PathBuf,
    contents: MihonContents,
}
impl Dialog for Mihon {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let m = &self.contents;
        let missing: Vec<&str> = m
            .sources
            .iter()
            .filter(|x| !x.installed)
            .map(|x| x.name.as_str())
            .collect();
        let known = m.titles.iter().filter(|x| x.known).count();
        let fact = |name: &str, value: usize| {
            row()
                .w_full()
                .py(5.)
                .gap(12.)
                .child(label(t(name), body(13., 450.), c.ink2).grow(1.))
                .child(label(number(value as f64), figures(14., 560.), c.ink).nowrap())
        };
        let mut content = col()
            .w_full()
            .gap(2.)
            .child(fact("backup-titles", m.titles.len()))
            .child(fact("backup-known", known))
            .child(fact("backup-chapters", m.chapters as usize))
            .child(fact("nav-collections", m.categories.len()));
        if !missing.is_empty() {
            content = content.child(
                label(
                    format!(
                        "{}: {}",
                        t_args(
                            "backup-missing-sources",
                            &[("count", &missing.len().to_string())]
                        ),
                        missing
                            .iter()
                            .take(12)
                            .copied()
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    body(12.5, 450.).lh(18.),
                    c.ink3,
                )
                .w_full()
                .wrap()
                .pt(8.),
            );
        }
        dialog(
            "mihon-contents",
            t("backup-mihon-import"),
            500.,
            content,
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                button("mihon-go", t("backup-merge")).primary().on(|ui, _| {
                    let Some(path) = ui.overlays().dialog::<Self>().map(|d| d.path.clone()) else {
                        return;
                    };
                    ui.overlays().close_dialog();
                    let app = ui.app.clone();
                    ui.act(async move { app.import_mihon(path).await }, |ui, r, _| {
                        restored(ui, r.titles_added + r.titles_changed, r.without_source);
                    });
                }),
            ],
        )
    }
}
pub fn mihon(ui: &Ui) -> El {
    let busy = ui.app.task(TaskKind::Backup).is_some();
    line(
        "backup-mihon",
        "Mihon".into(),
        t("backup-mihon-hint"),
        &[],
        None,
        row()
            .gaps(6., 8.)
            .flex_wrap()
            .justify_end()
            .child(
                button("mihon-export", t("backup-mihon-export"))
                    .quiet()
                    .busy(busy)
                    .on(|_, tx| {
                        let mut options = crate::files::options("backup-mihon-export");
                        options.file_name = Some("sumiya.tachibk".into());
                        tx.save_file(options, |ui: &mut Ui, answer, _| {
                            let Ok(Some(path)) = answer else { return };
                            let app = ui.app.clone();
                            ui.act(
                                async move { app.export_mihon(path).await },
                                |ui, made, _| {
                                    done(
                                        ui,
                                        t_args(
                                            "backup-exported",
                                            &[("count", &made.titles.to_string())],
                                        ),
                                    );
                                },
                            );
                        });
                    }),
            )
            .child(
                button("mihon-import", t("backup-mihon-import"))
                    .busy(busy)
                    .on(|_, tx| {
                        let options = crate::files::options("backup-mihon-import")
                            .filter("Mihon", &["tachibk", "gz", "proto"]);
                        tx.open_file(options, |ui: &mut Ui, answer, _| {
                            let Ok(Some(path)) = answer else { return };
                            let app = ui.app.clone();
                            let file = path.clone();
                            ui.act(
                                async move { app.look_at_mihon(file).await },
                                move |ui, contents, _| {
                                    ui.overlays().show(Mihon { path, contents });
                                },
                            );
                        });
                    }),
            ),
    )
}

// ── Synchronisation ──────────────────────────────────────────────────────────────────
fn typed(ui: &mut Ui, pick: fn(&mut Data) -> &mut TextEdit) -> Option<&mut TextEdit> {
    ui.edit::<SettingsScreen>(|s| pick(&mut s.data))
}
fn entry(
    key: &'static str,
    hint: Cow<'static, str>,
    edit: &TextEdit,
    pick: fn(&mut Data) -> &mut TextEdit,
    secret: bool,
) -> El {
    let f = Field {
        key,
        glyph: None,
        hint,
        edit,
    };
    let made = if secret {
        secret_field(f, move |ui| typed(ui, pick), |_, _| {}, |ui, _| keep(ui))
    } else {
        field(f, move |ui| typed(ui, pick), |_, _| {}, |ui, _| keep(ui))
    };
    row().w(300.).child(made)
}
/// Save where to meet and how to get in, then try it.
fn keep(ui: &mut Ui) {
    let Some((target, user, password, words)) = ui.screen::<SettingsScreen>().map(|s| {
        let d = &s.data;
        (
            d.target.text.trim().to_owned(),
            d.user.text.trim().to_owned(),
            d.password.text.clone(),
            d.words.text.clone(),
        )
    }) else {
        return;
    };
    ui.change(|s| s.backup.sync_target = (!target.is_empty()).then_some(target.clone()));
    if target.is_empty() {
        return;
    }
    let app = ui.app.clone();
    let work = async move {
        if is_address(&target) && !(user.is_empty() && password.is_empty()) {
            app.sync().set_login(Some((user, password))).await?;
        }
        if !words.is_empty() {
            app.sync().set_passphrase(Some(words)).await?;
        }
        Ok(())
    };
    ui.act(work, |ui, (), _| {
        // Secrets do not stay in the fields.
        screen(ui, |s, _| {
            (s.data.password, s.data.words) = (TextEdit::new(""), TextEdit::new(""));
        });
        now(ui);
    });
}
fn now(ui: &mut Ui) {
    screen(ui, |s, _| s.data.syncing = true);
    let (app, desk) = (ui.app.clone(), ui.desk());
    ui.app.exec().spawn(async move {
        let result = app.sync_now().await;
        desk.put(move |ui, _| {
            screen(ui, |s, _| s.data.syncing = false);
            match result {
                Ok(r) => done(
                    ui,
                    t_args(
                        "sync-changes",
                        &[("count", &(r.received + r.sent).to_string())],
                    ),
                ),
                Err(e) => {
                    ui.report(&e);
                    reload(ui);
                }
            }
        });
    });
}
pub fn meeting(s: &SettingsScreen, ui: &Ui) -> El {
    let c = p();
    let d = &s.data;
    let on = ui.settings().backup.sync_target.is_some();
    let address = is_address(&d.target.text);
    let state = match &d.sync {
        _ if !on => t("sync-off").into_owned(),
        Some(SyncStatus { error: Some(e), .. }) => {
            t(e.lines().next().unwrap_or("error-internal")).into_owned()
        }
        Some(SyncStatus { last: Some(at), .. }) => t_args("sync-last", &[("date", &relative(*at))]),
        _ => t("sync-never").into_owned(),
    };
    let bad = on && d.sync.as_ref().is_some_and(|x| x.error.is_some());
    let mut block = col()
        .w_full()
        .child(
            row()
                .w_full()
                .py(14.)
                .gap(14.)
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line)
                .child(icon(&icons::CLOUD, 22.).color(if bad { c.danger } else { c.ink2 }))
                .child(
                    label(state, body(13.5, 540.), if bad { c.danger } else { c.ink })
                        .grow(1.)
                        .shrink()
                        .min_w(0.)
                        .wrap(),
                )
                .children(on.then(|| {
                    button("sync-now", t("sync-now"))
                        .glyph(&icons::REFRESH)
                        .busy(d.syncing)
                        .on(|ui, _| now(ui))
                })),
        )
        .child(line(
            "sync-target",
            t("set-backup-sync-target"),
            t("set-backup-sync-target-hint"),
            &[],
            None,
            row()
                .gap(8.)
                .center_y()
                .child(entry(
                    "sync-target",
                    "https://".into(),
                    &d.target,
                    |d| &mut d.target,
                    false,
                ))
                .child(tool(
                    "sync-folder",
                    &icons::FOLDER,
                    t("sync-folder"),
                    |_, tx| {
                        tx.open_folder(
                            crate::files::options("sync-folder"),
                            |ui: &mut Ui, answer, _| {
                                if let Ok(Some(path)) = answer {
                                    screen(ui, |s, _| {
                                        s.data.target = TextEdit::new(path.display().to_string());
                                    });
                                }
                            },
                        );
                    },
                )),
        ));
    if address {
        block = block
            .child(line(
                "sync-user",
                t("sync-user"),
                "".into(),
                &[],
                None,
                entry("sync-user", t("sync-user"), &d.user, |d| &mut d.user, false),
            ))
            .child(line(
                "sync-password",
                t("sync-password"),
                t("sync-password-hint"),
                &[],
                None,
                entry(
                    "sync-password",
                    t("sync-password"),
                    &d.password,
                    |d| &mut d.password,
                    true,
                ),
            ));
    }
    block = block.child(line(
        "sync-words",
        t("sync-words"),
        t("sync-words-hint"),
        &[],
        None,
        entry(
            "sync-words",
            t("sync-words"),
            &d.words,
            |d| &mut d.words,
            true,
        ),
    ));
    let mut actions = row()
        .w_full()
        .py(12.)
        .gaps(8., 8.)
        .flex_wrap()
        .justify_end();
    if on {
        actions = actions.child(button("sync-stop", t("sync-stop")).quiet().on(|ui, _| {
            ui.change(|s| s.backup.sync_target = None);
            screen(ui, |s, _| s.data.target = TextEdit::new(""));
        }));
    }
    block.child(
        actions.child(
            button("sync-save", t("sync-save"))
                .primary()
                .busy(d.syncing)
                .on(|ui, _| keep(ui)),
        ),
    )
}
/// The other computers, and what was decided when two changes met.
pub fn devices(s: &SettingsScreen) -> El {
    let c = p();
    let d = &s.data;
    let Some(sync) = &d.sync else { return el() };
    let mut block = col().w_full();
    if !sync.others.is_empty() {
        block = block.child(heading(t("sync-devices"), None)).child(
            row()
                .w_full()
                .py(8.)
                .gap(12.)
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line)
                .child(
                    label(sync.name.clone(), body(13.5, 560.), c.ink)
                        .grow(1.)
                        .truncate(),
                )
                .child(tag(t("sync-this-device"))),
        );
        for other in &sync.others {
            let id = other.id.clone();
            block = block.child(
                row()
                    .key(format!("device-{id}"))
                    .w_full()
                    .py(8.)
                    .gap(12.)
                    .center_y()
                    .border_sides([0., 0., 1., 0.], c.line)
                    .child(
                        label(other.name.clone(), body(13.5, 520.), c.ink)
                            .grow(1.)
                            .truncate(),
                    )
                    .child(label(relative(other.seen), body(12.5, 450.), c.ink3).nowrap())
                    .child(tool(
                        format!("device-{id}-forget"),
                        &icons::CLOSE,
                        t("sync-device-forget"),
                        move |ui, _| {
                            let (app, id) = (ui.app.clone(), id.clone());
                            ui.act(
                                async move {
                                    let ctl = sumiya_core::Ctl::new(sumiya_core::Priority::Visible);
                                    app.sync().forget(&id, &ctl).await
                                },
                                |ui, (), _| reload(ui),
                            );
                        },
                    )),
            );
        }
    }
    if !d.log.is_empty() {
        block = block.child(heading(t("sync-met"), None)).child(
            label(t("sync-met-hint"), body(12.5, 450.).lh(18.), c.ink3)
                .w_full()
                .wrap()
                .py(8.),
        );
        for e in d.log.iter().take(30) {
            let kept = t_args(
                if e.kept_here {
                    "sync-kept-here"
                } else {
                    "sync-kept-there"
                },
                &[("device", &e.device)],
            );
            block = block.child(
                row()
                    .w_full()
                    .py(6.)
                    .gap(12.)
                    .center_y()
                    .border_sides([0., 0., 1., 0.], c.line)
                    .child(
                        label(e.label.clone(), body(13., 520.), c.ink)
                            .grow(1.)
                            .shrink()
                            .min_w(0.)
                            .truncate(),
                    )
                    .child(label(kept, body(12., 450.), c.ink3).nowrap())
                    .child(label(relative(e.at), body(12., 450.), c.ink3).nowrap()),
            );
        }
    }
    block
}

// ── Profiles ─────────────────────────────────────────────────────────────────────────
fn called(profile: &Profile) -> String {
    if profile.name.is_empty() {
        t("profile-first").into_owned()
    } else {
        profile.name.clone()
    }
}
/// A new profile, or a new name for one that exists.
struct Name {
    id: Option<String>,
    edit: TextEdit,
}
impl Dialog for Name {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let save = |ui: &mut Ui| {
            let Some((id, name)) = ui
                .overlays()
                .dialog::<Self>()
                .map(|d| (d.id.clone(), d.edit.text.trim().to_owned()))
            else {
                return;
            };
            if name.is_empty() {
                return;
            }
            ui.overlays().close_dialog();
            let app = ui.app.clone();
            ui.act(
                async move {
                    match id {
                        Some(id) => app.rename_profile(id, name).await,
                        None => app.create_profile(name).await.map(drop),
                    }
                },
                |ui, (), _| reload(ui),
            );
        };
        let key = if self.id.is_some() {
            "profile-name"
        } else {
            "profile-new"
        };
        dialog(
            "profile-name",
            t(key),
            420.,
            row().w_full().child(field(
                Field {
                    key: "profile-name",
                    glyph: None,
                    hint: t("profile-name"),
                    edit: &self.edit,
                },
                |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(|d| &mut d.edit),
                |_, _| {},
                move |ui, _| save(ui),
            )),
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                button("profile-save", t("save"))
                    .primary()
                    .on(move |ui, _| save(ui)),
            ],
        )
    }
}
pub fn profiles(s: &SettingsScreen) -> El {
    let c = p();
    let Some((list, current)) = &s.data.profiles else {
        return skeleton();
    };
    let mut block = col().w_full().child(
        label(
            t("profile-hint"),
            body(12.5, 450.).lh((18. * frame().text).round()),
            c.ink3,
        )
        .w_full()
        .wrap()
        .pt(12.)
        .pb(6.),
    );
    for x in list {
        let here = x.id == current.id;
        let name = called(x);
        let (open, edit, gone) = (x.id.clone(), x.clone(), x.clone());
        let key = format!("profile-{}", if x.id.is_empty() { "first" } else { &x.id });
        let mut line = row()
            .key(key.clone())
            .w_full()
            .min_h((56. * frame().text).round())
            .gap(12.)
            .center_y()
            .border_sides([0., 0., 1., 0.], c.line)
            .child(icon(&icons::USER, 20.).color(if here { c.accent_ink } else { c.ink3 }))
            .child(
                label(name.clone(), body(14., 580.), c.ink)
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .truncate(),
            );
        line = if here {
            line.child(tag(t("profile-current")))
        } else {
            line.child(
                button(format!("{key}-open"), t("profile-switch")).on(move |ui, _| {
                    let id = open.clone();
                    ui.confirm(Question::new(
                        t("profile-switch"),
                        t("profile-switch-body"),
                        t("app-update-restart"),
                        move |ui, _| {
                            let app = ui.app.clone();
                            ui.act(async move { app.choose_profile(id).await }, |_, (), tx| {
                                tx.relaunch()
                            });
                        },
                    ));
                }),
            )
        };
        line = line.child(tool(
            format!("{key}-name"),
            &icons::EDIT,
            t("profile-name"),
            move |ui, _| {
                ui.overlays().show(Name {
                    id: Some(edit.id.clone()),
                    edit: TextEdit::new(&edit.name),
                });
            },
        ));
        if !here && !x.is_first() {
            line = line.child(tool(
                format!("{key}-delete"),
                &icons::TRASH,
                t("profile-delete"),
                move |ui, _| {
                    let (app, id) = (ui.app.clone(), gone.id.clone());
                    ui.act(
                        async move { app.ask_delete_profile(id).await },
                        |ui, token, _| {
                            let name = called(&token.profile);
                            let size = t_args("component-size", &[("size", &bytes(token.bytes))]);
                            ui.confirm(
                                Question::new(
                                    t_args("dialog-delete-profile", &[("name", &name)]),
                                    format!("{} {size}.", t("dialog-delete-profile-body")),
                                    t("delete"),
                                    move |ui, _| {
                                        let app = ui.app.clone();
                                        ui.act(
                                            async move { app.delete_profile(token).await },
                                            |ui, (), _| {
                                                reload(ui);
                                            },
                                        );
                                    },
                                )
                                .danger(),
                            );
                        },
                    );
                },
            ));
        }
        block = block.child(line);
    }
    block.child(
        row().w_full().py(14.).child(
            button("profile-new", t("profile-new"))
                .glyph(&icons::PLUS)
                .on(|ui, _| {
                    ui.overlays().show(Name {
                        id: None,
                        edit: TextEdit::new(""),
                    });
                }),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folders_and_addresses() {
        assert!(is_address(" HTTPS://cloud.example/dav "));
        assert!(!is_address(r"D:\Sumiya") && !is_address(r"\\nas\manga"));
    }
}
