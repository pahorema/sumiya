//! How each kind of work is read when nothing else was chosen for the title.
use super::{SettingsScreen, heading, line, screen};
use crate::{
    Ui,
    kit::{Range, *},
    screens::Ctx,
};
use sumiya_core::{
    Backdrop, ContentKind, Fit, Mode, PageTransition, PreferenceScope, Preferences, Separator,
};
use sumiya_i18n::{Named, percent, t};

pub struct Presets {
    all: Vec<(ContentKind, Preferences, bool)>,
    /// Preferences saved for every title: they come before these.
    general: bool,
    kind: ContentKind,
}
impl Default for Presets {
    fn default() -> Self {
        Self {
            all: Vec::new(),
            general: false,
            kind: ContentKind::Manga,
        }
    }
}
/// The order they are offered in; works of no known kind come last.
const KINDS: [ContentKind; 7] = [
    ContentKind::Manga,
    ContentKind::Manhwa,
    ContentKind::Manhua,
    ContentKind::Comic,
    ContentKind::Artbook,
    ContentKind::Novel,
    ContentKind::Unknown,
];
impl Presets {
    pub fn load(&mut self, ui: &Ui, ctx: &Ctx) {
        let (app, page) = (ui.app.clone(), ctx.page);
        let work = async move {
            Ok((
                app.reading_presets().await?,
                app.general_preferences().await?.is_some(),
            ))
        };
        ui.work(
            &ctx.scope,
            work,
            move |ui, result: sumiya_core::Result<_>, _| {
                ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                    Ok((all, general)) => (s.presets.all, s.presets.general) = (all, general),
                    Err(e) => ui.report(&e),
                });
            },
        );
    }
    fn now(&self) -> Option<&(ContentKind, Preferences, bool)> {
        self.all.iter().find(|x| x.0 == self.kind)
    }
}
/// Change the preset on show and keep it.
fn change(ui: &mut Ui, edit: impl FnOnce(&mut Preferences)) {
    let mut kept = None;
    screen(ui, |s, _| {
        let kind = s.presets.kind;
        if let Some(x) = s.presets.all.iter_mut().find(|x| x.0 == kind) {
            edit(&mut x.1);
            x.1 = x.1.clone().checked();
            x.2 = x.1 != Preferences::preset(kind);
            kept = Some((kind, x.1.clone()));
        }
    });
    if let Some((kind, value)) = kept {
        let app = ui.app.clone();
        ui.act(
            async move { app.save_reading_preset(kind, Some(value)).await },
            |_, (), _| {},
        );
    }
}
fn reset(ui: &mut Ui) {
    let kind = ui
        .screen::<SettingsScreen>()
        .map_or(ContentKind::Manga, |s| s.presets.kind);
    change(ui, move |x| *x = Preferences::preset(kind));
}

