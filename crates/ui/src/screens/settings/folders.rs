//! The folders of the library: which ones, what is in them, whether they answer.
use super::{SettingsScreen, screen};
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, dialog},
    screens::Ctx,
};
use sumiya_core::{Ctl, Error, Event, NoticeLevel, Priority, Result, RootId};
use sumiya_i18n::{number, relative, t, t_args};
use sumiya_library::Root;
use sumiya_services::FolderScan;

#[derive(Default)]
pub struct Folders {
    roots: Option<Vec<(Root, bool)>>,
    failed: Option<Error>,
    /// Books looked at, books in all.
    scan: Option<(u32, u32)>,
    busy: bool,
}
impl Folders {
    pub fn load(&mut self, ui: &Ui, ctx: &Ctx) {
        if self.busy {
            return;
        }
        self.busy = true;
        let (app, page) = (ui.app.clone(), ctx.page);
        let work = async move {
            app.query(|library| {
                Ok(library
                    .roots()?
                    .into_iter()
                    .map(|r| {
                        let there = !r.enabled || sumiya_files::is_dir(&r.path);
                        (r, there)
                    })
                    .collect::<Vec<_>>())
            })
            .await
        };
        ui.work(&ctx.scope, work, move |ui, result, _| {
            ui.with_page::<SettingsScreen, _>(page, |s, _| {
                s.folders.busy = false;
                match result {
                    Ok(roots) => (s.folders.roots, s.folders.failed) = (Some(roots), None),
                    Err(e) => s.folders.failed = Some(e),
                }
            });
        });
    }
    pub fn event(&mut self, ui: &Ui, ctx: &Ctx, event: &Event) {
        match event {
            Event::Scan { done, total } => {
                self.scan = (done < total).then_some((*done, *total));
                if done >= total {
                    self.load(ui, ctx);
                }
            }
            _ if self.roots.is_some() => self.load(ui, ctx),
            _ => {}
        }
    }
}

fn scan(ui: &mut Ui, id: Option<RootId>) {
    let (app, desk) = (ui.app.clone(), ui.desk());
    ui.app.exec().spawn(async move {
        let ctl = Ctl::new(Priority::Adjacent);
        let result = match id {
            Some(id) => app.scan_folder(id, &ctl).await,
            None => app.scan_folders(&ctl).await,
        };
        desk.put(move |ui, _| scanned(ui, result));
    });
}
fn scanned(ui: &mut Ui, result: Result<FolderScan>) {
    // Also after a failure: the folders before it were looked at.
    screen(ui, |s, ui| {
        let ctx = s.ctx.clone();
        s.folders.scan = None;
        s.folders.load(ui, &ctx);
    });
    let scan = match result {
        Ok(scan) => scan,
        Err(e) => return ui.report(&e),
    };
    ui.overlays().toast(
        NoticeLevel::Success,
        t_args("imported-books", &[("count", &scan.added.to_string())]),
    );
    if let Some((path, why)) = scan.failed.first() {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let text = format!(
            "{} {name}: {why}",
            t_args(
                "imported-books-failed",
                &[("count", &scan.failed.len().to_string())]
            )
        );
        ui.overlays().toast(NoticeLevel::Warning, text);
    }
}

