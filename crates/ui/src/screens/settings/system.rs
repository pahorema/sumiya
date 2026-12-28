//! What is asked of the system and of the disk: notifications, the file manager, energy,
//! caches, and what can be forgotten.
use super::{SettingsScreen, heading, line, screen};
use crate::{Ui, kit::*, overlay::Question, screens::Ctx};
use std::path::PathBuf;
use sumiya_core::{Ctl, NoticeLevel, Priority, Result};
use sumiya_i18n::{bytes, percent, t, t_args};
use sumiya_platform::{
    APP_ID, FileLabels, Launch, Registered, SettingsPage, Shell, Toast, ToastStatus, Toaster,
};
use sumiya_services::{CacheKind, CacheUse};
use sumiya_tracking::DiscordLink;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Registrations {
    files: Registered,
    folders: Registered,
    links: Registered,
    /// Nothing when this copy came without the library that draws them.
    covers: Option<Registered>,
}
#[derive(Default)]
pub struct System {
    caches: Option<Vec<CacheUse>>,
    toasts: Option<ToastStatus>,
    shell: Option<Registrations>,
    /// Something is being registered.
    busy: bool,
}

fn program() -> Result<PathBuf> {
    let path = sumiya_services::program()?;
    // Under another name, somebody renamed it.
    Ok(if path.is_file() {
        path
    } else {
        std::env::current_exe()?
    })
}
/// What draws the covers in the file manager: a library Explorer loads, or on Linux the
/// program itself.
fn cover_library() -> Result<Option<PathBuf>> {
    if !cfg!(windows) {
        return program().map(Some);
    }
    let path = program()?.with_file_name("sumiya_thumbnails.dll");
    Ok(path.is_file().then_some(path))
}
fn registrations() -> Result<Registrations> {
    let shell = Shell::new(program()?);
    Ok(Registrations {
        files: shell.files(),
        folders: shell.folders(),
        links: shell.identity(),
        covers: cover_library()?.map(|library| shell.thumbnails(&library)),
    })
}

impl System {
    pub fn load_caches(&mut self, ui: &Ui, ctx: &Ctx) {
        let (app, page) = (ui.app.clone(), ctx.page);
        ui.work(
            &ctx.scope,
            async move { app.cache_usage().await },
            move |ui, result, _| {
                ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                    Ok(list) => s.system.caches = Some(list),
                    Err(e) => ui.report(&e),
                });
            },
        );
    }
    pub fn load_toasts(&mut self, ui: &Ui, ctx: &Ctx) {
        let (exec, page) = (ui.app.exec().clone(), ctx.page);
        let work = async move {
            exec.disk(&Ctl::new(Priority::Visible), || {
                Toaster::new(APP_ID)?.status()
            })
            .await
        };
        ui.work(&ctx.scope, work, move |ui, result, _| {
            ui.with_page::<SettingsScreen, _>(page, |s, _| match result {
                Ok(status) => s.system.toasts = Some(status),
                Err(e) => tracing::warn!("notifications: {e:#}"),
            });
        });
    }
    pub fn load_shell(&mut self, ui: &Ui, ctx: &Ctx) {
        let (exec, page) = (ui.app.exec().clone(), ctx.page);
        let work = async move { exec.disk(&Ctl::new(Priority::Visible), registrations).await };
        ui.work(&ctx.scope, work, move |ui, result, _| {
            ui.with_page::<SettingsScreen, _>(page, |s, _| {
                s.system.busy = false;
                match result {
                    Ok(now) => s.system.shell = Some(now),
                    Err(e) => tracing::warn!("registrations: {e:#}"),
                }
            });
        });
    }
}

