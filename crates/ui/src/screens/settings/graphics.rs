//! The graphics card: what it is, what is missing to use it, which networks run on it.
use super::{SettingsScreen, line, parts, screen};
use crate::{Ui, kit::*, overlay::Question, screens::Ctx};
use sumiya_core::{NoticeLevel, Settings};
use sumiya_i18n::{bytes, number, t, t_args};
use sumiya_inference::{CustomModel, GpuInfo, GpuProfile};
use sumiya_services::{App, PartState, PartStatus, TaskKind};

#[derive(Default)]
pub struct Graphics {
    /// Outer: whether anybody looked. Inner: whether there is a card.
    card: Option<Option<GpuInfo>>,
    speed: Vec<GpuProfile>,
    own: Vec<CustomModel>,
    parts: Vec<PartStatus>,
    adding: bool,
}
impl Graphics {
    pub fn load(&mut self, ui: &Ui, ctx: &Ctx) {
        let (app, page) = (ui.app.clone(), ctx.page);
        let work = async move {
            app.wait_for_graphics().await?;
            let mut speed = app.measurements().await.unwrap_or_default();
            order_measurements(&mut speed);
            let own = app.custom_models().await.unwrap_or_default();
            let look = app.clone();
            let (card, parts) = app
                .query(move |_| Ok((look.graphics_card(), look.components().status())))
                .await?;
            Ok::<_, sumiya_core::Error>((card, speed, own, parts))
        };
        ui.work(&ctx.scope, work, move |ui, result, _| {
            ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                Ok((card, speed, own, parts)) => {
                    let g = &mut s.graphics;
                    (g.card, g.speed, g.own, g.parts) = (Some(card), speed, own, parts);
                }
                Err(e) => ui.report(&e),
            });
        });
    }
}
fn reload(ui: &mut Ui) {
    screen(ui, |s, ui| {
        let ctx = s.ctx.clone();
        s.graphics.load(ui, &ctx);
    });
}
/// What the first press on the button should bring: an engine and the usual networks.
fn wanted<'a>(app: &App, parts: &'a [PartStatus]) -> Vec<&'a PartStatus> {
    parts
        .iter()
        .filter(|x| x.recommended && !app.is_online_part(&x.id))
        .collect()
}
/// Install several parts one after the other.
fn install(ui: &mut Ui, ids: Vec<String>) {
    let app = ui.app.clone();
    ui.act(
        async move {
            for id in ids {
                app.install_component(&id).await?;
            }
            Ok(())
        },
        |_, (), _| {},
    );
}

impl Ui {
    /// Also used in the reader, without leaving the chapter.
    pub(crate) fn enhancement_note(&self) -> Option<El> {
        if !frame().mobile {
            return None;
        }
        let why = self.app.enhancement_pause()?;
        let action = why.allow().map(|key| {
            button("graphics-allow", t(key)).primary().on(|ui, _| {
                ui.change(|s| s.upscaling.on_battery = true);
            })
        });
        Some(note(
            "graphics-paused",
            &icons::INFO,
            t(why.message()),
            action,
        ))
    }
}

