//! The graphics card: what it is, what is missing to use it, which networks run on it.
use super::{SettingsScreen, line, screen};
use crate::{Ui, kit::*, overlay::Question, screens::Ctx};
use sumiya_core::{NoticeLevel, Settings};
use sumiya_i18n::{bytes, number, t, t_args};
use sumiya_inference::{CustomModel, GpuInfo, GpuProfile};
use sumiya_services::{PartState, PartStatus, TaskKind};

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
            let speed = app.measurements().await.unwrap_or_default();
            let own = app.custom_models().await.unwrap_or_default();
            app.query(move |_| Ok(())).await?;
            let look = app.clone();
            let (card, parts) = app
                .query(move |_| Ok((look.graphics_card(), look.components().status())))
                .await?;
            Ok::<_, sumiya_core::Error>((card, speed, own, parts))
        };
        ui.work(&ctx.scope, work, move |ui, result, _| {
            ui.with_page::<SettingsScreen, _>(page, |s, _| {
                if let Ok((card, speed, own, parts)) = result {
                    let g = &mut s.graphics;
                    (g.card, g.speed, g.own, g.parts) = (Some(card), speed, own, parts);
                }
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
fn wanted(parts: &[PartStatus]) -> Vec<&PartStatus> {
    parts
        .iter()
        .filter(|x| x.recommended && !matches!(x.id.as_str(), "java" | "suwayomi" | "bridge"))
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
        |ui, (), _| reload(ui),
    );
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
    let facts = [
        bytes(card.vram_total),
        t_args("graphics-driver", &[("version", &card.driver)]),
    ];
    let mut block = col().w_full().child(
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
            .children(ready.then(|| tag(t("graphics-ready")))),
    );
    let missing = wanted(&g.parts);
    let running = missing
        .iter()
        .find_map(|x| match ui.app.component_phase(&x.id) {
            Some(sumiya_core::ComponentPhase::Downloading { bytes, total }) => {
                Some((x.title.clone(), bytes, total))
            }
            Some(
                sumiya_core::ComponentPhase::Verifying | sumiya_core::ComponentPhase::Installing,
            ) => Some((x.title.clone(), 1, 1)),
            _ => None,
        });
    if let Some((title, done, total)) = running {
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
                        .child(label(t(&title), body(13., 540.), c.ink).grow(1.))
                        .child(label(
                            t_args(
                                "component-downloading",
                                &[("done", &bytes(done)), ("total", &bytes(total))],
                            ),
                            figures(13., 500.),
                            c.ink2,
                        )),
                )
                .child(meter(done as f32 / total.max(1) as f32)),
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
            button(
                "graphics-install",
                t_args("component-install-now", &[("size", &bytes(size))]),
            )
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
pub fn models(s: &SettingsScreen) -> El {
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
            .on(|_, tx| {
                tx.open_file(
                    crate::files::options("model-add").filter("ONNX", &["onnx"]),
                    |ui: &mut Ui, answer: rune::FileDialogResult, _| {
                        let Ok(Some(path)) = answer else { return };
                        screen(ui, |s, _| s.graphics.adding = true);
                        let (app, desk) = (ui.app.clone(), ui.desk());
                        ui.app.exec().spawn(async move {
                            let result = app.add_model(path).await;
                            desk.put(move |ui, _| {
                                screen(ui, |s, _| s.graphics.adding = false);
                                match result {
                                    Ok(m) => {
                                        ui.overlays().toast(
                                            NoticeLevel::Success,
                                            t_args("component-ready", &[("name", &m.name)]),
                                        );
                                        reload(ui);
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
                .on(|ui, _| {
                    let app = ui.app.clone();
                    ui.act(async move { app.calibrate().await }, |ui, _, _| reload(ui));
                }),
        },
    ));
    let mut failed = false;
    let mut rows: Vec<&GpuProfile> = g.speed.iter().filter(|r| !r.model.is_empty()).collect();
    rows.sort_by(|a, b| {
        (&a.model, a.provider.as_str(), a.tile).cmp(&(&b.model, b.provider.as_str(), b.tile))
    });
    for r in rows.iter().take(24) {
        failed |= r.error.is_some();
        let time = match &r.error {
            Some(_) => t("graphics-failed").into_owned(),
            None => t_args(
                "graphics-tile",
                &[("time", &number((r.tile_ms * 10.).round() / 10.))],
            ),
        };
        let name = r.model.trim_end_matches(".onnx").replace('_', " ");
        block = block.child(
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
                .child(label(format!("{} px", r.tile), figures(12.5, 480.), c.ink3).nowrap())
                .child(
                    label(
                        time,
                        figures(13., 560.),
                        if r.error.is_some() { c.danger } else { c.ink },
                    )
                    .nowrap()
                    .help(r.error.clone().unwrap_or_default()),
                ),
        );
    }
    if failed {
        block = block.child(line(
            "graphics-again",
            t("graphics-again"),
            t("graphics-again-hint"),
            &[],
            None,
            button("graphics-again", t("retry")).on(|ui, _| {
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
    for x in s
        .graphics
        .parts
        .iter()
        .filter(|x| PARTS.contains(&x.id.as_str()))
    {
        let here = matches!(x.state, PartState::Installed | PartState::Bundled);
        let busy = matches!(
            ui.app.component_phase(&x.id),
            Some(
                sumiya_core::ComponentPhase::Downloading { .. }
                    | sumiya_core::ComponentPhase::Verifying
                    | sumiya_core::ComponentPhase::Installing
            )
        );
        let id = x.id.clone();
        let control = if here {
            row()
                .gap(6.)
                .center_y()
                .child(icon(&icons::CHECK, 14.).color(c.success))
                .child(label(t("component-installed"), body(12.5, 500.), c.ink2))
        } else if busy {
            spinner(18., c.accent_ink)
        } else if let PartState::Incompatible(why) = x.state {
            label(t(why), body(12.5, 480.), c.ink3)
        } else {
            button(
                format!("{id}-install"),
                t_args("component-install-now", &[("size", &bytes(x.download))]),
            )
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
        label(t("dictionary-credit"), body(12., 450.).lh(17.), c.ink3)
            .w_full()
            .wrap()
            .pt(10.),
    )
}