pub fn view(s: &SettingsScreen) -> El {
    let c = p();
    let f = &s.folders;
    let mut block = col().w_full().child(
        label(
            t("library-folders-hint"),
            body(12.5, 450.).lh((18. * frame().text).round()),
            c.ink3,
        )
        .w_full()
        .wrap()
        .pt(12.)
        .pb(8.),
    );
    if let Some((done, total)) = f.scan {
        block = block.child(
            col()
                .w_full()
                .py(10.)
                .gap(8.)
                .child(
                    row()
                        .w_full()
                        .gap(10.)
                        .center_y()
                        .child(spinner(15., c.accent_ink))
                        .child(
                            label(t("folders-scanning"), body(13., 540.), c.ink)
                                .grow(1.)
                                .shrink()
                                .wrap(),
                        )
                        .child(label(
                            t_args(
                                "of-total",
                                &[
                                    ("done", &number(done.into())),
                                    ("total", &number(total.into())),
                                ],
                            ),
                            figures(13.5, 500.),
                            c.ink2,
                        )),
                )
                .child(meter(done as f32 / total.max(1) as f32)),
        );
    }
    if let Some(e) = &f.failed {
        block = block.child(
            label(sumiya_i18n::error(e), body(13., 480.), c.danger)
                .w_full()
                .wrap(),
        );
    }
    let roots = f.roots.as_deref().unwrap_or_default();
    for (root, there) in roots {
        let id = root.id;
        let path = sumiya_files::shown(&root.path).display().to_string();
        let name = root
            .path
            .file_name()
            .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
        let mut facts = vec![t_args(
            "folder-books",
            &[("count", &root.books.to_string())],
        )];
        if root.missing > 0 {
            facts.push(t_args(
                "folder-missing",
                &[("count", &root.missing.to_string())],
            ));
        }
        facts.push(match root.scanned {
            _ if !there => t("library-folder-missing").into_owned(),
            Some(at) => t_args("folder-scanned", &[("date", &relative(at))]),
            None => t("folder-never-scanned").into_owned(),
        });
        let key = format!("folder-{id}");
        let open = root.path.clone();
        let gone = root.clone();
        let on = root.enabled;
        let look = crate::system::SHOWS_FOLDERS.then(|| {
            tool(
                format!("{key}-open"),
                &icons::OPEN,
                t("open-folder"),
                move |ui, tx| {
                    crate::screens::downloads::space::open_folder(ui, tx, &open);
                },
            )
        });
        let mobile = frame().phone();
        let mut entry = row().key(key.clone());
        if mobile {
            entry = entry.flex_wrap().justify_end();
        }
        let words = |label: El| {
            if mobile {
                label.w_full().wrap_anywhere()
            } else {
                label.truncate()
            }
        };
        block = block.child(
            entry
                .w_full()
                .min_h((62. * frame().text).round())
                .py(8.)
                .gap(13.)
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line)
                .hover_group()
                .child(
                    icon(
                        if *there {
                            &icons::FOLDER
                        } else {
                            &icons::WARNING
                        },
                        20.,
                    )
                    .color(if *there { c.ink2 } else { c.danger }),
                )
                .child(
                    col()
                        .grow(1.)
                        .shrink()
                        .min_w(if mobile {
                            room() - 2. * gutter(super::MAX) - 33.
                        } else {
                            0.
                        })
                        .gap(2.)
                        .child(words(label(
                            name.clone(),
                            body(13.5, 580.),
                            if on { c.ink } else { c.ink3 },
                        )))
                        .child(if mobile {
                            label(path, body(12., 450.), c.ink3)
                                .w_full()
                                .wrap_anywhere()
                        } else {
                            label(path.clone(), body(12., 450.), c.ink3)
                                .truncate_head()
                                .help_when_truncated(path)
                        })
                        .child(words(label(
                            facts.join(" · "),
                            body(12., 450.),
                            if *there { c.ink3 } else { c.danger },
                        ))),
                )
                .child(
                    tool(
                        format!("{key}-scan"),
                        &icons::REFRESH,
                        t("library-folder-scan"),
                        move |ui, _| scan(ui, Some(id)),
                    )
                    .disabled(!there || !on)
                    .opacity(if *there && on { 1. } else { 0.35 }),
                )
                .children(look)
                .child(tool(
                    format!("{key}-remove"),
                    &icons::CLOSE,
                    t("library-folder-remove"),
                    move |ui, _| {
                        ui.overlays().show(Remove {
                            root: gone.clone(),
                            keep: false,
                        });
                    },
                ))
                .child(switch(format!("{key}-on"), name, on, move |ui, on| {
                    let app = ui.app.clone();
                    ui.act(
                        async move { app.set_root_enabled(id, on).await },
                        |_, (), _| {},
                    );
                })),
        );
    }
    if f.roots.as_ref().is_some_and(Vec::is_empty) {
        block = block.child(
            row().w_full().min_h(52.).center_y().child(
                label(t("folders-none"), body(13., 480.), c.ink2)
                    .shrink()
                    .wrap(),
            ),
        );
    }
    let mut actions = row().w_full().py(14.).gaps(8., 8.).flex_wrap().child(
        button("folder-add", t("library-folder-add"))
            .glyph(&icons::FOLDER_PLUS)
            .on(crate::files::follow),
    );
    if !roots.is_empty() {
        actions = actions.child(
            button("folders-scan", t("folders-scan-all"))
                .quiet()
                .glyph(&icons::REFRESH)
                .busy(f.scan.is_some())
                .on(|ui, _| scan(ui, None)),
        );
    }
    let missing: u32 = roots.iter().map(|(r, _)| r.missing).sum();
    if missing > 0 {
        actions = actions.child(
            button(
                "folders-forget",
                t_args("folders-forget", &[("count", &missing.to_string())]),
            )
            .quiet()
            .glyph(&icons::TRASH)
            .on(move |ui, _| {
                ui.confirm(
                    crate::overlay::Question::new(
                        t_args("dialog-forget-missing", &[("count", &missing.to_string())]),
                        t("dialog-forget-missing-body"),
                        t("remove"),
                        |ui, _| {
                            let app = ui.app.clone();
                            ui.act(
                                async move { app.query(|library| library.forget_missing()).await },
                                |ui, count, _| {
                                    ui.overlays().toast(
                                        NoticeLevel::Success,
                                        t_args(
                                            "folders-forgotten",
                                            &[("count", &count.to_string())],
                                        ),
                                    );
                                },
                            );
                        },
                    )
                    .danger(),
                );
            }),
        );
    }
    block.child(actions)
}

/// A folder is let go, with its titles or without.
struct Remove {
    root: Root,
    /// Its titles stay in the library.
    keep: bool,
}
impl Dialog for Remove {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        dialog(
            "folder-remove",
            t("dialog-remove-folder"),
            480.,
            col()
                .w_full()
                .gap(4.)
                .child(
                    label(
                        sumiya_files::shown(&self.root.path).display().to_string(),
                        mono(12.5).lh((18. * frame().text).round()),
                        p().ink2,
                    )
                    .w_full()
                    .wrap_anywhere(),
                )
                .child(option(
                    t("folder-keep-titles"),
                    t(if self.keep {
                        "folder-keep-hint"
                    } else {
                        "dialog-remove-folder-body"
                    }),
                    switch(
                        "folder-keep",
                        t("folder-keep-titles"),
                        self.keep,
                        |ui, on| {
                            if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                                d.keep = on;
                            }
                        },
                    ),
                )),
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                button("folder-remove-go", t("library-folder-remove"))
                    .danger()
                    .on(|ui, _| {
                        let Some((id, keep)) = ui
                            .overlays()
                            .dialog_mut::<Self>()
                            .map(|d| (d.root.id, d.keep))
                        else {
                            return;
                        };
                        ui.overlays().close_dialog();
                        let app = ui.app.clone();
                        ui.act(
                            async move { app.unfollow_folder(id, !keep).await },
                            |_, (), _| {},
                        );
                    }),
            ],
        )
    }
}