/// The card, and what stands between it and better pages.
pub fn engine(s: &SettingsScreen, ui: &Ui) -> El {
    let c = p();
    let g = &s.graphics;
    let Some(card) = &g.card else {
        return skeleton();
    };
    let Some(card) = card else {
        return note("engine-missing", &icons::INFO, t("upscaling-no-gpu"), None);
    };
    let ready = ui.app.can_enhance();
    let pause = if ready { ui.enhancement_note() } else { None };
    let facts = [
        bytes(card.vram_total),
        t_args("graphics-driver", &[("version", &card.driver)]),
    ];
    let mut block = col()
        .w_full()
        .child(
            row()
                .w_full()
                .py(16.)
                .gap(14.)
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line)
                .child(icon(&icons::CHIP, 24.).color(if ready { c.accent_ink } else { c.ink3 }))
                .child(
                    col()
                        .grow(1.)
                        .shrink()
                        .min_w(0.)
                        .gap(2.)
                        .child(label(card.name.clone(), body(14.5, 600.), c.ink).wrap())
                        .child(label(facts.join(" · "), body(12.5, 450.), c.ink3).wrap()),
                )
                .children((ready && pause.is_none()).then(|| tag(t("graphics-ready")))),
        )
        .children(pause);
    let missing = wanted(&ui.app, &g.parts);
    let running = missing.iter().find_map(|x| {
        let phase = ui.app.component_phase(&x.id)?;
        parts::progress(&phase).map(|progress| (&x.title, progress))
    });
    if let Some((title, (text, fraction))) = running {
        block = block.child(
            col()
                .w_full()
                .py(12.)
                .gap(8.)
                .child(
                    row()
                        .w_full()
                        .gap(10.)
                        .center_y()
                        .child(spinner(15., c.accent_ink))
                        .flex_wrap()
                        .child(
                            label(t(title), body(13., 540.), c.ink)
                                .grow(1.)
                                .shrink()
                                .wrap(),
                        )
                        .child(label(text, figures(13., 500.), c.ink2).wrap()),
                )
                .children(fraction.map(meter)),
        );
    } else if !missing.is_empty() {
        let size: u64 = missing.iter().map(|x| x.download).sum();
        let names: Vec<String> = missing.iter().map(|x| t(&x.title).into_owned()).collect();
        let ids: Vec<String> = missing.iter().map(|x| x.id.clone()).collect();
        block = block.child(line(
            "graphics-install",
            t(if ready {
                "graphics-more"
            } else {
                "graphics-needed"
            }),
            format!("{}. {}", names.join(", "), t("graphics-licence")).into(),
            &[],
            None,
            button("graphics-install", parts::install_label(size))
                .glyph(&icons::DOWNLOAD)
                .primary()
                .on(move |ui, _| install(ui, ids.clone())),
        ));
    }
    block
}

fn pick(
    ui: &Ui,
    id: &str,
    gray: bool,
    now: Option<&String>,
    set: fn(&mut Settings, Option<String>),
) -> El {
    let models = ui.app.enhance_models(gray);
    let mut ids: Vec<Option<String>> = vec![None];
    let mut names = vec![t("upscaling-model-auto")];
    for m in models {
        ids.push(Some(m.id));
        names.push(m.name.into());
    }
    if let Some(gone) = now.filter(|n| !ids.iter().flatten().any(|i| i == *n)) {
        ids.push(Some(gone.clone()));
        names.push(gone.clone().into());
    }
    let current = ids.iter().position(|i| i.as_ref() == now);
    select(ui, id, t(id), names, current, 280., move |ui, i| {
        let chosen = ids[i].clone();
        ui.change(|s| set(s, chosen));
    })
}
pub fn gray_model(ui: &Ui) -> El {
    let now = ui.settings().upscaling.gray_model.as_ref();
    pick(ui, "set-upscaling-gray-model", true, now, |s, v| {
        s.upscaling.gray_model = v
    })
}
pub fn color_model(ui: &Ui) -> El {
    let now = ui.settings().upscaling.color_model.as_ref();
    pick(ui, "set-upscaling-color-model", false, now, |s, v| {
        s.upscaling.color_model = v
    })
}