/// A page of the reader with the areas that turn it, as wide as they really are.
fn zones(x: &Preferences, width: f32) -> El {
    let c = p();
    let tall = (width * 0.62).round();
    let side = (width * f32::from(x.zones) / 100.).round();
    let double = x.layout == Mode::Double;
    let sheet = (tall * 0.68).min(width * 0.44);
    let pages = if double { 2. } else { 1. };
    let across = if x.layout == Mode::Strip {
        width * 0.4
    } else {
        sheet * pages
    };
    let page = |left: f32| {
        let mut face = el()
            .absolute(
                left,
                if x.layout == Mode::Strip {
                    0.
                } else {
                    tall * 0.06
                },
            )
            .size(
                if x.layout == Mode::Strip {
                    across
                } else {
                    sheet
                },
                if x.layout == Mode::Strip {
                    tall
                } else {
                    tall * 0.88
                },
            );
        face = face.fill(c.surface).border(1., c.line_strong);
        for (px, py, pw, ph) in [
            (0.08, 0.06, 0.84, 0.26),
            (0.08, 0.36, 0.40, 0.30),
            (0.52, 0.36, 0.40, 0.30),
            (0.08, 0.70, 0.84, 0.24),
        ] {
            face = face.child(
                el().absolute_frac(px, py)
                    .w_frac(pw)
                    .h_frac(ph)
                    .radius(1.)
                    .fill(c.raised),
            );
        }
        face
    };
    let start = (width - across) / 2.;
    let mut face = el()
        .key("zones-picture")
        .role("img")
        .label(t("settings-zones-picture"))
        .size(width, tall)
        .radius(4.)
        .clip_rounded(4.)
        .fill(c.rail)
        .border(1., c.line)
        .child(page(start));
    if double {
        face = face.child(page(start + sheet));
    }
    // Which side goes on depends on the direction of reading.
    let area = |left: bool| {
        let forward = left == x.rtl;
        let (glyph, name) = if forward {
            (&icons::NEXT, "command-page-next")
        } else {
            (&icons::PREV, "command-page-previous")
        };
        let glyph = if x.rtl {
            if forward { &icons::PREV } else { &icons::NEXT }
        } else {
            glyph
        };
        col()
            .absolute(if left { 0. } else { width - side }, 0.)
            .size(side, tall)
            .center()
            .gap(4.)
            .fill(if forward {
                c.accent.alpha(0.30)
            } else {
                c.ink2.alpha(0.20)
            })
            .border_sides(
                if left {
                    [0., 1., 0., 0.]
                } else {
                    [0., 0., 0., 1.]
                },
                if forward { c.accent_ink } else { c.ink3 },
            )
            .children((side >= 34.).then(|| icon(glyph, 18.).color(c.ink)))
            .children((side >= 74.).then(|| {
                label(t(name), body(11., 560.), c.ink)
                    .wrap()
                    .px(6.)
                    .max_lines(2)
            }))
    };
    if side > 0. {
        face = face.child(area(true)).child(area(false));
    }
    face
}