// ── Notifications ────────────────────────────────────────────────────────────────────
/// Windows shows the notifications of programs it knows, and a click on one comes back
/// through a link. Both are registered when the reader asks for notifications.
pub fn introduce(ui: &Ui, done: impl FnOnce(&mut Ui) + Send + 'static) {
    crate::system::ask_notifications();
    let exec = ui.app.exec().clone();
    let work = async move {
        exec.disk(&Ctl::new(Priority::Visible), || {
            let shell = Shell::new(program()?);
            if shell.identity() == Registered::No {
                shell.register_identity(None)
            } else {
                Ok(())
            }
        })
        .await
    };
    ui.act(work, |ui, (), _| {
        ui.refresh_jump_list();
        done(ui);
        screen(ui, |s, ui| {
            let ctx = s.ctx.clone();
            s.system.load_toasts(ui, &ctx);
        });
    });
}
fn is_blocked(s: &SettingsScreen) -> bool {
    matches!(
        s.system.toasts,
        Some(ToastStatus::DisabledHere | ToastStatus::DisabledEverywhere)
    )
}
/// Said first: whatever is chosen below, nothing would arrive.
pub fn blocked(s: &SettingsScreen) -> El {
    if !is_blocked(s) {
        return el();
    }
    let key = if s.system.toasts == Some(ToastStatus::DisabledHere) {
        "notify-off-in-windows"
    } else {
        "notify-off-everywhere"
    };
    el().w_full().py(12.).child(note(
        "toasts-off",
        &icons::WARNING,
        t(key),
        Some(
            button("toasts-windows", t("notify-open-windows-settings"))
                .on(|ui, tx| system_settings(ui, tx, SettingsPage::Notifications)),
        ),
    ))
}
pub fn toasts(s: &SettingsScreen, ui: &Ui) -> El {
    if !ui.settings().notifications.enabled || is_blocked(s) {
        return el();
    }
    line(
        "toast-test",
        t("settings-toast-test"),
        t("settings-toast-test-hint"),
        &[],
        None,
        button("toast-test", t("settings-toast-send"))
            .glyph(&icons::UPDATES)
            .on(|ui, _| {
                introduce(ui, |ui| {
                    let toast = Toast::new(
                        "test",
                        "test",
                        t("settings-toast-title"),
                        t("settings-toast-body"),
                        Launch::Home,
                    );
                    ui.app.notify(toast, None);
                });
            }),
    )
}
#[cfg_attr(not(windows), expect(unused_variables))]
fn system_settings(ui: &mut Ui, tx: &mut Tx, page: SettingsPage) {
    #[cfg(windows)]
    let opened = tx.open_url(match page {
        SettingsPage::Notifications => "ms-settings:notifications",
        SettingsPage::Programs => "ms-settings:defaultapps",
    });
    #[cfg(not(windows))]
    let opened = sumiya_platform::open_settings(page);
    if let Err(e) = opened {
        tracing::warn!("{page:?}: {e:?}");
        ui.overlays()
            .toast(NoticeLevel::Error, t("error-permission").into_owned());
    }
}

#[cfg(target_os = "android")]
pub fn remap_controller(ui: &mut Ui) {
    use crate::overlay::{Dialog, form};
    use sumiya_platform::activity::{
        ControllerMap, DEFAULT_MAP, controller_map, set_controller_map,
    };

    struct Buttons(ControllerMap);
    impl Dialog for Buttons {
        fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
            let bindings = [
                ("controller-a", "command-reader-next"),
                ("controller-b", "close"),
                ("controller-x", "command-reader-bookmark"),
                ("controller-y", "command-reader-immersive"),
                ("controller-left", "command-reader-previous"),
                ("controller-right", "command-reader-next"),
                ("controller-start", "command-reader-options"),
                ("controller-select", "command-reader-pages"),
                ("controller-l3", "command-reader-zoom-reset"),
                ("controller-r3", "command-reader-guided"),
                ("controller-up", "command-reader-up"),
                ("controller-down", "command-reader-down"),
                ("controller-west", "command-reader-left"),
                ("controller-east", "command-reader-right"),
            ];
            // A and the right shoulder do the same thing by default.
            const ACTIONS: [u8; 13] = [0, 1, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13];
            let choices = ACTIONS.map(|i| t(bindings[usize::from(i)].1));
            let mut list = col().w_full().gap(8.);
            for (i, (key, _)) in bindings.into_iter().enumerate() {
                let current = bindings[usize::from(self.0[i])].1;
                let picked = ACTIONS
                    .iter()
                    .position(|&id| bindings[usize::from(id)].1 == current);
                let name = t(key);
                list = list
                    .child(
                        label(name.clone(), body(14., 560.), p().ink)
                            .w_full()
                            .wrap()
                            .pt(8.),
                    )
                    .child(
                        select(
                            ui,
                            key,
                            name,
                            choices.to_vec(),
                            picked,
                            280.,
                            move |ui, value| {
                                if let Some(editor) = ui.overlays().dialog_mut::<Self>() {
                                    editor.0[i] = ACTIONS[value];
                                }
                            },
                        )
                        .w_full(),
                    );
            }
            list = list.child(button("controller-reset", t("reset")).on(|ui, _| {
                if let Some(editor) = ui.overlays().dialog_mut::<Self>() {
                    editor.0 = DEFAULT_MAP;
                }
            }));
            let mapping = self.0;
            let save = button("controller-save", t("save"))
                .primary()
                .on(move |ui, _| {
                    let app = ui.app.clone();
                    let exec = app.exec().clone();
                    let work = async move {
                        exec.disk(&Ctl::new(Priority::Visible), move || {
                            app.database().set("controller", &mapping)?;
                            set_controller_map(mapping)
                        })
                        .await
                    };
                    ui.act(work, |ui, (), _| {
                        if ui.overlays().dialog::<Self>().is_some() {
                            ui.overlays().close_dialog();
                        }
                    });
                });
            form(
                "controller-buttons",
                t("controller-buttons"),
                list,
                Some(save),
            )
        }
    }
    ui.overlays().show(Buttons(controller_map()));
}

