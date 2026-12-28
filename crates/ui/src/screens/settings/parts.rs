//! The parts that are installed only when wanted: what each one is for, how much room it
//! takes, whose it is, and its state.
use super::{SettingsScreen, screen};
use crate::{Ui, kit::*, overlay::Question, screens::Ctx};
use sumiya_core::{ComponentPhase, Ctl, NoticeLevel, Priority};
use sumiya_i18n::{bytes, t, t_args};
use sumiya_services::{PartState, PartStatus};

#[derive(Default)]
pub struct Parts {
    list: Option<Vec<PartStatus>>,
    /// Bytes of downloads that did not end.
    leftovers: u64,
    checking: Option<String>,
}
impl Parts {
    pub fn load(&mut self, ui: &Ui, ctx: &Ctx) {
        let (app, page) = (ui.app.clone(), ctx.page);
        let work = async move {
            app.wait_for_graphics().await?;
            let ctl = Ctl::new(Priority::Visible);
            let parts = app.components().clone();
            let list = app.exec().disk(&ctl, move || Ok(parts.status())).await?;
            Ok((list, app.components().space(&ctl).await?.downloads))
        };
        ui.work(
            &ctx.scope,
            work,
            move |ui, result: sumiya_core::Result<_>, _| {
                ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                    Ok((list, left)) => (s.parts.list, s.parts.leftovers) = (Some(list), left),
                    Err(e) => ui.report(&e),
                });
            },
        );
    }
}
fn reload(ui: &mut Ui) {
    screen(ui, |s, ui| {
        let ctx = s.ctx.clone();
        s.parts.load(ui, &ctx);
    });
}

fn install(ui: &mut Ui, id: String) {
    let app = ui.app.clone();
    ui.act(
        async move { app.install_component(&id).await },
        |_, (), _| {},
    );
}
fn remove(ui: &mut Ui, id: String, name: &str, size: u64) {
    let body = t_args("dialog-remove-component-body", &[("size", &bytes(size))]);
    let question = Question::new(
        t_args("dialog-remove-component", &[("name", name)]),
        body,
        t("remove"),
        move |ui, _| {
            let app = ui.app.clone();
            ui.act(
                async move { app.remove_component(&id).await },
                |_, (), _| {},
            );
        },
    );
    ui.confirm(question.danger());
}
fn verify(ui: &mut Ui, id: String) {
    let page = ui.page().key;
    screen(ui, |s, _| s.parts.checking = Some(id.clone()));
    let (app, desk) = (ui.app.clone(), ui.desk());
    ui.app.exec().spawn(async move {
        let result = app
            .components()
            .verify(&id, &Ctl::new(Priority::Visible))
            .await;
        desk.put(move |ui, _| {
            ui.with_page::<SettingsScreen, _>(page, |s, _| s.parts.checking = None);
            match result {
                Ok(found) if found.damaged.is_empty() => {
                    ui.overlays().toast(
                        NoticeLevel::Success,
                        t_args("component-intact", &[("count", &found.files.to_string())]),
                    );
                }
                Ok(found) => {
                    let text = t_args(
                        "component-damaged",
                        &[("count", &found.damaged.len().to_string())],
                    );
                    ui.overlays().toast_with(
                        NoticeLevel::Warning,
                        text,
                        t("component-again"),
                        move |ui, _| install(ui, id.clone()),
                    );
                }
                Err(e) => ui.report(&e),
            }
        });
    });
}