pub fn view(s: &SettingsScreen, ui: &Ui, width: f32) -> El {
    let c = p();
    let state = &s.presets;
    let mut block = col().w_full();
    let Some((kind, x, changed)) = state.now() else {
        return block.child(skeleton());
    };
    let tail = changed.then(|| {
        button("preset-reset", t("reset"))
            .quiet()
            .glyph(&icons::RESTORE)
            .on(|ui, _| reset(ui))
    });
    block = block.child(heading(t("settings-presets"), tail)).child(
        label(
            t("settings-presets-hint"),
            body(12.5, 450.).lh((18. * frame().text).round()),
            c.ink3,
        )
        .w_full()
        .wrap()
        .pt(10.)
        .pb(12.),
    );
    if state.general {
        block = block.child(el().w_full().pb(12.).child(note(
            "preset-general",
            &icons::INFO,
            t("settings-presets-general"),
            Some(button("preset-general-off", t("remove")).on(|ui, _| {
                let app = ui.app.clone();
                ui.act(
                    async move { app.forget_preferences(PreferenceScope::Global).await },
                    |ui, (), _| {
                        screen(ui, |s, _| s.presets.general = false);
                    },
                );
            })),
        )));
    }
    let mut kinds = row().w_full().gaps(8., 8.).flex_wrap().pb(8.);
    for k in KINDS {
        let own = state.all.iter().any(|x| x.0 == k && x.2);
        let name = if k == ContentKind::Unknown {
            t("settings-kind-other")
        } else {
            k.name()
        };
        let name = if own {
            Cow::Owned(format!("{name} •"))
        } else {
            name
        };
        kinds = kinds.child(chip(
            format!("preset-{}", k.code()),
            name,
            k == *kind,
            move |ui, _| screen(ui, |s, _| s.presets.kind = k),
        ));
    }
    block = block.child(kinds);
    let named = |id: &'static str, control: El| {
        line(
            id,
            t(&format!("pref-{id}")),
            t(&format!("pref-{id}-hint")),
            &[],
            None,
            control,
        )
    };
    let modes = Mode::CHOICES.iter().map(|m| (*m, m.name())).collect();
    let fits = Fit::CHOICES.iter().map(|m| (*m, m.name())).collect();
    let flag = |id: &'static str, on: bool, set: fn(&mut Preferences, bool)| {
        named(
            id,
            switch(
                format!("pref-{id}"),
                t(&format!("pref-{id}")),
                on,
                move |ui, on| change(ui, |x| set(x, on)),
            ),
        )
    };
    block = block
        .child(named(
            "layout",
            super::controls::named(ui, "pref.layout", modes, x.layout, |ui, v| {
                change(ui, |x| x.layout = v)
            }),
        ))
        .child(named(
            "fit",
            super::controls::named(ui, "pref.fit", fits, x.fit, |ui, v| {
                change(ui, |x| x.fit = v)
            }),
        ))
        .child(flag("rtl", x.rtl, |x, on| x.rtl = on));
    if x.layout == Mode::Double {
        block = block
            .child(flag("cover", x.cover, |x, on| x.cover = on))
            .child(flag("smart-pairs", x.smart_pairs, |x, on| {
                x.smart_pairs = on
            }));
    }
    if x.layout == Mode::Single {
        block = block.child(flag("split", x.split, |x, on| x.split = on));
    }
    if x.layout == Mode::Strip {
        let slide = slider(
            "pref-margin",
            t("pref-margin"),
            x.margin.into(),
            Range {
                min: 0.,
                max: 45.,
                step: 1.,
                neutral: 0.,
            },
            180.,
            |ui, v| {
                change(ui, |x| x.margin = v as u8);
            },
        );
        block = block.child(named(
            "margin",
            row()
                .gap(14.)
                .center_y()
                .child(label(
                    percent(f32::from(x.margin) / 100.),
                    figures(14.5, 560.),
                    c.ink2,
                ))
                .child(slide),
        ));
    }
    if matches!(x.layout, Mode::Strip | Mode::Double) {
        let slide = slider(
            "pref-gap",
            t("pref-gap"),
            x.gap.into(),
            Range {
                min: 0.,
                max: 64.,
                step: 1.,
                neutral: 0.,
            },
            180.,
            |ui, v| {
                change(ui, |x| x.gap = v as u8);
            },
        );
        block = block.child(named(
            "gap",
            row()
                .gap(14.)
                .center_y()
                .child(label(x.gap.to_string(), figures(14.5, 560.), c.ink2))
                .child(slide),
        ));
    }
    block = block.child(flag("crop", x.style.crop, |x, on| x.style.crop = on));
    // The areas that turn the page, drawn as they are.
    let slide = slider(
        "pref-zones",
        t("pref-zones"),
        x.zones.into(),
        Range {
            min: 0.,
            max: 45.,
            step: 1.,
            neutral: 25.,
        },
        180.,
        |ui, v| {
            change(ui, |x| x.zones = v as u8);
        },
    );
    let shown = if x.zones == 0 {
        t("off").into_owned()
    } else {
        percent(f32::from(x.zones) / 100.)
    };
    block = block.child(
        col()
            .w_full()
            .child(named(
                "zones",
                row()
                    .gap(14.)
                    .center_y()
                    .child(label(shown, figures(14.5, 560.), c.ink2))
                    .child(slide),
            ))
            .child(el().w_full().py(14.).child(zones(x, width.min(400.)))),
    );
    let grounds = Backdrop::CHOICES.iter().map(|m| (*m, m.name())).collect();
    let turns = PageTransition::CHOICES
        .iter()
        .map(|m| (*m, m.name()))
        .collect();
    let between = Separator::CHOICES.iter().map(|m| (*m, m.name())).collect();
    let step = |to: u8| move |ui: &mut Ui| change(ui, |x| x.preload = to);
    block
        .child(named(
            "background",
            super::controls::named(ui, "pref.background", grounds, x.background, |ui, v| {
                change(ui, |x| x.background = v)
            }),
        ))
        .child(named(
            "transition",
            super::controls::named(ui, "pref.transition", turns, x.transition, |ui, v| {
                change(ui, |x| x.transition = v)
            }),
        ))
        .child(flag("continuous", x.continuous, |x, on| x.continuous = on))
        .child(named(
            "separator",
            super::controls::named(ui, "pref.separator", between, x.separator, |ui, v| {
                change(ui, |x| x.separator = v)
            }),
        ))
        .child(named(
            "preload",
            stepper(
                "pref-preload",
                t("pref-preload"),
                x.preload.to_string(),
                (x.preload > 1).then(|| step(x.preload - 1)),
                (x.preload < 20).then(|| step(x.preload + 1)),
            ),
        ))
}