// ── Energy ───────────────────────────────────────────────────────────────────────────
pub fn power(ui: &Ui) -> El {
    let now = ui.app.conditions().power;
    let mut parts = vec![match now.battery {
        _ if !now.on_battery => t("diagnostics-power-mains").into_owned(),
        Some(charge) => t_args(
            "diagnostics-power-battery",
            &[("charge", &percent(f32::from(charge) / 100.))],
        ),
        None => t("diagnostics-power-battery-unknown").into_owned(),
    }];
    if now.saver {
        parts.push(t("diagnostics-power-saver").into_owned());
    }
    let saving = ui.app.is_saving();
    line(
        "power-now",
        t("settings-power-now"),
        parts.join(" · ").into(),
        &[],
        None,
        tag(t(if saving {
            "settings-saving"
        } else {
            "settings-not-saving"
        })),
    )
}

/// Whether friends can see it now, and if not, why.
pub fn discord(ui: &Ui) -> El {
    let privacy = &ui.settings().privacy;
    let (what, on) = if !privacy.discord {
        ("discord-off", false)
    } else if privacy.incognito {
        ("discord-incognito", false)
    } else {
        match ui.app.discord() {
            DiscordLink::Quiet => ("discord-ready", true),
            DiscordLink::Shown => ("discord-shown", true),
            DiscordLink::Absent => ("discord-absent", false),
            DiscordLink::Refused => ("discord-refused", false),
        }
    };
    let state = t(if on { "discord-on" } else { "discord-hidden" });
    line(
        "discord-now",
        t("discord-now"),
        t(what),
        &[],
        None,
        tag(state),
    )
}

// ── Explorer ─────────────────────────────────────────────────────────────────────────
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tie {
    Files,
    Folders,
    Covers,
    Links,
}
fn tie(ui: &mut Ui, what: Tie, on: bool) {
    screen(ui, |s, _| s.system.busy = true);
    let labels = FileLabels {
        kind: t_args("explorer-file-kind", &[("kind", "{}")]),
        description: t("explorer-description").into_owned(),
    };
    let menu = t("explorer-open-with").into_owned();
    let exec = ui.app.exec().clone();
    let work = async move {
        // Whatever happened, the switches show what is true now.
        exec.disk(&Ctl::new(Priority::Visible), move || {
            let shell = Shell::new(program()?);
            let done = match (what, on) {
                (Tie::Files, true) => shell.register_files(&labels),
                (Tie::Files, false) => shell.unregister_files(),
                (Tie::Folders, true) => shell.register_folders(&menu),
                (Tie::Folders, false) => shell.unregister_folders(),
                (Tie::Links, true) => shell.register_identity(None),
                (Tie::Links, false) => shell.unregister_identity(),
                (Tie::Covers, on) => match cover_library()? {
                    Some(library) if on => shell.register_thumbnails(&library),
                    Some(library) => shell.unregister_thumbnails(&library),
                    None => Ok(()),
                },
            };
            Ok((done, registrations()?))
        })
        .await
    };
    ui.act(work, |ui, (done, now), _| {
        ui.refresh_jump_list();
        screen(ui, |s, _| {
            (s.system.shell, s.system.busy) = (Some(now), false)
        });
        if let Err(e) = done {
            ui.report(&e);
        }
    });
}
pub fn shell(s: &SettingsScreen) -> El {
    let mut block = col().w_full().child(heading(
        t("explorer-title"),
        Some(
            button("default-apps", t("explorer-default-apps"))
                .quiet()
                .glyph(&icons::OPEN)
                .on(|ui, tx| system_settings(ui, tx, SettingsPage::Programs)),
        ),
    ));
    let Some(now) = &s.system.shell else {
        return block.child(skeleton());
    };
    let list = [
        (Tie::Files, "explorer-files", Some(&now.files)),
        (Tie::Folders, "explorer-folders", Some(&now.folders)),
        (Tie::Covers, "explorer-thumbnails", now.covers.as_ref()),
        (Tie::Links, "explorer-links", Some(&now.links)),
    ];
    for (what, key, state) in list {
        let Some(state) = state else { continue };
        let hint = match state {
            Registered::Other(path) => t_args(
                "explorer-other-copy",
                &[("path", &path.display().to_string())],
            )
            .into(),
            _ => t(&format!("{key}-hint")),
        };
        let control = match state {
            Registered::Other(_) => tag(t("settings-other-copy")),
            state => switch(key, t(key), *state == Registered::Ours, move |ui, on| {
                tie(ui, what, on)
            })
            .disabled(s.system.busy),
        };
        block = block.child(line(key, t(key), hint, &[], None, control));
    }
    block
}

