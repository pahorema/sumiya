//! Repositories: who publishes extensions, and whether the reader trusts them.
use super::{ExtensionsScreen, screen};
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, Item, dialog, dialog_scroll},
};
use rune::TextEdit;
use sumiya_core::{CancellationToken, Ctl, Error, NoticeLevel, Priority, RepoId, Repository};
use sumiya_extensions::RepoPreview;
use sumiya_i18n::{relative, t, t_args};

/// A fingerprint in groups of eight digits, two rows of four: easier to compare by eye.
pub fn fingerprint(hex: &str) -> El {
    let c = p();
    let groups: Vec<String> = hex
        .to_uppercase()
        .as_bytes()
        .chunks(8)
        .map(|g| String::from_utf8_lossy(g).into_owned())
        .collect();
    let per_row = if frame().w < 560. { 2 } else { 4 };
    let whole = hex.to_owned();
    row()
        .key("fingerprint")
        .role("group")
        .label(t("extensions-signature"))
        .w_full()
        .pl(12.)
        .pr(4.)
        .py(8.)
        .gap(8.)
        .center_y()
        .radius(3.)
        .fill(c.bg)
        .border(1., c.line)
        .child(
            col()
                .grow(1.)
                .shrink()
                .gap(4.)
                .children(groups.chunks(per_row).map(|part| {
                    label(
                        part.join(" "),
                        mono(12.5).lh((18. * frame().text).round()),
                        c.ink,
                    )
                    .selectable(true)
                    .wrap()
                })),
        )
        .child(tool(
            "fingerprint-copy",
            &icons::COPY,
            t("copy"),
            move |ui, tx| {
                tx.copy(whole.clone());
                ui.overlays().toast(NoticeLevel::Info, t("copied"));
            },
        ))
}

pub fn refresh_all(ui: &mut Ui) {
    screen(ui, |s, _| s.refreshing = true);
    let app = ui.app.clone();
    let ctl = Ctl::new(Priority::Visible);
    let page = ui.page().key;
    ui.act(
        async move { Ok(app.extensions().refresh_all(&ctl).await) },
        move |ui, done, _| {
            ui.with_page::<ExtensionsScreen, _>(page, |s, _| {
                s.refreshing = false;
                // The moment of the last look changed even if nothing else did.
                s.stale = true;
            });
            let mut good = 0;
            for (_, result) in done {
                match result {
                    Ok(_) => good += 1,
                    Err(e) => ui.report(&e),
                }
            }
            if good > 0 {
                ui.overlays()
                    .toast(NoticeLevel::Success, t("repository-up-to-date"));
            }
        },
    );
}
fn refresh(ui: &mut Ui, id: RepoId) {
    let app = ui.app.clone();
    ui.act(
        async move {
            app.extensions()
                .refresh(id, &Ctl::new(Priority::Visible))
                .await
        },
        |ui, repo, _| {
            screen(ui, |s, _| s.stale = true);
            let text = t_args(
                "repository-now",
                &[
                    ("name", &repo.name),
                    ("count", &repo.extensions.to_string()),
                ],
            );
            ui.overlays().toast(NoticeLevel::Success, text);
        },
    );
}

