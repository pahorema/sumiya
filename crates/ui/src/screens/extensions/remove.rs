//! Taking away an extension or a repository, with what follows said beforehand.
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, dialog},
};
use sumiya_core::{Ctl, NoticeLevel, PackageName, Priority, Repository};
use sumiya_extensions::{Installed, Removal};
use sumiya_i18n::{bytes, t, t_args};

struct Uninstall {
    package: PackageName,
    name: String,
    /// Settings, cookies and temporary files.
    data: u64,
    code: u64,
    all: bool,
}
pub fn extension(ui: &mut Ui, e: &Installed) {
    ui.overlays().show(Uninstall {
        package: e.package.clone(),
        name: e.name.clone(),
        data: e.data_bytes,
        code: e.code_bytes,
        all: false,
    });
}
impl Uninstall {
    fn run(ui: &mut Ui, _: &mut Tx) {
        let Some(d) = ui.overlays().dialog_mut::<Self>() else {
            return;
        };
        let (package, name) = (d.package.clone(), d.name.clone());
        let removal = if d.all {
            Removal::Everything
        } else {
            Removal::KeepSettings
        };
        ui.overlays().close_dialog();
        let app = ui.app.clone();
        ui.act(
            async move {
                app.extensions()
                    .uninstall(&package, removal, &Ctl::new(Priority::Visible))
                    .await
            },
            move |ui, (), _| {
                ui.with::<super::ExtensionsScreen, _>(|s, _| s.open = None);
                ui.overlays().toast(
                    NoticeLevel::Success,
                    t_args("extension-removed", &[("name", &name)]),
                );
            },
        );
    }
}
/// One of two answers, with its explanation.
fn answer(
    key: &'static str,
    title: Cow<'static, str>,
    text: Cow<'static, str>,
    on: bool,
    pick: impl Fn(&mut Ui) + 'static,
) -> El {
    let c = p();
    row()
        .key(key)
        .role("radio")
        .label(title.clone())
        .checked(on)
        .focusable(true)
        .w_full()
        .padding(12.)
        .gap(12.)
        .items_start()
        .radius(4.)
        .fill(if on {
            c.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .border(1., if on { c.accent_ink.alpha(0.55) } else { c.line })
        .hover(c.hover)
        .cursor(Cursor::Pointer)
        .child(
            row()
                .size(18., 18.)
                .mt(1.)
                .center()
                .radius(9.)
                .border(1.5, if on { c.accent } else { c.line_strong })
                .children(on.then(|| el().size(8., 8.).radius(4.).fill(c.accent))),
        )
        .child(
            col()
                .grow(1.)
                .shrink()
                .gap(3.)
                .child(label(title, body(13.5, 600.), c.ink).w_full().wrap())
                .child(
                    label(
                        text,
                        body(12.5, 450.).lh((18. * frame().text).round()),
                        c.ink2,
                    )
                    .w_full()
                    .wrap(),
                ),
        )
        .on_press(pick)
}
impl Dialog for Uninstall {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let set = |all: bool| {
            move |ui: &mut Ui| {
                if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                    d.all = all;
                }
            }
        };
        let content = col()
            .w_full()
            .gap(14.)
            .child(
                label(
                    t("extension-remove-text"),
                    body(13.5, 450.).lh((20. * frame().text).round()),
                    c.ink2,
                )
                .w_full()
                .wrap(),
            )
            .child(
                col()
                    .role("radiogroup")
                    .label(t("extension-remove-what"))
                    .w_full()
                    .gap(8.)
                    .child(answer(
                        "removal-keep",
                        t("extension-remove-keep"),
                        t_args("extension-remove-keep-text", &[("size", &bytes(self.code))]).into(),
                        !self.all,
                        set(false),
                    ))
                    .child(answer(
                        "removal-all",
                        t("extension-remove-all"),
                        t_args(
                            "extension-remove-all-text",
                            &[("size", &bytes(self.code + self.data))],
                        )
                        .into(),
                        self.all,
                        set(true),
                    )),
            );
        dialog(
            "uninstall",
            t_args("dialog-remove-extension", &[("name", &self.name)]),
            500.,
            content,
            vec![
                button("dismiss", t("cancel"))
                    .quiet()
                    .on(|ui, _| {
                        ui.dismiss();
                    })
                    .autofocus(),
                button("confirm", t("uninstall")).danger().on(Self::run),
            ],
        )
    }
}

struct Forget {
    repo: Repository,
    /// Names of the extensions that came from it.
    own: Vec<String>,
}
pub fn repository(ui: &mut Ui, repo: Repository) {
    let own = ui
        .screen::<super::ExtensionsScreen>()
        .map(|s| {
            s.installed
                .iter()
                .filter(|e| e.installed.repo == repo.id)
                .map(|e| e.installed.name.clone())
                .collect()
        })
        .unwrap_or_default();
    ui.overlays().show(Forget { repo, own });
}
impl Dialog for Forget {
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
        let mut content = col().w_full().gap(12.);
        content = if self.own.is_empty() {
            content.child(words(t("repository-remove-unused")))
        } else {
            const NAMED: usize = 8;
            let mut names = self
                .own
                .iter()
                .take(NAMED)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            if self.own.len() > NAMED {
                names = t_args(
                    "list-and-more",
                    &[
                        ("list", &names),
                        ("count", &(self.own.len() - NAMED).to_string()),
                    ],
                );
            }
            content
                .child(words(
                    t_args(
                        "repository-remove-used",
                        &[("count", &self.own.len().to_string())],
                    )
                    .into(),
                ))
                .child(
                    label(
                        names,
                        body(13., 560.).lh((19. * frame().text).round()),
                        c.ink,
                    )
                    .w_full()
                    .wrap(),
                )
                .child(words(t("repository-remove-stay")))
        };
        dialog(
            "repository-remove-dialog",
            t_args("dialog-remove-repository", &[("name", &self.repo.name)]),
            500.,
            content,
            vec![
                button("dismiss", t("cancel"))
                    .quiet()
                    .on(|ui, _| {
                        ui.dismiss();
                    })
                    .autofocus(),
                button(
                    "confirm",
                    t(if self.own.is_empty() {
                        "remove"
                    } else {
                        "repository-remove-both"
                    }),
                )
                .danger()
                .on(|ui, _| {
                    let Some(d) = ui.overlays().dialog::<Self>() else {
                        return;
                    };
                    let (id, name) = (d.repo.id, d.repo.name.clone());
                    ui.overlays().close_dialog();
                    let app = ui.app.clone();
                    ui.act(
                        async move { app.remove_repository(id).await },
                        move |ui, (), _| {
                            ui.overlays().toast(
                                NoticeLevel::Success,
                                t_args("repository-removed", &[("name", &name)]),
                            );
                        },
                    );
                }),
            ],
        )
    }
}