// ── Caches ───────────────────────────────────────────────────────────────────────────
fn cache_key(kind: CacheKind) -> &'static str {
    match kind {
        CacheKind::Covers => "cache-covers",
        CacheKind::Online => "cache-online",
        CacheKind::Results => "cache-results",
        CacheKind::Archives => "cache-archives",
        CacheKind::Answers => "cache-answers",
    }
}
fn empty_caches(ui: &mut Ui, kinds: Vec<CacheKind>) {
    let app = ui.app.clone();
    let work = async move {
        let mut freed = 0;
        for kind in kinds {
            freed += app.clear_cache(kind).await?;
        }
        Ok(freed)
    };
    ui.act(work, |ui, freed, _| {
        ui.overlays().toast(
            NoticeLevel::Success,
            t_args("cache-cleared", &[("size", &bytes(freed))]),
        );
        screen(ui, |s, ui| {
            let ctx = s.ctx.clone();
            s.system.load_caches(ui, &ctx);
        });
    });
}
pub fn caches(s: &SettingsScreen) -> El {
    let c = p();
    let block = col().w_full();
    let Some(list) = &s.system.caches else {
        return block.child(skeleton());
    };
    let sum: u64 = list.iter().map(|x| x.bytes).sum();
    let head = if frame().phone() {
        col()
    } else {
        row().items_end()
    }
    .w_full()
    .py(16.)
    .gap(14.)
    .child(
        col()
            .grow(1.)
            .gap(1.)
            .child(label(bytes(sum), figures(30., 640.), c.ink).nowrap())
            .child(label(t("settings-cache-now"), body(12.5, 450.), c.ink3).wrap()),
    )
    .child(
        button("cache-clear-all", t("cache-clear-all"))
            .glyph(&icons::TRASH)
            .disabled(sum == 0)
            .on(|ui, _| {
                empty_caches(ui, CacheKind::ALL.to_vec());
            }),
    );
    let mut block = block.child(head);
    for x in list {
        let kind = x.kind;
        if frame().mobile && kind == CacheKind::Results && x.bytes == 0 {
            continue;
        }
        let name = t(cache_key(kind));
        let told = match x.limit {
            Some(limit) => t_args(
                "cache-used",
                &[("used", &bytes(x.bytes)), ("limit", &bytes(limit))],
            ),
            None => bytes(x.bytes),
        };
        let part = x.limit.map_or(0., |l| x.bytes as f32 / l.max(1) as f32);
        let files = t_args("cache-items", &[("count", &x.files.to_string())]);
        block = block.child(
            row()
                .w_full()
                .py(9.)
                .gap(18.)
                .center_y()
                .border_sides([1., 0., 0., 0.], c.line)
                .child(
                    col()
                        .grow(1.)
                        .shrink()
                        .min_w(0.)
                        .gap(6.)
                        .child(if frame().phone() {
                            col()
                                .w_full()
                                .gap(4.)
                                .child(label(name, body(14., 560.), c.ink).w_full().wrap())
                                .child(
                                    label(format!("{files} · {told}"), body(12., 470.), c.ink2)
                                        .w_full()
                                        .wrap(),
                                )
                        } else {
                            row()
                                .w_full()
                                .gap(8.)
                                .items_baseline()
                                .child(
                                    label(name.clone(), body(13.5, 560.), c.ink)
                                        .truncate()
                                        .shrink(),
                                )
                                .child(label(files, body(12., 450.), c.ink3).nowrap())
                                .child(el().grow(1.))
                                .child(label(told, figures(14., 520.), c.ink2).nowrap())
                        })
                        .child(if x.limit.is_some() {
                            meter_with(part, 4., c.ink3)
                        } else {
                            el()
                        }),
                )
                .child(
                    button(format!("cache-clear-{kind:?}"), t("cache-clear"))
                        .quiet()
                        .disabled(x.bytes == 0)
                        .on(move |ui, _| {
                            empty_caches(ui, vec![kind]);
                        }),
                ),
        );
    }
    block
}