impl ExtensionsScreen {
    pub(super) fn repositories(&self, width: f32) -> El {
        let c = p();
        let mut list = col().w_full().gap(4.);
        list = list.child(
            row()
                .w_full()
                .pb(12.)
                .gaps(10., 20.)
                .center_y()
                .flex_wrap()
                .justify_between()
                .child(
                    label(
                        t("repository-hint"),
                        body(13.5, 450.).lh((20. * frame().text).round()),
                        c.ink2,
                    )
                    .shrink()
                    .min_w(260.)
                    .max_w(720.)
                    .wrap(),
                )
                .child(
                    button("repository-add", t("repository-add"))
                        .primary()
                        .glyph(&icons::PLUS)
                        .on(AddRepository::open),
                ),
        );
        for repo in &self.repos {
            list = list.child(self.repository_card(repo, width));
        }
        list
    }
    fn repository_card(&self, r: &Repository, width: f32) -> El {
        let c = p();
        let id = r.id;
        let own = self
            .installed
            .iter()
            .filter(|e| e.installed.repo == id)
            .count();
        let mut facts = vec![
            t_args("repository-count", &[("count", &r.extensions.to_string())]),
            t_args("repository-installed", &[("count", &own.to_string())]),
        ];
        if let Some(at) = r.refreshed {
            facts.push(t_args("repository-refreshed", &[("date", &relative(at))]));
        }
        let repo = r.clone();
        let head = row()
            .w_full()
            .gap(10.)
            .center_y()
            .child(
                col()
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .gap(4.)
                    .child(
                        label(
                            if r.name.is_empty() {
                                r.url.clone()
                            } else {
                                r.name.clone()
                            },
                            display(18., 620.),
                            c.ink,
                        )
                        .truncate(),
                    )
                    .child(
                        label(facts.join(" · "), body(12.5, 460.), c.ink2)
                            .w_full()
                            .wrap(),
                    ),
            )
            .child(tool(
                format!("repository-{id}-refresh"),
                &icons::REFRESH,
                t("repository-refresh"),
                move |ui, _| refresh(ui, id),
            ))
            .child(tool(
                format!("repository-{id}-more"),
                &icons::MORE,
                t("more"),
                move |ui, tx| {
                    let at = tx.press_point().map_or((0., 0.), |e| (e.x, e.y));
                    let (first, second) = (repo.clone(), repo.clone());
                    let items = vec![
                        Item::new("repository-copy", t("repository-copy"), move |ui, tx| {
                            tx.copy(first.url.clone());
                            ui.overlays().toast(NoticeLevel::Info, t("copied"));
                        })
                        .glyph(&icons::COPY),
                        Item::rule(),
                        Item::new("repository-remove", t("remove"), move |ui, _| {
                            super::remove::repository(ui, second.clone())
                        })
                        .glyph(&icons::TRASH)
                        .danger(),
                    ];
                    ui.overlays().context_menu(at.0, at.1, items);
                },
            ));
        let print = col()
            .w_full()
            .gap(6.)
            .child(label(t("extensions-signature"), body(12., 520.), c.ink3))
            .child(fingerprint(&r.fingerprint));
        let address = label(r.url.clone(), mono(12.), c.ink3)
            .selectable(true)
            .w_full()
            .wrap_anywhere();
        let mut foot = if width > 860. {
            row().w_full().gap(28.).items_end()
        } else {
            col().w_full().gap(12.)
        };
        foot = foot
            .child(address.grow(1.).shrink())
            .child(if width > 860. { print.w(430.) } else { print });
        col()
            .key(format!("repository-{id}"))
            .w_full()
            .py(16.)
            .gap(12.)
            .border_sides([1., 0., 0., 0.], c.line)
            .child(head)
            .child(foot)
    }
}

