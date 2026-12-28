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
use sumiya_core::{Ctl, NoticeLevel, Priority, Result};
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
    pending: bool,
    saved: Option<String>,
    target: TextEdit,
    chosen: Option<FolderDraft>,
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
            pending: false,
            saved: None,
            target: empty(),
            chosen: None,
            user: empty(),
            password: empty(),
            words: empty(),
            profiles: None,
        }
    }
}
/// Picking another folder or leaving without saving must not keep an extra grant.
struct FolderDraft {
    app: sumiya_services::App,
    path: PathBuf,
    _grant: sumiya_files::Grant,
}
impl Drop for FolderDraft {
    fn drop(&mut self) {
        self.app.release_folder(std::mem::take(&mut self.path));
    }
}

/// An address, rather than a folder.
fn is_address(target: &str) -> bool {
    target.trim().split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
    })
}

impl Data {
    pub fn load(&mut self, ui: &Ui, ctx: &Ctx) {
        self.follow_target(&ui.settings().backup.sync_target);
        if self.saved.is_some() {
            self.load_sync(ui, ctx);
        }
        let (app, page) = (ui.app.clone(), ctx.page);
        let folder = app.backups().folder();
        if self
            .copies
            .first()
            .is_some_and(|path| path.parent() != Some(folder.as_path()))
        {
            self.copies.clear();
        }
        let work = async move {
            let ctl = sumiya_core::Ctl::new(sumiya_core::Priority::Visible);
            Ok((
                app.backups().automatic_state().await?,
                app.backups().automatic(&ctl).await,
            ))
        };
        ui.work(&ctx.scope, work, move |ui, result: Result<_>, _| {
            ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                Ok((automatic, copies)) if ui.app.backups().folder() == folder => {
                    s.data.automatic = automatic;
                    match copies {
                        Ok(copies) => {
                            s.data.copies = copies;
                            if s.data
                                .automatic
                                .error
                                .as_deref()
                                .and_then(|e| e.lines().next())
                                == Some("error-backup-folder")
                            {
                                s.data.automatic.error = Some("backup-last-failed".into());
                            }
                        }
                        Err(e) => {
                            s.data.copies.clear();
                            s.data.automatic.error = Some(e.message_key().to_owned());
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => ui.report(&e),
            });
        });
    }
    pub fn load_profiles(&self, ui: &Ui, ctx: &Ctx) {
        let (app, page) = (ui.app.clone(), ctx.page);
        ui.work(
            &ctx.scope,
            async move { app.profiles().await },
            move |ui, result, _| {
                ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                    Ok(profiles) => s.data.profiles = Some(profiles),
                    Err(e) => ui.report(&e),
                });
            },
        );
    }
    fn load_sync(&self, ui: &Ui, ctx: &Ctx) {
        let (app, page) = (ui.app.clone(), ctx.page);
        let work = async move { Ok((app.sync().status().await?, app.sync().log().await?)) };
        ui.work(&ctx.scope, work, move |ui, result: Result<_>, _| {
            ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                Ok((sync, log)) => (s.data.sync, s.data.log) = (Some(sync), log),
                Err(e) => ui.report(&e),
            });
        });
    }
    pub fn event(&mut self, ui: &Ui, ctx: &Ctx, running: bool, shown: bool) {
        self.syncing = running;
        if !running && shown {
            self.load_sync(ui, ctx);
        }
    }
    // An empty draft can mean the reader just cleared the field. Only a change
    // to the saved location (including from another tab) replaces the draft.
    pub fn follow_target(&mut self, saved: &Option<String>) {
        if self.saved != *saved {
            self.saved.clone_from(saved);
            self.chosen = None;
            self.target = TextEdit::new(saved.as_deref().unwrap_or_default());
            self.clear_credentials();
            self.sync = None;
            self.log.clear();
        }
    }
    fn clear_login(&mut self) {
        (self.user, self.password) = (TextEdit::new(""), TextEdit::new(""));
    }
    fn clear_credentials(&mut self) {
        self.clear_login();
        self.words = TextEdit::new("");
    }
    fn take_login(&mut self) -> Option<(String, String)> {
        let user = self.user.text.trim();
        let login = (is_address(&self.target.text)
            && !(user.is_empty() && self.password.text.is_empty()))
        .then(|| (user.to_owned(), std::mem::take(&mut self.password.text)));
        // Clear both halves. A later save with only the old user name would
        // otherwise overwrite the stored password with an empty one.
        self.clear_login();
        login
    }
    fn edited(&self) -> bool {
        self.target.text.trim() != self.saved.as_deref().unwrap_or_default()
            || !self.user.text.trim().is_empty()
            || !self.password.text.is_empty()
            || !self.words.text.is_empty()
    }
    fn error(&self) -> Option<&str> {
        self.sync.as_ref()?.error.as_deref()?.lines().next()
    }
}
fn reload(ui: &mut Ui) {
    screen(ui, |s, ui| s.data.load(ui, &s.ctx));
}
fn reload_profiles(ui: &mut Ui) {
    screen(ui, |s, ui| s.data.load_profiles(ui, &s.ctx));
}
fn done(ui: &mut Ui, text: String) {
    ui.overlays().toast(NoticeLevel::Success, text);
    reload(ui);
}