pub(super) fn settled(phase: &ComponentPhase) -> bool {
    matches!(
        phase,
        ComponentPhase::Ready | ComponentPhase::Removed | ComponentPhase::Failed(_)
    )
}
/// A byte count only makes sense during a download of known size.
pub(super) fn progress(phase: &ComponentPhase) -> Option<(Cow<'static, str>, Option<f32>)> {
    Some(match phase {
        ComponentPhase::Downloading { total: 0, .. } => (t("online-preparing"), None),
        ComponentPhase::Downloading { bytes: done, total } => (
            t_args(
                "component-downloading",
                &[("done", &bytes(*done)), ("total", &bytes(*total))],
            )
            .into(),
            Some(*done as f32 / *total as f32),
        ),
        ComponentPhase::Verifying => (t("component-verifying"), None),
        ComponentPhase::Installing => (t("component-installing"), None),
        _ => return None,
    })
}
/// The size of a signed package may not be known until its list arrives.
pub(super) fn install_label(download: u64) -> Cow<'static, str> {
    if download == 0 {
        t("install")
    } else {
        t_args("component-install-now", &[("size", &bytes(download))]).into()
    }
}

/// On Android every dependency has one choice and all are direct: the
/// translation parts list both the engine and recognition.
pub(super) fn download(part: &PartStatus, all: &[PartStatus]) -> u64 {
    if !cfg!(target_os = "android") {
        return part.download;
    }
    part.download
        + all
            .iter()
            .filter(|p| {
                p.state == PartState::Missing && part.depends.iter().any(|d| d.contains(&p.id))
            })
            .map(|p| p.download)
            .sum::<u64>()
}

fn part(s: &SettingsScreen, ui: &Ui, x: &PartStatus, list: &[PartStatus]) -> El {
    let c = p();
    let id = &x.id;
    let name = t(&x.title).into_owned();
    let phase = ui.app.component_phase(id);
    let running = phase.as_ref().and_then(progress);
    let (mark, ink, mut state) = match (&phase, &x.state) {
        (Some(ComponentPhase::Failed(e)), PartState::Missing | PartState::Outdated) => {
            (&icons::WARNING, c.danger, sumiya_i18n::error(e))
        }
        (_, PartState::Installed) => (
            &icons::CHECK,
            c.success,
            t("component-installed").into_owned(),
        ),
        (_, PartState::Bundled) => (
            &icons::CHECK,
            c.success,
            t("component-bundled").into_owned(),
        ),
        (_, PartState::Outdated) => (
            &icons::REFRESH,
            c.accent_ink,
            t("component-update").into_owned(),
        ),
        (_, PartState::Missing) => (
            &icons::COMPONENTS,
            c.ink3,
            t("component-missing").into_owned(),
        ),
        (_, PartState::Incompatible(why)) => (&icons::INFO, c.ink3, t(why).into_owned()),
    };
    state = format!(
        "{state} · {}",
        t_args("component-size", &[("size", &bytes(x.size))])
    );
    if let Some(version) = &x.installed {
        state = format!("{state} · {version}");
    }
    let mut actions = row().gaps(6., 6.).flex_wrap().center_y();
    if running.is_some() {
        actions = actions.child(spinner(18., c.accent_ink));
    } else {
        // An older version, or a part left after changing graphics cards, still
        // belongs to the reader and can be removed. Bundled files do not.
        if x.installed.is_some() {
            let checking = s.parts.checking.as_deref() == Some(id.as_str());
            let (check, gone, called, size) = (id.clone(), id.clone(), name.clone(), x.size);
            actions = actions
                .child(
                    button(format!("{id}-verify"), t("component-check"))
                        .quiet()
                        .busy(checking)
                        .disabled(s.parts.checking.is_some())
                        .on(move |ui, _| verify(ui, check.clone())),
                )
                .child(
                    button(format!("{id}-remove"), t("remove"))
                        .quiet()
                        .disabled(checking)
                        .on(move |ui, _| remove(ui, gone.clone(), &called, size)),
                );
        }
        if matches!(x.state, PartState::Missing | PartState::Outdated) {
            let wanted = id.clone();
            let size = download(x, list);
            let face = button(format!("{id}-install"), install_label(size))
                .glyph(&icons::DOWNLOAD)
                .disabled(s.parts.checking.as_deref() == Some(id.as_str()));
            let face = if x.recommended { face.primary() } else { face };
            actions = actions.child(face.on(move |ui, _| install(ui, wanted.clone())));
        }
    }
    let licence = x.licence.url.clone();
    let mut words = col()
        .grow(1.)
        .shrink()
        .min_w(230.)
        .gap(3.)
        .child(label(name, body(14., 600.), c.ink).wrap())
        .child(
            label(
                t(&format!("{}-text", x.title)),
                body(12.5, 450.).lh((18. * frame().text).round()),
                c.ink3,
            )
            .w_full()
            .wrap(),
        )
        .child(
            row()
                .gaps(2., 7.)
                .center_y()
                .flex_wrap()
                .child(icon(mark, 13.).color(ink))
                .child(label(state, body(12., 480.), c.ink2).wrap().shrink())
                .children((!licence.is_empty()).then(|| {
                    link(
                        format!("{id}-licence"),
                        t_args("component-licence", &[("licence", &x.licence.name)]),
                        licence,
                    )
                })),
        );
    if let Some((text, fraction)) = running {
        words = words
            .children(fraction.map(|f| el().w_full().pt(5.).child(meter(f))))
            .child(label(text, figures(12.5, 500.), c.ink2).wrap());
    }
    row()
        .key(format!("part-{id}"))
        .w_full()
        .py(12.)
        .gaps(10., 20.)
        .center_y()
        .flex_wrap()
        .border_sides([0., 0., 1., 0.], c.line)
        .child(words)
        .child(actions)
}
/// Words that open a page in the browser.
pub fn link(key: String, text: String, address: String) -> El {
    let c = p();
    row()
        .key(key)
        .role("link")
        .label(text.clone())
        .focusable(true)
        .min_h(touch(0., 48.))
        .min_w(touch(0., 48.))
        .shrink()
        .press(c.press)
        .gap(5.)
        .center_y()
        .cursor(Cursor::Pointer)
        .hover_group()
        .child(
            label(text, body(12., 500.), c.ink2)
                .shrink()
                .min_w(0.)
                .wrap(),
        )
        .child(
            icon(&icons::OPEN, 11.)
                .color(c.ink3)
                .group_opacity(0.55, 1.),
        )
        .on_press(move |_: &mut Ui, tx: &mut Tx| {
            if let Err(e) = tx.open_url(&address) {
                tracing::warn!("opening the browser: {e:?}");
            }
        })
}