// ── Forgetting ───────────────────────────────────────────────────────────────────────
pub fn erase() -> El {
    let mut block = col().w_full().child(heading(t("settings-erase"), None));
    let ask = |key: &'static str, text: &'static str, run: fn(&mut Ui)| {
        button(key, t("clear")).on(move |ui, _| {
            ui.confirm(Question::new(t(key), t(text), t("clear"), move |ui, _| run(ui)).danger());
        })
    };
    block = block
        .child(line(
            "erase-history",
            t("nav-history"),
            t("dialog-clear-history-body"),
            &[],
            None,
            button("erase-history", t("clear")).on(|ui, _| crate::screens::history::clear_all(ui)),
        ))
        .child(line(
            "erase-statistics",
            t("nav-statistics"),
            t("dialog-clear-statistics-body"),
            &[],
            None,
            button("erase-statistics", t("clear"))
                .on(|ui, _| crate::screens::statistics::clear(ui)),
        ))
        .child(line(
            "erase-searches",
            t("set-privacy-search-history"),
            t("erase-searches-hint"),
            &[],
            None,
            ask("dialog-clear-searches", "erase-searches-hint", |ui| {
                let app = ui.app.clone();
                ui.act(
                    async move { app.query(|library| library.forget_searches(None)).await },
                    |ui, (), _| {
                        ui.overlays()
                            .toast(NoticeLevel::Success, t("settings-erased").into_owned());
                    },
                );
            }),
        ))
        .child(line(
            "erase-recent",
            t("erase-recent"),
            t("erase-recent-hint"),
            &[],
            None,
            ask("dialog-clear-recent", "erase-recent-hint", |ui| {
                let exec = ui.app.exec().clone();
                ui.act(
                    async move {
                        exec.disk(&Ctl::new(Priority::Visible), sumiya_platform::clear_recent)
                            .await
                    },
                    |ui, (), _| {
                        ui.overlays()
                            .toast(NoticeLevel::Success, t("settings-erased").into_owned());
                    },
                );
            }),
        ));
    block
}
/// Where results that can be made again are kept.
pub fn cache_folder(ui: &Ui) -> El {
    let own = ui.settings().cache.folder.clone();
    let shown = own
        .as_ref()
        .unwrap_or(&ui.app.paths().upscaled())
        .display()
        .to_string();
    fn choose(ui: &mut Ui, folder: Option<std::path::PathBuf>) {
        let app = ui.app.clone();
        ui.act(async move { app.move_results(folder).await }, |_, (), _| {});
    }
    super::line(
        "cache.folder",
        t("set-cache-folder"),
        format!("{}\n{shown}", t("set-cache-folder-hint")).into(),
        &[],
        own.is_some()
            .then(|| -> crate::kit::chart::Press { Box::new(|ui, _| choose(ui, None)) }),
        button("cache-folder", t("choose-folder"))
            .glyph(&icons::FOLDER)
            .on(|ui, tx| {
                let options = crate::files::options("set-cache-folder");
                crate::system::ask_folder(ui, tx, options, |ui, path, _| choose(ui, Some(path)));
            }),
    )
}
