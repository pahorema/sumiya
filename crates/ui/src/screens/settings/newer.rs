//! A newer version of Sumiya.
use super::line;
use crate::{Ui, kit::*, system};
use sumiya_i18n::{bytes, t, t_args};
use sumiya_services::{RELEASES, Update};

fn check(ui: &mut Ui) {
    let app = ui.app.clone();
    ui.act(async move { app.check_update().await }, |_, (), _| {});
}
fn download(ui: &mut Ui) {
    let app = ui.app.clone();
    ui.act(async move { app.download_update().await }, |_, (), _| {});
}

pub fn view(ui: &Ui) -> El {
    let c = p();
    let version = t_args("about-version", &[("version", env!("CARGO_PKG_VERSION"))]);
    if !ui.app.can_update() {
        return line(
            "app-update",
            t("app-update-title"),
            format!("{version}. {}", t("app-update-by-hand")).into(),
            &[],
            None,
            button("app-update-page", t("app-update-page"))
                .glyph(&icons::OPEN)
                .on(|_, tx| {
                    if let Err(e) = tx.open_url(RELEASES) {
                        tracing::warn!("opening the browser: {e:?}");
                    }
                }),
        );
    }
    let ask = || {
        button("app-update-check", t("app-update-check"))
            .glyph(&icons::REFRESH)
            .on(|ui, _| check(ui))
    };
    let (words, control) = match ui.app.update() {
        Update::Unknown => (version, ask()),
        Update::Checking => (version, spinner(18., c.accent_ink)),
        Update::Newest => (format!("{version}. {}", t("app-update-none")), ask()),
        Update::Failed(e) => (sumiya_i18n::error(&e), ask()),
        Update::Available(found) => (
            t_args(
                "app-update-available",
                &[("version", &found.manifest.version.to_string())],
            ),
            button(
                "app-update-install",
                t_args("app-update-download", &[("size", &bytes(found.size))]),
            )
            .primary()
            .glyph(&icons::DOWNLOAD)
            .on(|ui, _| download(ui)),
        ),
        Update::Downloading(done, total) => (
            t_args(
                "component-downloading",
                &[("done", &bytes(done)), ("total", &bytes(total))],
            ),
            el().w(180.).child(meter(done as f32 / total.max(1) as f32)),
        ),
        Update::Ready(_) => (
            t("app-update-ready").into_owned(),
            button("app-update-restart", t("app-update-restart"))
                .primary()
                .on(system::apply_update),
        ),
    };
    let mut block = col().w_full().child(line(
        "app-update",
        t("app-update-title"),
        words.into(),
        &[],
        None,
        control,
    ));
    if let Update::Available(found) = ui.app.update()
        && let Some(notes) = &found.manifest.notes
    {
        block = block.child(
            col()
                .w_full()
                .py(12.)
                .gap(6.)
                .border_sides([0., 0., 1., 0.], c.line)
                .child(label(t("app-update-notes"), body(13., 580.), c.ink))
                .child(
                    label(
                        notes.clone(),
                        body(13., 450.).lh((20. * frame().text).round()),
                        c.ink2,
                    )
                    .selectable(true)
                    .w_full()
                    .wrap(),
                ),
        );
    }
    if !system::KEEPS_VERSIONS {
        return block;
    }
    block.child(line(
        "app-update-back",
        t("app-update-back"),
        t("app-update-back-hint"),
        &[],
        None,
        button("app-update-back", t("app-update-back-button"))
            .quiet()
            .on(|ui, _| {
                let app = ui.app.clone();
                ui.act(async move { app.return_to_previous().await }, |_, _, tx| {
                    tx.relaunch()
                });
            }),
    ))
}