pub fn view(s: &SettingsScreen, ui: &Ui) -> El {
    let c = p();
    let mut block = col().w_full().child(
        label(
            t("components-hint"),
            body(12.5, 450.).lh((18. * frame().text).round()),
            c.ink3,
        )
        .w_full()
        .wrap()
        .pt(12.)
        .pb(4.),
    );
    let Some(list) = &s.parts.list else {
        return block.child(skeleton());
    };
    block = block.children(list.iter().map(|x| part(s, ui, x, list)));
    if s.parts.leftovers > 0 {
        block = block.child(super::line(
            "component-leftovers",
            t("component-leftovers"),
            t_args(
                "component-leftovers-hint",
                &[("size", &bytes(s.parts.leftovers))],
            )
            .into(),
            &[],
            None,
            button("component-clean", t("clear")).on(|ui, _| {
                let app = ui.app.clone();
                ui.act(
                    async move { app.components().clean(&Ctl::new(Priority::Visible)).await },
                    |ui, (), _| reload(ui),
                );
            }),
        ));
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_download_reports_a_fraction() {
        let _turn = crate::speak("en");
        let download = |total| progress(&ComponentPhase::Downloading { bytes: 32, total }).unwrap();
        assert_eq!(download(128).1, Some(0.25));
        assert_eq!(download(0), (t("online-preparing"), None));
        assert_eq!(
            progress(&ComponentPhase::Verifying),
            Some((t("component-verifying"), None))
        );
        assert_eq!(
            progress(&ComponentPhase::Installing),
            Some((t("component-installing"), None))
        );
        assert_eq!(progress(&ComponentPhase::Ready), None);
        assert_eq!(install_label(0), t("install"));
    }
}