/// Adding a repository in two steps: what it says of itself, then the reader's word.
pub struct AddRepository {
    address: TextEdit,
    preview: Option<RepoPreview>,
    failed: Option<Error>,
    busy: bool,
    scope: CancellationToken,
}
impl AddRepository {
    pub fn open(ui: &mut Ui, tx: &mut Tx) {
        ui.overlays().show(Self {
            address: TextEdit::new(""),
            preview: None,
            failed: None,
            busy: false,
            scope: CancellationToken::new(),
        });
        tx.focus_when_shown("repository-address", false);
    }
    fn look(ui: &mut Ui, _: &mut Tx) {
        let Some(d) = ui.overlays().dialog_mut::<Self>() else {
            return;
        };
        let url = d.address.text.trim().to_owned();
        if url.is_empty() || d.busy {
            return;
        }
        d.busy = true;
        d.failed = None;
        let scope = d.scope.clone();
        let app = ui.app.clone();
        let ctl = Ctl::new(Priority::Visible).cancel_with(scope.clone());
        ui.work(
            &scope.clone(),
            async move { app.preview_repository(&url, &ctl).await },
            move |ui, result, _| {
                let Some(d) = ui
                    .overlays()
                    .dialog_mut::<Self>()
                    .filter(|_| !scope.is_cancelled())
                else {
                    return;
                };
                d.busy = false;
                match result {
                    Ok(preview) => d.preview = Some(preview),
                    Err(e) => d.failed = Some(e),
                }
            },
        );
    }
    fn trust(ui: &mut Ui, _: &mut Tx) {
        let Some(d) = ui.overlays().dialog_mut::<Self>() else {
            return;
        };
        let Some(preview) = d.preview.clone().filter(|_| !d.busy) else {
            return;
        };
        d.busy = true;
        d.failed = None;
        let scope = d.scope.clone();
        let app = ui.app.clone();
        let name = preview.name.clone();
        let ctl = Ctl::new(Priority::Visible).cancel_with(scope.clone());
        ui.work(
            &scope.clone(),
            async move { app.add_repository(&preview, &ctl).await },
            move |ui, result, _| {
                let Some(d) = ui
                    .overlays()
                    .dialog_mut::<Self>()
                    .filter(|_| !scope.is_cancelled())
                else {
                    return;
                };
                if let Err(e) = result {
                    d.busy = false;
                    d.failed = Some(e);
                    return;
                }
                ui.overlays().close_dialog();
                ui.overlays().toast(
                    NoticeLevel::Success,
                    t_args("repository-added", &[("name", &name)]),
                );
                if *ui.route() == crate::Route::Extensions {
                    screen(ui, |s, _| s.tab = super::Tab::Available);
                } else {
                    ui.start(crate::Route::Extensions);
                }
            },
        );
    }
}
impl Dialog for AddRepository {
    fn dismiss(&mut self, _: &mut Ui) -> bool {
        if !frame().mobile {
            return true;
        }
        if self.busy {
            return self.preview.is_none();
        }
        self.failed = None;
        self.preview.take().is_none()
    }
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let words = |text: Cow<'static, str>| {
            label(
                text,
                body(13.5, 450.).lh((20. * frame().text).round()),
                c.ink2,
            )
            .w_full()
            .wrap()
        };
        let mut content = col().w_full().gap(14.);
        let cancel = button("dismiss", t("cancel")).quiet().on(|ui, _| {
            ui.dismiss();
        });
        let mut actions = vec![cancel];
        let title;
        match &self.preview {
            None => {
                title = t("repository-add");
                content =
                    content
                        .child(words(t("repository-add-text")))
                        .child(row().w_full().child(field(
                            Field {
                                key: "repository-address",
                                glyph: Some(&icons::GLOBE),
                                hint: t("repository-address"),
                                edit: &self.address,
                            },
                            |ui: &mut Ui| {
                                ui.overlays().dialog_mut::<Self>().map(|d| &mut d.address)
                            },
                            |ui, _| {
                                if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                                    // Never show the certificate for an address the reader
                                    // has already replaced while waiting for the preview.
                                    if d.busy {
                                        d.scope.cancel();
                                        d.scope = CancellationToken::new();
                                        d.busy = false;
                                    }
                                    d.failed = None;
                                }
                            },
                            Self::look,
                        )));
                actions.push(
                    button("confirm", t("continue"))
                        .primary()
                        .busy(self.busy)
                        .disabled(self.busy || self.address.text.trim().is_empty())
                        .on(Self::look),
                );
            }
            Some(r) if r.known.is_some() => {
                title = t("repository-known");
                content = content.child(words(
                    t_args("repository-known-text", &[("name", &r.name)]).into(),
                ));
            }
            Some(r) => {
                title = t("repository-trust");
                let mut facts = vec![
                    (t("name"), r.name.clone()),
                    (
                        t("repository-offers"),
                        t_args(
                            "repository-offers-value",
                            &[
                                ("extensions", &r.extensions.to_string()),
                                ("sources", &r.sources.to_string()),
                            ],
                        ),
                    ),
                ];
                if let Some(site) = &r.website {
                    facts.push((t("repository-site"), site.clone()));
                }
                content = content
                    .child(super::super::sources::facts_table(facts))
                    .child(words(t("repository-trust-text")))
                    .child(fingerprint(&r.fingerprint))
                    .child(words(t("repository-trust-more")));
                actions.insert(
                    1,
                    button("repository-back", t("back"))
                        .disabled(self.busy)
                        .on(|ui, tx| {
                            if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                                d.preview = None;
                                d.failed = None;
                            }
                            tx.focus_when_shown("repository-address", false);
                        }),
                );
                actions.push(
                    button("confirm", t("repository-trust-yes"))
                        .primary()
                        .glyph(&icons::SHIELD)
                        .busy(self.busy)
                        .disabled(self.busy)
                        .on(Self::trust),
                );
            }
        }
        if let Some(e) = &self.failed {
            content = content.child(note(
                "repository-failed",
                &icons::WARNING,
                sumiya_i18n::error(e),
                None,
            ));
        }
        if frame().mobile {
            let action = (actions.len() > 1).then(|| actions.pop().unwrap());
            return crate::overlay::form("repository-add-dialog", title, content, action);
        }
        let content = if self.preview.is_some() {
            dialog_scroll("repository-preview-scroll", content).key("repository-preview")
        } else {
            content.key("repository-input")
        };
        dialog("repository-add-dialog", title, 580., content, actions)
    }
}
impl Drop for AddRepository {
    fn drop(&mut self) {
        self.scope.cancel();
    }
}