/// The networks the reader added.
pub fn models(s: &SettingsScreen, ui: &Ui) -> El {
    let c = p();
    let g = &s.graphics;
    let mut block = col().w_full();
    for m in &g.own {
        let name = m.name.clone();
        let facts = [
            format!("{}×", m.factor),
            t(if m.channels == 1 {
                "model-gray"
            } else {
                "model-colour"
            })
            .into_owned(),
            bytes(m.bytes),
            m.provider.title().to_owned(),
        ];
        block = block.child(
            row()
                .key(format!("model-{name}"))
                .w_full()
                .py(9.)
                .gap(12.)
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line)
                .child(
                    col()
                        .grow(1.)
                        .shrink()
                        .min_w(0.)
                        .gap(2.)
                        .child(label(name.clone(), body(13.5, 560.), c.ink).truncate())
                        .child(label(facts.join(" · "), body(12., 450.), c.ink3).truncate()),
                )
                .child(tool(
                    format!("model-{name}-remove"),
                    &icons::TRASH,
                    t("remove"),
                    move |ui, _| {
                        let gone = name.clone();
                        ui.confirm(
                            Question::new(
                                t_args("dialog-remove-component", &[("name", &gone)]),
                                t("model-remove-body"),
                                t("remove"),
                                move |ui, _| {
                                    let (app, name) = (ui.app.clone(), gone.clone());
                                    ui.act(
                                        async move { app.remove_model(name).await },
                                        |ui, (), _| reload(ui),
                                    );
                                },
                            )
                            .danger(),
                        );
                    },
                )),
        );
    }
    block.child(line(
        "model-add",
        t("model-add"),
        t("model-add-hint"),
        &[],
        None,
        button("model-add", t("model-add-button"))
            .glyph(&icons::PLUS)
            .busy(g.adding)
            .disabled(g.adding || !ui.app.can_run_networks())
            .on(|ui, tx| {
                let page = ui.page().key;
                crate::system::ask_copy(
                    ui,
                    tx,
                    crate::files::options("model-add").filter("ONNX", &["onnx"]),
                    move |ui, path, _| {
                        ui.with_page::<SettingsScreen, _>(page, |s, _| s.graphics.adding = true);
                        let (app, desk) = (ui.app.clone(), ui.desk());
                        ui.app.exec().spawn(async move {
                            let result = app.add_model(path).await;
                            desk.put(move |ui, _| {
                                ui.with_page::<SettingsScreen, _>(page, |s, ui| {
                                    s.graphics.adding = false;
                                    if result.is_ok() {
                                        s.graphics.load(ui, &s.ctx);
                                    }
                                });
                                match result {
                                    Ok(m) => {
                                        ui.overlays().toast(
                                            NoticeLevel::Success,
                                            t_args("component-ready", &[("name", &m.name)]),
                                        );
                                    }
                                    Err(e) => ui.report(&e),
                                }
                            });
                        });
                    },
                );
            }),
    ))
}

/// Opening a session alone is not a tile measurement. Put failures, including
/// those for a whole provider, before the limit on the number of rows shown.
fn order_measurements(rows: &mut Vec<GpuProfile>) {
    rows.retain(|r| r.error.is_some() || (!r.model.is_empty() && r.tile_ms > 0.));
    rows.sort_unstable_by(|a, b| {
        (a.error.is_none(), &a.model, a.provider.as_str(), a.tile).cmp(&(
            b.error.is_none(),
            &b.model,
            b.provider.as_str(),
            b.tile,
        ))
    });
}

/// How fast the card is, measured, and work to do ahead.
pub fn speed(s: &SettingsScreen, ui: &Ui) -> El {
    let c = p();
    let g = &s.graphics;
    let running = ui.app.task(TaskKind::Calibrate);
    let mut block = col().w_full().child(line(
        "graphics-measure",
        t("upscaling-calibrate"),
        t("graphics-measure-hint"),
        &[],
        None,
        match running {
            Some(task) => row()
                .gap(10.)
                .center_y()
                .child(spinner(16., c.accent_ink))
                .child(
                    label(
                        t_args(
                            "of-total",
                            &[
                                ("done", &number(task.done.into())),
                                ("total", &number(task.total.into())),
                            ],
                        ),
                        figures(13.5, 520.),
                        c.ink2,
                    )
                    .nowrap(),
                )
                .child(
                    button("graphics-stop", t("cancel"))
                        .quiet()
                        .on(|ui, _| ui.app.stop_task(TaskKind::Calibrate)),
                ),
            None => button("graphics-measure", t("graphics-measure"))
                .glyph(&icons::PULSE)
                .disabled(!ui.app.can_enhance())
                .on(|ui, _| {
                    let app = ui.app.clone();
                    ui.act(async move { app.calibrate().await }, |ui, _, _| reload(ui));
                }),
        },
    ));
    for r in g.speed.iter().take(24) {
        let time = match &r.error {
            Some(_) => t("graphics-failed").into_owned(),
            None => t_args(
                "graphics-tile",
                &[("time", &number((r.tile_ms * 10.).round() / 10.))],
            ),
        };
        let name = r.model.trim_end_matches(".onnx").replace('_', " ");
        block =
            block.child(
                row()
                    .w_full()
                    .py(6.)
                    .gap(14.)
                    .center_y()
                    .border_sides([0., 0., 1., 0.], c.line)
                    .child(
                        label(name, body(12.5, 480.), c.ink2)
                            .grow(1.)
                            .shrink()
                            .min_w(0.)
                            .truncate(),
                    )
                    .child(label(r.provider.title(), body(12., 480.), c.ink3).nowrap())
                    .children((r.tile != 0).then(|| {
                        label(format!("{} px", r.tile), figures(12.5, 480.), c.ink3).nowrap()
                    }))
                    .child(
                        label(
                            time,
                            figures(13., 560.),
                            if r.error.is_some() { c.danger } else { c.ink },
                        )
                        .nowrap(),
                    ),
            );
    }
    if g.speed.first().is_some_and(|r| r.error.is_some()) {
        block = block.child(line(
            "graphics-again",
            t("graphics-again"),
            t("graphics-again-hint"),
            &[],
            None,
            button("graphics-again", t("retry"))
                .disabled(running.is_some() || !ui.app.can_enhance())
                .on(|ui, _| {
                    let app = ui.app.clone();
                    ui.act(
                        async move { app.forget_gpu_failures().await },
                        |ui, (), _| reload(ui),
                    );
                }),
        ));
    }
    block
}

