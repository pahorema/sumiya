//! Before anything can be read online a few things are needed, one after the other. This
//! says which are there, what the next one is, and why.
use super::{super::extensions, Barrier, barrier, install_component};
use crate::{Route, Ui, kit::*};
use sumiya_i18n::{bytes, t, t_args};
use sumiya_services::online::Footing;

struct Step {
    title: &'static str,
    text: Cow<'static, str>,
    done: bool,
    action: El,
}

/// The way to a first source, with the step the reader is at.
pub fn begin(ui: &Ui, footing: Footing) -> El {
    let c = p();
    let ready = barrier(ui) != Some(Barrier::Component);
    let size = ui.app.online_size();
    // Where the application brings it there is nothing to install.
    let component = (size > 0).then(|| Step {
        title: "start-component",
        text: t_args("start-component-text", &[("size", &bytes(size))]).into(),
        done: ready,
        action: button("start-component", t("install"))
            .primary()
            .glyph(&icons::DOWNLOAD)
            .busy(ui.app.online_install().is_some())
            .on(|ui, _| {
                if ui.app.online_install().is_none() {
                    install_component(ui);
                }
            }),
    });
    let others = [
        Step {
            title: "start-repository",
            text: t("start-repository-text"),
            done: footing.repositories > 0,
            action: button("start-repository", t("repository-add"))
                .primary()
                .glyph(&icons::PLUS)
                .on(extensions::AddRepository::open),
        },
        Step {
            title: "start-extension",
            text: t("start-extension-text"),
            done: footing.sources > 0,
            action: button("start-extension", t("start-extension-go"))
                .primary()
                .glyph(&icons::EXTENSIONS)
                .on(|ui, _| ui.start(Route::Extensions)),
        },
    ];
    let steps: Vec<Step> = component.into_iter().chain(others).collect();
    let now = steps.iter().position(|s| !s.done).unwrap_or(steps.len());
    let mut list = col().w_full().role("list");
    let last = steps.len() - 1;
    for (i, step) in steps.into_iter().enumerate() {
        let current = i == now;
        let ink = if current { c.ink } else { c.ink3 };
        let mark = row()
            .size(30., 30.)
            .center()
            .radius(4.)
            .fill(if current {
                c.accent
            } else if step.done {
                c.accent_soft
            } else {
                Color::TRANSPARENT
            })
            .border(
                1.,
                if current || step.done {
                    Color::TRANSPARENT
                } else {
                    c.line_strong
                },
            )
            .child(if step.done {
                icon(&icons::CHECK, 16.).color(c.accent_ink)
            } else {
                label(
                    (i + 1).to_string(),
                    figures(16., 680.),
                    if current { c.on_accent } else { c.ink3 },
                )
            });
        let mut words = col()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .gap(5.)
            .pt(4.)
            .pb(26.)
            .child(
                label(
                    t(step.title),
                    body(15., 640.),
                    if step.done { c.ink2 } else { ink },
                )
                .w_full()
                .wrap(),
            );
        if !step.done {
            words = words.child(
                label(
                    step.text,
                    body(13., 450.).lh((19. * frame().text).round()),
                    if current { c.ink2 } else { c.ink3 },
                )
                .w_full()
                .wrap(),
            );
        }
        if current {
            words = words.child(row().pt(9.).child(step.action));
            if i == 0
                && let Some(phase) = ui.app.online_install()
            {
                let (text, fraction) = super::progress(&phase);
                words = words
                    .child(
                        el().w_full()
                            .max_w(360.)
                            .pt(8.)
                            .child(meter(fraction.unwrap_or(0.))),
                    )
                    .child(
                        label(text, body(12.5, 480.), c.ink3).live_region(rune::LiveRegion::Polite),
                    );
            }
        }
        let mut rail = col().items_center().self_stretch().w(30.).child(mark);
        if i < last {
            rail = rail.child(el().w(1.).grow(1.).fill(c.line).my(5.));
        }
        list = list.child(
            row()
                .key(format!("step-{}", i + 1))
                .role("listitem")
                .w_full()
                .gap(18.)
                .child(rail)
                .child(words),
        );
    }
    col()
        .key("start")
        .w_full()
        .max_w(620.)
        .gap(10.)
        .child(
            label(
                t("start-title"),
                display(if room() < 620. { 30. } else { 38. }, 640.),
                c.ink,
            )
            .role("heading")
            .level(2)
            .w_full()
            .wrap(),
        )
        .child(
            label(
                t("start-text"),
                body(14.5, 450.).lh((22. * frame().text).round()),
                c.ink2,
            )
            .w_full()
            .wrap()
            .pb(20.),
        )
        .child(list)
}