// ── Backups ──────────────────────────────────────────────────────────────────────────
fn create(ui: &mut Ui, tx: &mut Tx) {
    let mut options = crate::files::options("backup-create");
    options.file_name = Some(ui.app.backups().suggest_name());
    crate::system::ask_save(ui, tx, options, |ui, path, _| {
        let app = ui.app.clone();
        let what = BackupOptions {
            covers: true,
            ..BackupOptions::default()
        };
        let place = path.clone();
        ui.act(
            async move { app.make_backup(path, what).await },
            |ui, made, _| {
                let text = format!("{}, {}", t("backup-created"), bytes(made.bytes));
                crate::system::saved(ui, place, |ui, _| done(ui, text));
            },
        );
    });
}
fn open(ui: &mut Ui, tx: &mut Tx) {
    let mut options = crate::files::options("backup-restore");
    options.directory = Some(ui.app.backups().folder());
    crate::system::ask_copy(ui, tx, options, |ui, path, _| look(ui, path));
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
                    dialog_segment(210., 2),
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
                        body(12.5, 450.).lh((18. * frame().text).round()),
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
                                restored(
                                    ui,
                                    r.titles_added + r.titles_changed,
                                    r.without_source,
                                    r.folders,
                                );
                            },
                        );
                    }),
            ],
        )
    }
}
fn restored(ui: &mut Ui, titles: u32, without: u32, folders: u32) {
    let mut text = t_args("backup-restored", &[("count", &titles.to_string())]);
    if without > 0 {
        text = format!(
            "{text}. {}",
            t_args("backup-without-source", &[("count", &without.to_string())])
        );
    }
    if folders > 0 {
        text = format!(
            "{text}. {}",
            t_args("backup-enable-folders", &[("count", &folders.to_string())])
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
        (None, None) if !d.copies.is_empty() => t_args(
            "backup-available",
            &[("count", &d.copies.len().to_string())],
        ),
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
            .child(
                button("backup-open", t("backup-restore"))
                    .quiet()
                    .disabled(task.is_some())
                    .on(open),
            )
            .child(
                button("backup-create", t("backup-create"))
                    .primary()
                    .busy(task.is_some())
                    .disabled(task.is_some())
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
                        .disabled(task.is_some())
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
        crate::files::destination(ui.settings().backup.folder.as_deref(), folder).into(),
        &[],
        own.then(|| -> crate::kit::chart::Press {
            Box::new(|ui, _| {
                ui.change(|s| s.backup.folder = None);
                reload(ui);
            })
        }),
        button("backup-folder", t("choose-folder"))
            .glyph(&icons::FOLDER)
            .on(|ui, tx| {
                crate::files::writable(ui, tx, "set-backup-folder", |ui, path, _| {
                    ui.change(|s| s.backup.folder = Some(path));
                    reload(ui);
                });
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
                    body(12.5, 450.).lh((18. * frame().text).round()),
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
                    ui.act(
                        async move { app.import_mihon(path, Choice::default()).await },
                        |ui, r, _| {
                            restored(
                                ui,
                                r.titles_added + r.titles_changed,
                                r.without_source,
                                r.folders,
                            );
                        },
                    );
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
        (if frame().phone() {
            row().w_full()
        } else {
            row()
        })
        .gaps(6., 8.)
        .flex_wrap()
        .justify_end()
        .child(
            button("mihon-export", t("backup-mihon-export"))
                .quiet()
                .busy(busy)
                .disabled(busy)
                .on(|ui, tx| {
                    let mut options = crate::files::options("backup-mihon-export");
                    options.file_name = Some("sumiya.tachibk".into());
                    crate::system::ask_save(ui, tx, options, |ui, path, _| {
                        let app = ui.app.clone();
                        let place = path.clone();
                        ui.act(
                            async move { app.export_mihon(path).await },
                            |ui, made, _| {
                                let count = made.titles.to_string();
                                let text = t_args("backup-exported", &[("count", &count)]);
                                crate::system::saved(ui, place, |ui, _| done(ui, text));
                            },
                        );
                    });
                }),
        )
        .child(
            button("mihon-import", t("backup-mihon-import"))
                .busy(busy)
                .disabled(busy)
                .on(|ui, tx| {
                    let options = crate::files::options("backup-mihon-import")
                        .filter("Mihon", &["tachibk", "gz", "proto"]);
                    crate::system::ask_copy(ui, tx, options, |ui, path, _| {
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
    let next = match key {
        "sync-target" => Some("sync-user"),
        "sync-user" => Some("sync-password"),
        "sync-password" => Some("sync-words"),
        _ => None,
    };
    let mode = if key == "sync-target" {
        rune::InputMode::Url
    } else {
        rune::InputMode::Text
    };
    let action = if next.is_some() {
        rune::EnterKeyHint::Next
    } else {
        rune::EnterKeyHint::Done
    };
    let f = f.keyboard(mode, action);
    let submit = move |ui: &mut Ui, tx: &mut Tx| {
        if frame().mobile
            && let Some(next) = next
        {
            tx.focus_when_shown_and_reveal(next, false);
        } else {
            sync(ui, SyncAction::Save);
        }
    };
    let made = if secret {
        secret_field(f, move |ui| typed(ui, pick), |_, _| {}, submit)
    } else {
        field(
            f,
            move |ui| typed(ui, pick),
            move |ui, _| {
                if key == "sync-target" {
                    screen(ui, |s, _| s.data.clear_login());
                }
            },
            submit,
        )
    };
    if frame().mobile {
        row().grow(1.).shrink().min_w(120.)
    } else {
        row().w(300.)
    }
    .child(made)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum SyncAction {
    Now,
    Save,
    Disconnect,
    ForgetWords,
}
fn sync(ui: &mut Ui, action: SyncAction) {
    let (app, desk) = (ui.app.clone(), ui.desk());
    let Some(s) = ui.screen_mut::<SettingsScreen>() else {
        return;
    };
    let page = s.ctx.page;
    let d = &mut s.data;
    if d.pending || d.syncing {
        return;
    }
    if action == SyncAction::ForgetWords && (d.error() != Some("error-sync-plain") || d.edited()) {
        return;
    }
    let save = action == SyncAction::Save;
    let target = d.target.text.trim();
    if save {
        if target.is_empty() {
            return;
        }
        if let Err(e) = app.sync().validate_target(target) {
            ui.report(&e);
            return;
        }
    }
    let old = app.settings();
    let active = old.backup.sync_target.as_deref();
    let changed = action == SyncAction::Disconnect || (save && active != Some(target));
    let clear_login = changed && (active.is_some_and(is_address) || (save && is_address(target)));
    let target = if save {
        target.to_owned()
    } else {
        String::new()
    };
    let login = save.then(|| d.take_login()).flatten();
    let draft = d.chosen.take();
    let words = (save && !d.words.text.is_empty()).then(|| std::mem::take(&mut d.words.text));
    if save {
        d.words = TextEdit::new("");
    } else if action == SyncAction::Disconnect {
        d.clear_credentials();
    }
    d.pending = true;
    ui.app.exec().spawn(async move {
        let work = async {
            // Bind credentials to the address the reader actually submitted,
            // not a setting another tab can change while the keyring is busy.
            if let Some((user, password)) = login {
                app.sync().set_login_for(&target, user, password).await?;
            } else if clear_login {
                app.sync().set_login(None).await?;
            }
            if words.is_some() || action == SyncAction::ForgetWords {
                app.sync().set_passphrase(words).await?;
            }
            if changed {
                app.change_settings(|s| s.backup.sync_target = save.then_some(target));
            }
            if action == SyncAction::Disconnect {
                return Ok(None);
            }
            let r = app.sync_now().await?;
            Ok(Some(r.received + r.sent))
        };
        let result: Result<_> = work.await;
        desk.put(move |ui, _| {
            ui.with_page::<SettingsScreen, _>(page, |s, ui| {
                if s.data.chosen.is_none()
                    && result.is_err()
                    && app.settings().backup.sync_target == s.data.saved
                {
                    s.data.chosen = draft;
                }
                s.data.pending = false;
                s.data.follow_target(&ui.app.settings().backup.sync_target);
            });
            match result {
                Ok(Some(count)) => ui.overlays().toast(
                    NoticeLevel::Success,
                    t_args("sync-changes", &[("count", &count.to_string())]),
                ),
                Ok(None) => {}
                Err(e) => ui.report(&e),
            }
        });
    });
}
pub fn meeting(s: &SettingsScreen, ui: &Ui) -> El {
    let c = p();
    let d = &s.data;
    let saved = ui.settings().backup.sync_target.as_deref();
    let on = saved.is_some();
    let busy = d.pending || d.syncing;
    let address = is_address(&d.target.text);
    let state = match (saved, d.error(), &d.sync) {
        _ if busy => t("sync-running").into_owned(),
        (None, _, _) => t("sync-off").into_owned(),
        (Some(target), Some(key), _) => {
            let shown = if is_address(target) {
                target.to_owned()
            } else {
                sumiya_files::shown(target.as_ref()).display().to_string()
            };
            t_args(key, &[("path", &shown)])
        }
        (_, _, Some(SyncStatus { last: Some(at), .. })) => {
            t_args("sync-last", &[("date", &relative(*at))])
        }
        _ => t("sync-never").into_owned(),
    };
    let bad = on && !busy && d.error().is_some();
    let place = std::path::Path::new(&d.target.text);
    let target = if sumiya_files::documents(place).is_some() {
        row()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .center_y()
            .gap(6.)
            .child(
                label(
                    sumiya_files::shown(place).display().to_string(),
                    body(14., 520.),
                    c.ink,
                )
                .grow(1.)
                .min_w(0.)
                .shrink()
                .wrap_anywhere(),
            )
            .child(
                button("clear-sync-folder", t("clear"))
                    .quiet()
                    .disabled(busy)
                    .on(|ui, _| {
                        screen(ui, |s, _| {
                            s.data.target = TextEdit::new("");
                            s.data.chosen = None;
                        });
                    }),
            )
    } else {
        entry(
            "sync-target",
            "https://".into(),
            &d.target,
            |d| &mut d.target,
            false,
        )
    };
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
                        .disabled(busy || d.edited())
                        .on(|ui, _| sync(ui, SyncAction::Now))
                })),
        )
        .child(line(
            "sync-target",
            t("set-backup-sync-target"),
            t("set-backup-sync-target-hint"),
            &[],
            None,
            (if frame().phone() {
                row().w_full()
            } else {
                row()
            })
            .gap(8.)
            .center_y()
            .shrink()
            .min_w(0.)
            .child(target)
            .child(tool(
                "sync-folder",
                &icons::FOLDER,
                t("sync-folder"),
                |ui, tx| {
                    crate::files::writable(ui, tx, "sync-folder", |ui, path, grant| {
                        let app = ui.app.clone();
                        let Some(s) = ui.screen_mut::<SettingsScreen>() else {
                            return app.release_folder(path);
                        };
                        if s.data
                            .chosen
                            .as_ref()
                            .is_some_and(|draft| draft.path == path)
                        {
                            return;
                        }
                        s.data.clear_login();
                        s.data.target = TextEdit::new(path.display().to_string());
                        s.data.chosen = grant.map(|grant| FolderDraft {
                            app,
                            path,
                            _grant: grant,
                        });
                    });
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
    if let Some(saved) = saved {
        actions = actions.child(
            button("sync-stop", t("sync-stop"))
                .quiet()
                .disabled(busy)
                .on(|ui, _| sync(ui, SyncAction::Disconnect)),
        );
        if d.error() == Some("error-sync-plain") && !d.edited() {
            let saved = saved.to_owned();
            actions = actions.child(
                button("sync-forget-words", t("sync-forget-words"))
                    .disabled(busy)
                    .on(move |ui, _| {
                        let target = saved.clone();
                        ui.confirm(
                            Question::new(
                                t("sync-forget-words"),
                                t("sync-forget-words-body"),
                                t("sync-save"),
                                move |ui, _| {
                                    if ui.app.settings().backup.sync_target.as_ref()
                                        == Some(&target)
                                    {
                                        sync(ui, SyncAction::ForgetWords);
                                    }
                                },
                            )
                            .danger(),
                        );
                    }),
            );
        }
    }
    block.child(
        actions.child(
            button("sync-save", t("sync-save"))
                .primary()
                .busy(d.pending)
                .disabled(busy || d.target.text.trim().is_empty())
                .on(|ui, _| sync(ui, SyncAction::Save)),
        ),
    )
}

fn forget_device(ui: &mut Ui, id: String) {
    let (app, page) = (ui.app.clone(), ui.page().key);
    let target = app.settings().backup.sync_target.clone();
    let reload = move |ui: &mut Ui, (), _: &mut Tx| {
        ui.with_page::<SettingsScreen, _>(page, |s, ui| s.data.load_sync(ui, &s.ctx));
    };
    ui.act(
        async move {
            let ctl = Ctl::new(Priority::Visible);
            match app.sync().forget(&id, &ctl).await {
                Ok(()) => Ok(None),
                Err(e) if e.message_key() == "error-sync-incomplete" => Ok(Some(id)),
                Err(e) => Err(e),
            }
        },
        move |ui, incomplete, tx| {
            let Some(id) = incomplete else {
                return reload(ui, (), tx);
            };
            if ui.page().key != page || ui.app.settings().backup.sync_target != target {
                return;
            }
            ui.confirm(
                Question::new(
                    t("sync-device-forget"),
                    t("error-sync-incomplete"),
                    t("sync-device-forget"),
                    move |ui, _| {
                        if ui.app.settings().backup.sync_target != target {
                            return;
                        }
                        let app = ui.app.clone();
                        ui.act(
                            async move {
                                let ctl = Ctl::new(Priority::Visible);
                                app.sync().forget_incomplete(&id, &ctl).await
                            },
                            reload,
                        );
                    },
                )
                .danger(),
            );
        },
    );
}

/// The other computers, and what was decided when two changes met.
pub fn devices(s: &SettingsScreen) -> El {
    let c = p();
    let d = &s.data;
    if d.saved.is_none() {
        return el();
    }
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
                        move |ui, _| forget_device(ui, id.clone()),
                    )),
            );
        }
    }
    if !d.log.is_empty() {
        block = block.child(heading(t("sync-met"), None)).child(
            label(
                t("sync-met-hint"),
                body(12.5, 450.).lh((18. * frame().text).round()),
                c.ink3,
            )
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
// The main profile has no stored name until it is renamed. Its visible
// name still has to be unambiguous in the switch and delete dialogs.
fn duplicate(profiles: &[Profile], editing: Option<&str>, name: &str) -> bool {
    let name = name.trim().to_lowercase();
    profiles
        .iter()
        .any(|p| Some(p.id.as_str()) != editing && called(p).to_lowercase() == name)
}
/// A new profile, or a new name for one that exists.
struct Name {
    id: Option<String>,
    edit: TextEdit,
}
impl Dialog for Name {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let taken = ui
            .screen::<SettingsScreen>()
            .and_then(|s| s.data.profiles.as_ref())
            .is_some_and(|(list, _)| duplicate(list, self.id.as_deref(), &self.edit.text));
        let save = move |ui: &mut Ui| {
            let Some((id, name)) = ui
                .overlays()
                .dialog::<Self>()
                .map(|d| (d.id.clone(), d.edit.text.trim().to_owned()))
            else {
                return;
            };
            if name.is_empty() || taken {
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
                |ui, (), _| reload_profiles(ui),
            );
        };
        let key = if self.id.is_some() {
            "profile-name"
        } else {
            "profile-new"
        };
        dialog(
            "profile-dialog",
            t(key),
            420.,
            col()
                .w_full()
                .gap(6.)
                .child(row().w_full().child(field(
                    Field {
                        key: "profile-name",
                        glyph: None,
                        hint: t("profile-name"),
                        edit: &self.edit,
                    },
                    |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(|d| &mut d.edit),
                    |_, _| {},
                    move |ui, _| save(ui),
                )))
                .children(taken.then(|| {
                    label(t("error-profile-name"), body(12.5, 500.), p().danger)
                        .w_full()
                        .wrap()
                })),
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                button("profile-save", t("save"))
                    .primary()
                    .disabled(taken || self.edit.text.trim().is_empty())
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
        let title = label(name.clone(), body(14., 580.), c.ink)
            .grow(1.)
            .shrink()
            .min_w(0.);
        let portrait = frame().phone();
        let header = row()
            .gap(12.)
            .center_y()
            .child(icon(&icons::USER, 20.).color(if here { c.accent_ink } else { c.ink3 }))
            .child(if portrait {
                title.wrap()
            } else {
                title.truncate()
            });
        let (heading, mut line) = if portrait {
            (Some(header.w_full().pt(14.)), row().gap(8.).center_y())
        } else {
            (None, header)
        };
        line = line
            .key(key.clone())
            .w_full()
            .min_h((56. * frame().text).round())
            .border_sides([0., 0., 1., 0.], c.line);
        line = if here {
            line.child(tag(t("profile-current")))
        } else {
            line.child(
                button(format!("{key}-open"), t("profile-switch")).on(move |ui, _| {
                    let id = open.clone();
                    let title = if frame().mobile {
                        t_args("profile-switch-title", &[("name", &name)]).into()
                    } else {
                        t("profile-switch")
                    };
                    ui.confirm(Question::new(
                        title,
                        t("profile-switch-body"),
                        t("profile-restart"),
                        move |ui, _| crate::system::switch_profile(ui, id),
                    ));
                }),
            )
        };
        line = line.child(tool(
            format!("{key}-name"),
            &icons::EDIT,
            t("profile-name"),
            move |ui, tx| {
                ui.overlays().show(Name {
                    id: Some(edit.id.clone()),
                    edit: TextEdit::new(called(&edit)),
                });
                tx.focus_when_shown("profile-name", true);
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
                                            |ui, (), _| reload_profiles(ui),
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
        block = block.children(heading).child(line);
    }
    block.child(
        row().w_full().py(14.).child(
            button("profile-new", t("profile-new"))
                .glyph(&icons::PLUS)
                .on(|ui, tx| {
                    ui.overlays().show(Name {
                        id: None,
                        edit: TextEdit::new(""),
                    });
                    tx.focus_when_shown("profile-name", false);
                }),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_unavailable_backup_folder_does_not_report_no_backups() {
        use crate::{Route, screens::testing::until};

        crate::test_window(Route::Settings(None), |window| {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("copies");
            std::fs::write(&path, b"not a folder").unwrap();
            window
                .state
                .change(|s| s.backup.folder = Some(path.clone()));
            window.state.go(Route::Settings(Some("backup")));
            until(window, "backup folder error", |w| {
                w.state
                    .screen::<SettingsScreen>()
                    .is_some_and(|s| s.data.automatic.error.is_some())
            });
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
            let name = "sumiya-auto-2026-01-03-000000.sumiya";
            std::fs::write(path.join(name), b"copy").unwrap();
            reload(&mut window.state);
            let restore = format!("copy-{name}-restore");
            until(window, "backup listed", |w| w.find(&restore).is_some());
            assert!(
                window
                    .state
                    .screen::<SettingsScreen>()
                    .unwrap()
                    .data
                    .automatic
                    .error
                    .is_none()
            );
        });
    }

    #[test]
    fn forgetting_a_damaged_device_waits_for_the_readers_confirmation() {
        use crate::{Route, screens::testing::until};

        crate::test_window(Route::Home, |window| {
            let folder = tempfile::tempdir().unwrap();
            let inside = folder.path().join("sumiya-sync");
            std::fs::create_dir(&inside).unwrap();
            let id = "0123456789abcdef";
            let head = inside.join(format!("{id}.head"));
            std::fs::write(&head, b"broken").unwrap();
            window.state.change(|s| {
                s.backup.sync_target = Some(folder.path().to_string_lossy().into_owned())
            });
            let app = window.state.app.clone();
            app.exec()
                .block_on(app.sync().run(&Ctl::new(Priority::Visible)))
                .unwrap();
            window.state.replace(Route::Settings(Some("backup")));
            forget_device(&mut window.state, id.into());
            until(window, "confirmation", |w| w.find("confirm").is_some());
            window.click("dismiss");
            assert!(head.exists());
            forget_device(&mut window.state, id.into());
            until(window, "confirmation", |w| w.find("confirm").is_some());
            window.click("confirm");
            until(window, "retired", |_| !head.exists());
        });
    }
    #[test]
    fn folders_and_addresses() {
        assert!(is_address(" HTTPS://cloud.example/dav "));
        assert!(!is_address(r"D:\Sumiya") && !is_address(r"\\nas\manga"));
    }
    #[test]
    fn repeated_saves_do_not_replace_the_password_with_an_empty_one() {
        let mut d = Data::default();
        let saved = Some("https://cloud.example/dav".to_owned());
        d.follow_target(&saved);
        d.user = TextEdit::new(" reader ");
        d.password = TextEdit::new(" pass ");
        assert_eq!(d.take_login(), Some(("reader".into(), " pass ".into())));
        assert_eq!(d.take_login(), None);
        assert!(!d.edited());
        d.target = TextEdit::new("");
        d.follow_target(&saved);
        assert!(d.edited() && d.target.text.is_empty());
    }
    #[test]
    fn a_different_location_does_not_inherit_the_draft_login() {
        let mut d = Data::default();
        d.follow_target(&Some("https://first.example/dav".to_owned()));
        d.user = TextEdit::new("reader");
        d.password = TextEdit::new("private");
        d.words = TextEdit::new("secret phrase");
        d.follow_target(&Some("https://second.example/dav".to_owned()));
        assert_eq!(d.take_login(), None);
        assert!(d.words.text.is_empty());
        assert_eq!(d.target.text, "https://second.example/dav");
    }
    #[test]
    fn an_unnamed_main_profile_keeps_its_visible_name() {
        let _turn = crate::speak("en");
        let mut profiles = [Profile {
            id: String::new(),
            name: String::new(),
            created: sumiya_core::Timestamp(0),
        }];
        assert!(duplicate(&profiles, None, " MAIN "));
        assert!(!duplicate(&profiles, Some(""), "Main"));
        profiles[0].name = "Family".into();
        assert!(!duplicate(&profiles, None, "Main"));
    }
}