/// Which parts reading, translating and the dictionary still need.
pub fn text_parts(s: &SettingsScreen, ui: &Ui) -> El {
    let c = p();
    const PARTS: [&str; 6] = [
        "text",
        "translation",
        "translation-manga",
        "cleaning",
        "panels",
        "dictionary-ja",
    ];
    let mut block = col().w_full().child(note(
        "translation-draft",
        &icons::INFO,
        t("translation-draft"),
        None,
    ));
    if ui.app.graphics_hot() {
        block = block.child(note(
            "translation-hot",
            &icons::INFO,
            t("error-gpu-hot"),
            None,
        ));
    }
    for x in s
        .graphics
        .parts
        .iter()
        .filter(|x| PARTS.contains(&x.id.as_str()))
    {
        let here = matches!(x.state, PartState::Installed | PartState::Bundled);
        let running = ui
            .app
            .component_phase(&x.id)
            .as_ref()
            .and_then(parts::progress);
        let id = x.id.clone();
        let control = if let Some((text, _)) = running {
            row()
                .gap(6.)
                .center_y()
                .child(spinner(16., c.accent_ink))
                .child(label(text, body(12.5, 500.), c.ink2).wrap())
        } else if here {
            row()
                .gap(6.)
                .center_y()
                .child(icon(&icons::CHECK, 14.).color(c.success))
                .child(label(
                    t(if x.state == PartState::Bundled {
                        "component-bundled"
                    } else {
                        "component-installed"
                    }),
                    body(12.5, 500.),
                    c.ink2,
                ))
        } else if let PartState::Incompatible(why) = x.state {
            label(t(why), body(12.5, 480.), c.ink3)
                .shrink()
                .min_w(0.)
                .wrap()
        } else {
            let size = parts::download(x, &s.graphics.parts);
            button(format!("{id}-install"), parts::install_label(size))
                .glyph(&icons::DOWNLOAD)
                .on(move |ui, _| install(ui, vec![id.clone()]))
        };
        block = block.child(line(
            &format!("text-part-{}", x.id),
            t(&x.title),
            t(&format!("{}-text", x.title)),
            &[],
            None,
            control,
        ));
    }
    block.child(
        label(
            t("dictionary-credit"),
            body(12., 450.).lh((17. * frame().text).round()),
            c.ink3,
        )
        .w_full()
        .wrap()
        .pt(10.),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::{Provider, Timestamp};

    #[test]
    fn failures_are_visible_even_after_many_successes() {
        let success = GpuProfile {
            device: String::new(),
            provider: Provider::Webgpu,
            model: "a.onnx".into(),
            tile: 256,
            open_ms: 20.,
            tile_ms: 1.,
            error: None,
            measured: Timestamp(0),
        };
        let mut rows = vec![success.clone(); 25];
        let mut opening = success.clone();
        opening.tile_ms = 0.;
        rows.push(opening);
        for model in ["z.onnx", ""] {
            rows.push(GpuProfile {
                model: model.to_owned(),
                error: Some("failure".to_owned()),
                tile: 0,
                tile_ms: 0.,
                ..success.clone()
            });
        }
        order_measurements(&mut rows);
        assert_eq!(rows[0].model, "");
        assert_eq!(rows[1].model, "z.onnx");
        assert!(rows[2..].iter().all(|r| r.tile_ms > 0.));
    }
}
