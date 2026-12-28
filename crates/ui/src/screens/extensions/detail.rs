//! Everything about one extension, beside the list.
use super::{
    ExtensionsScreen, Install, Open, install, progress, remove, repos::fingerprint, screen, speech,
    waits, warning_tag,
};
use crate::{
    Route, Ui,
    kit::*,
    overlay::Question,
    screens::{
        online::{barrier, health},
        sources::{emblem, facts_table, isolation_words},
    },
};
use sumiya_core::{Ctl, NoticeLevel, PackageName, Priority, RepoId, SourceId};
use sumiya_extensions::{Available, ContentWarning};
use sumiya_i18n::{bytes, date, language_name, t, t_args};
use sumiya_services::online::{Extension, Isolation};

/// Sources listed before "more".
const FEW: usize = 12;

impl ExtensionsScreen {
    pub(super) fn measure(&mut self, ui: &mut Ui) {
        self.measured = false;
        let Some(target) = self.open.clone() else {
            return;
        };
        let Some(row) = self.installed.iter().find(|row| match &target {
            Open::Installed(package) => row.installed.package == *package,
            Open::Offer(repo, package) => {
                row.installed.package == *package && row.installed.repo == *repo
            }
        }) else {
            return;
        };
        let (package, version) = (row.installed.package.clone(), row.installed.version);
        let (app, page) = (ui.app.clone(), self.ctx.page);
        ui.work(
            &self.ctx.scope,
            async move { app.extension_size(package).await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    if s.open.as_ref() != Some(&target) {
                        return;
                    }
                    let package = match &target {
                        Open::Installed(package) | Open::Offer(_, package) => package,
                    };
                    if let Some(row) = s
                        .installed
                        .iter_mut()
                        .find(|e| e.installed.package == *package && e.installed.version == version)
                    {
                        match result {
                            Ok((code, data)) => {
                                row.installed.code_bytes = code;
                                row.installed.data_bytes = data;
                                s.measured = true;
                            }
                            Err(error) => s.failed = Some(error),
                        }
                    }
                });
            },
        );
    }

    pub(super) fn detail(&self, ui: &Ui, target: &Open, width: f32) -> Option<El> {
        let c = p();
        let package = match target {
            Open::Installed(package) | Open::Offer(_, package) => package,
        };
        let own = self
            .installed
            .iter()
            .find(|e| e.installed.package == *package);
        let (repo, name, content) = match own {
            Some(e) if !matches!(target, Open::Offer(repo, _) if *repo != e.installed.repo) => (
                e.installed.repo,
                e.installed.name.clone(),
                self.of_installed(ui, e),
            ),
            _ => {
                let a = target.offer(&self.offers)?;
                (a.repo, a.name.clone(), self.of_offer(ui, a, own.is_some()))
            }
        };
        if frame().mobile {
            return Some(
                Sheet::new(
                    name,
                    scroller(
                        format!("detail-{repo}-{package}"),
                        content.key("extension-detail"),
                    ),
                )
                .back(|ui, _| screen(ui, |s, _| s.open = None))
                .build(),
            );
        }
        Some(
            col()
                .key("extension-detail")
                .role("region")
                .label(name)
                .w(width)
                .h_full()
                .fill(c.bg)
                .border_sides([0., 0., 0., 1.], c.line)
                .child(scroller(format!("detail-{repo}-{package}"), content)),
        )
    }
    fn head(
        &self,
        name: &str,
        icon_url: Option<&str>,
        line: String,
        warning: ContentWarning,
    ) -> El {
        let c = p();
        row()
            .w_full()
            .gap(14.)
            .items_start()
            .child(emblem(&self.art, icon_url, name, 56.))
            .child(
                col()
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .gap(5.)
                    .pt(3.)
                    .children((!frame().mobile).then(|| {
                        label(name.to_owned(), display(22., 640.), c.ink)
                            .role("heading")
                            .level(2)
                            .w_full()
                            .wrap()
                            .max_lines(3)
                    }))
                    .child(
                        row()
                            .w_full()
                            .gaps(6., 8.)
                            .center_y()
                            .flex_wrap()
                            .child(label(line, body(12.5, 460.), c.ink2))
                            .children(warning_tag(warning)),
                    ),
            )
            .children((!frame().mobile).then(|| {
                tool("detail-close", &icons::CLOSE, t("close"), |ui, _| {
                    screen(ui, |s, _| s.open = None)
                })
            }))
    }

    fn of_offer(&self, ui: &Ui, a: &Available, other_owner: bool) -> El {
        let c = p();
        let (repo, package) = (a.repo, a.package.clone());
        let action = match ui.app.installing(&a.package) {
            Some(now) => row().w_full().child(progress(now, &a.package, 600.)),
            None if other_owner => note(
                "detail-owner",
                &icons::INFO,
                t("error-extension-owner"),
                None,
            ),
            None if a.supported => button("detail-install", t("install"))
                .primary()
                .glyph(&icons::DOWNLOAD)
                .wide()
                .disabled(barrier(ui).is_some())
                .on(move |ui, _| install(ui, repo, package.clone(), Install::New)),
            None => note(
                "detail-unsupported",
                &icons::WARNING,
                t("extensions-unsupported"),
                None,
            ),
        };
        let mut content = col()
            .w_full()
            .padding(20.)
            .gap(18.)
            .child(self.head(
                &a.name,
                a.icon.as_deref(),
                t_args("about-version", &[("version", &a.version_name)]),
                a.warning,
            ))
            .child(action)
            .child(
                label(
                    t("extension-install-text"),
                    body(12.5, 450.).lh((18.5 * frame().text).round()),
                    c.ink3,
                )
                .w_full()
                .wrap(),
            );
        content = content
            .children(adult_words(a.warning))
            .child(self.offered_sources(a))
            .child(self.signed(a.repo));
        content.child(facts_table(vec![
            (t("extension-package"), a.package.to_string()),
            (t("extension-interface"), a.library.clone()),
        ]))
    }
    fn offered_sources(&self, a: &Available) -> El {
        let c = p();
        let list = a.sources.iter().take(FEW).map(|s| {
            row()
                .w_full()
                .min_h((32. * frame().text).round())
                .gap(10.)
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line)
                .child(
                    label(s.name.clone(), body(13., 540.), c.ink)
                        .grow(1.)
                        .shrink()
                        .wrap_anywhere(),
                )
                .child(label(language_name(&s.language), body(12.5, 460.), c.ink3).nowrap())
        });
        let mut block = col()
            .w_full()
            .child(self::title("nav-sources"))
            .children(list);
        if a.sources.len() > FEW {
            let codes = a.sources.iter().skip(FEW).map(|s| s.language.as_str());
            let rest = t_args(
                "filter-more",
                &[("count", &(a.sources.len() - FEW).to_string())],
            );
            block = block.child(
                label(
                    format!("{rest}: {}", speech(codes)),
                    body(12.5, 460.),
                    c.ink3,
                )
                .w_full()
                .wrap()
                .pt(8.),
            );
        }
        block
    }
    /// Who signed it, to compare with what was accepted.
    fn signed(&self, repo: RepoId) -> El {
        let c = p();
        let mut block = col().w_full().gap(8.).child(title("extension-origin"));
        if let Some(r) = self.repository(repo) {
            block = block
                .child(
                    label(
                        t_args("extension-signed-by", &[("repository", &r.name)]),
                        body(12.5, 450.).lh((18.5 * frame().text).round()),
                        c.ink2,
                    )
                    .w_full()
                    .wrap(),
                )
                .child(fingerprint(&r.fingerprint));
        }
        block
    }

    fn of_installed(&self, ui: &Ui, e: &Extension) -> El {
        let c = p();
        let i = &e.installed;
        let mut content = col().w_full().padding(20.).gap(18.).child(self.head(
            &i.name,
            e.icon.as_deref(),
            t_args("about-version", &[("version", &i.version_name)]),
            i.warning,
        ));
        if let Some(now) = ui.app.installing(&i.package) {
            content = content.child(progress(now, &i.package, 600.));
        } else if waits(e)
            && let Some(new) = &i.update
        {
            let (repo, package) = (i.repo, i.package.clone());
            content = content.child(
                button(
                    "detail-update",
                    t_args("extension-update-to", &[("version", &new.version_name)]),
                )
                .primary()
                .glyph(&icons::REFRESH)
                .wide()
                .disabled(barrier(ui).is_some())
                .on(move |ui, _| install(ui, repo, package.clone(), Install::Update)),
            );
        }
        if !e.offered {
            content = content.child(note(
                "detail-obsolete",
                &icons::INFO,
                t("extension-obsolete-text"),
                None,
            ));
        }
        content = content
            .children(adult_words(i.warning))
            .child(self.own_sources(e));

        let package = i.package.clone();
        let flag = |run: fn(&mut Ui, PackageName, bool)| {
            let package = package.clone();
            move |ui: &mut Ui, on: bool| run(ui, package.clone(), on)
        };
        content = content.child(
            col()
                .w_full()
                .child(title("options"))
                .child(option(
                    t("extension-enabled"),
                    t("extension-enabled-hint"),
                    switch(
                        "detail-enabled",
                        t("extension-enabled"),
                        i.enabled,
                        flag(|ui, package, on| {
                            let app = ui.app.clone();
                            ui.act(
                                async move {
                                    app.extensions()
                                        .set_enabled(&package, on, &Ctl::new(Priority::Visible))
                                        .await
                                },
                                |_, (), _| {},
                            );
                        }),
                    ),
                ))
                .child(option(
                    t("extension-pinned"),
                    t(if ui.settings().updates.extensions {
                        "extension-pinned-hint"
                    } else {
                        "extension-pinned-hint-manual"
                    }),
                    switch(
                        "detail-pinned",
                        t("extension-pinned"),
                        i.pinned,
                        flag(|ui, package, on| {
                            let app = ui.app.clone();
                            ui.act(
                                async move {
                                    app.extensions()
                                        .set_pinned(&package, on, &Ctl::new(Priority::Visible))
                                        .await
                                },
                                |_, (), _| {},
                            );
                        }),
                    ),
                )),
        );
        content = content.child(self.confinement(ui, e));
        if let Some(old) = &i.previous {
            let (package, version) = (i.package.clone(), old.version_name.clone());
            let name = i.name.clone();
            content = content.child(
                col()
                    .w_full()
                    .gap(8.)
                    .child(title("extension-previous-title"))
                    .child(
                        label(
                            t_args("extension-previous-text", &[("version", &version)]),
                            body(12.5, 450.).lh((18.5 * frame().text).round()),
                            c.ink2,
                        )
                        .w_full()
                        .wrap(),
                    )
                    .child(
                        row().child(
                            button(
                                "detail-back",
                                t_args("extension-go-back", &[("version", &version)]),
                            )
                            .glyph(&icons::RESTORE)
                            .on(move |ui, _| {
                                let (package, name, version) =
                                    (package.clone(), name.clone(), version.clone());
                                ui.confirm(Question::new(
                                    t_args(
                                        "extension-go-back-title",
                                        &[("name", &name), ("version", &version)],
                                    ),
                                    t("extension-go-back-text"),
                                    t("extension-go-back-yes"),
                                    move |ui, _| {
                                        let app = ui.app.clone();
                                        ui.act(
                                            async move {
                                                app.extensions()
                                                    .roll_back(
                                                        &package,
                                                        &Ctl::new(Priority::Visible),
                                                    )
                                                    .await
                                            },
                                            |ui, now, _| {
                                                let text = t_args(
                                                    "extension-went-back",
                                                    &[
                                                        ("name", &now.name),
                                                        ("version", &now.version_name),
                                                    ],
                                                );
                                                ui.overlays().toast(NoticeLevel::Success, text);
                                            },
                                        );
                                    },
                                ));
                            }),
                        ),
                    ),
            );
        }
        let mut facts = Vec::new();
        if self.measured {
            facts.push((
                t("extension-space"),
                t_args(
                    "extension-space-value",
                    &[
                        ("code", &bytes(i.code_bytes)),
                        ("data", &bytes(i.data_bytes)),
                    ],
                ),
            ));
        }
        if let Some(at) = i.installed {
            facts.push((t("extension-installed-on"), date(at)));
        }
        facts.push((t("extension-package"), i.package.to_string()));
        if !i.library.is_empty() {
            facts.push((t("extension-interface"), i.library.clone()));
        }
        let own = i.clone();
        content
            .child(self.signed(i.repo))
            .child(
                col()
                    .w_full()
                    .child(title("details"))
                    .child(facts_table(facts)),
            )
            .child(
                row().w_full().pt(4.).child(
                    button("detail-remove", t("uninstall"))
                        .danger()
                        .disabled(!self.measured)
                        .glyph(&icons::TRASH)
                        .on(move |ui, _| remove::extension(ui, &own)),
                ),
            )
    }
    fn own_sources(&self, e: &Extension) -> El {
        let c = p();
        let list = e.installed.sources.iter().map(|s| {
            let id: SourceId = s.id;
            row()
                .key(format!("detail-source-{id}"))
                .role("link")
                .label(format!("{}, {}", s.name, language_name(&s.language)))
                .focusable(true)
                .w_full()
                .min_h((36. * frame().text).round().max(touch(0., 48.)))
                .press(c.press)
                .px(6.)
                .gap(10.)
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line)
                .hover(c.hover)
                .cursor(Cursor::Pointer)
                .child(health::dot(health::Verdict::of(&s.health)).help(health::line(&s.health)))
                .child(
                    label(
                        s.name.clone(),
                        body(13., 560.),
                        if s.enabled { c.ink } else { c.ink3 },
                    )
                    .grow(1.)
                    .shrink()
                    .wrap_anywhere(),
                )
                .child(label(language_name(&s.language), body(12.5, 460.), c.ink3).nowrap())
                .child(icon(&icons::NEXT, 13.).color(c.ink3))
                .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                    if tx.mods().cmd {
                        ui.open_tab(Route::Source(id), false)
                    } else {
                        ui.go(Route::Source(id))
                    }
                })
        });
        col().w_full().child(title("nav-sources")).children(list)
    }
    /// What it can reach, in plain words, and the one thing the reader may add.
    fn confinement(&self, ui: &Ui, e: &Extension) -> El {
        let c = p();
        let i = &e.installed;
        let strongest = ui.app.extensions().pool().isolation();
        let now = if i.this_computer && strongest == Isolation::Container {
            Isolation::LowIntegrity
        } else {
            strongest
        };
        let package = i.package.clone();
        let words = |text: Cow<'static, str>| {
            label(
                text,
                body(12.5, 450.).lh((18.5 * frame().text).round()),
                c.ink2,
            )
            .w_full()
            .wrap()
        };
        col()
            .w_full()
            .gap(8.)
            .child(title("extension-permissions"))
            .child(words(isolation_words(now)))
            .child(words(t("isolation-network")))
            .child(option(
                t("extension-this-computer"),
                t("extension-this-computer-hint"),
                switch(
                    "detail-this-computer",
                    t("extension-this-computer"),
                    i.this_computer,
                    move |ui, on| {
                        let package = package.clone();
                        if on {
                            ui.confirm(Question::new(
                                t("extension-this-computer-title"),
                                t("extension-this-computer-text"),
                                t("extension-this-computer-yes"),
                                move |ui, _| allow(ui, package, true),
                            ));
                        } else {
                            allow(ui, package, false);
                        }
                    },
                ),
            ))
    }
}
fn allow(ui: &mut Ui, package: PackageName, on: bool) {
    let app = ui.app.clone();
    ui.act(
        async move {
            app.extensions()
                .allow_this_computer(&package, on, &Ctl::new(Priority::Visible))
                .await
        },
        |_, (), _| {},
    );
}

fn title(key: &'static str) -> El {
    let c = p();
    label(t(key), display(15.5, 620.), c.ink)
        .role("heading")
        .level(3)
        .w_full()
        .pb(2.)
}
fn adult_words(w: ContentWarning) -> Option<El> {
    let key = match w {
        ContentWarning::Adult => "extension-adult",
        ContentWarning::Mixed => "extensions-mixed",
        _ => return None,
    };
    Some(note("detail-adult", &icons::INFO, t(key), None))
}
