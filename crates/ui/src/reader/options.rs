//! Everything about how a book is read, in a panel that rides over the edge of the pages:
//! they keep their size, so every change can be seen as it is made.
use super::{Reader, act, bars, compare, dock, top};
use crate::{Ui, kit::*};
use rune::ScrollSpec;
use sumiya_core::{
    Adjust, AutoMode, Backdrop, ContentKind, DoubleClick, Mode, Noise, PageTransition,
    PreferenceScope, Preferences, Profile, Separator, Tone as Filter, WheelAction,
};
use sumiya_i18n::{Named, percent, t, t_args};
use sumiya_services::reading::Enhanced;

const WIDTH: f32 = 372.;
const EDGE: f32 = 18.;
const TALLEST: f32 = 860.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Page,
    Image,
    Hands,
    Better,
}

/// A name and a small control on one line.
fn line(title: Cow<'static, str>, control: El) -> El {
    row()
        .w_full()
        .min_h((touch(40., 48.) * frame().text).round())
        .gap(12.)
        .center_y()
        .child(
            label(title, body(13., 520.), p().ink)
                .grow(1.)
                .shrink()
                .wrap(),
        )
        .child(control)
}
/// A name over a control that needs the whole width.
fn stack(title: Cow<'static, str>, control: El) -> El {
    col()
        .w_full()
        .py(7.)
        .gap(8.)
        .child(label(title, body(13., 520.), p().ink))
        .child(control)
}
fn head(title: Cow<'static, str>) -> El {
    col()
        .w_full()
        .pt(18.)
        .pb(5.)
        .gap(7.)
        .child(
            label(title, display(16., 620.), p().ink)
                .role("heading")
                .level(3),
        )
        .child(rule())
}
fn hint(words: Cow<'static, str>) -> El {
    label(
        words,
        body(12., 450.).lh((17. * frame().text).round()),
        p().ink3,
    )
    .w_full()
    .wrap()
    .py(4.)
}

/// One of the values of an enum, from a list that opens.
fn choice<T: Named + PartialEq>(
    ui: &Ui,
    key: &'static str,
    title: &'static str,
    current: T,
    set: impl Fn(&mut Ui, T) + Clone + 'static,
) -> El {
    let options = T::CHOICES.iter().map(|v| v.name()).collect();
    let at = T::CHOICES.iter().position(|v| *v == current);
    select(ui, key, t(title), options, at, 178., move |ui, i| {
        set(ui, T::CHOICES[i])
    })
}
/// All the values of a small enum, side by side over the whole width.
fn row_of<T: Named + PartialEq>(
    key: &str,
    width: f32,
    current: T,
    set: impl Fn(&mut Ui, T) + Clone + 'static,
) -> El {
    let names: Vec<_> = T::CHOICES.iter().map(|v| v.name()).collect();
    let at = T::CHOICES.iter().position(|v| *v == current);
    let seg = (width - 4.) / names.len() as f32 / frame().text;
    segmented(key, &names, at, seg.floor(), move |ui, i| {
        set(ui, T::CHOICES[i])
    })
}

impl Reader {
    /// A switch over one preference.
    fn flag(
        &self,
        key: &'static str,
        title: &'static str,
        on: bool,
        set: fn(&mut Preferences, bool),
    ) -> El {
        line(
            t(title),
            switch(key, t(title), on, move |ui, on| {
                act(ui, |r, ui| r.change(ui, |p| set(p, on)))
            }),
        )
    }
    /// A slider with its name and its value over it.
    fn scale(
        &self,
        key: &'static str,
        title: &'static str,
        value: f32,
        shown: String,
        range: Range,
        set: impl Fn(&mut Ui, f32) + Clone + 'static,
    ) -> El {
        let c = p();
        let changed = (value - range.neutral).abs() > range.step / 2.;
        col()
            .w_full()
            .pt(6.)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .child(
                        label(t(title), body(13., 520.), c.ink)
                            .grow(1.)
                            .shrink()
                            .truncate(),
                    )
                    .child(
                        label(
                            shown,
                            figures(13.5, 580.),
                            if changed { c.accent_ink } else { c.ink2 },
                        )
                        .nowrap(),
                    ),
            )
            .child(slider(key, t(title), value, range, self.inner(), set))
    }
    /// The width inside the panel.
    fn inner(&self) -> f32 {
        panel_width() - 2. * EDGE - 6.
    }

    pub(super) fn options(&self, ui: &Ui) -> El {
        let mut tabs = vec![
            ("page", &icons::PAGE_SINGLE, t("reader-tab-page")),
            ("image", &icons::ADJUST, t("reader-tab-image")),
            ("hands", &icons::DRAG, t("reader-tab-hands")),
        ];
        if self.engine.enhances() {
            tabs.push(("better", &icons::SPARK, t("reader-tab-better")));
        }
        const TABS: [Tab; 4] = [Tab::Page, Tab::Image, Tab::Hands, Tab::Better];
        let names: Vec<_> = tabs.iter().map(|tab| tab.2.clone()).collect();
        let at = TABS
            .iter()
            .position(|tab| *tab == self.chrome.tab)
            .filter(|i| *i < names.len())
            .unwrap_or(0);
        let seg = ((self.inner() + 6. - 4.) / names.len() as f32 / frame().text).floor();
        let content = match TABS[at] {
            Tab::Page => self.page_tab(ui),
            Tab::Image => self.image_tab(ui),
            Tab::Hands => self.hands_tab(ui),
            Tab::Better => self.better_tab(ui),
        };
        let mut shell = side_panel("options", t("reader-options"), true, panel_width())
            .child(row().w_full().px(EDGE).pt(14.).pb(10.).child(segmented(
                "options-tab",
                &names,
                Some(at),
                seg,
                |ui, i| {
                    act(ui, |r, _| r.chrome.tab = TABS[i]);
                },
            )))
            .child(rule())
            .child(
                scrolling(
                    col()
                        .key(format!("options-{at}"))
                        .w_full()
                        .grow(1.)
                        .shrink()
                        .min_h(0.)
                        .scroll(ScrollSpec::default())
                        .child(col().w_full().px(EDGE).pb(18.).child(content)),
                )
                .grow(1.)
                .shrink()
                .min_h(0.),
            );
        if matches!(TABS[at], Tab::Page | Tab::Image) {
            shell = shell.child(rule()).child(self.scopes(ui));
        }
        shell
    }

    /// Read this like other works of a kind, the way the reader set that kind up.
    fn use_preset(&mut self, ui: &mut Ui, kind: ContentKind) {
        let (app, page) = (self.app.clone(), self.ctx.page);
        ui.act(
            async move { app.reading_presets().await },
            move |ui, all, _| {
                let Some((_, preset, _)) = all.into_iter().find(|(k, ..)| *k == kind) else {
                    return;
                };
                ui.with_page::<Self, _>(page, |r, ui| {
                    r.change(ui, |p| {
                        // The kind of work decides the arrangement, not the colours.
                        let kept = (p.adjust, p.style, p.zones);
                        *p = preset;
                        (p.adjust, p.style, p.zones) = kept;
                    });
                });
            },
        );
    }
    /// For what the changes are kept, and the way back.
    fn scopes(&self, ui: &Ui) -> El {
        let Some(book) = self.book() else { return el() };
        let manga = &book.open.manga;
        let mut all = vec![
            (
                PreferenceScope::Chapter(self.chapter),
                "reader-scope-chapter",
            ),
            (PreferenceScope::Manga(manga.id), "reader-scope-manga"),
        ];
        if !manga.source.is_local() {
            all.push((PreferenceScope::Source(manga.source), "reader-scope-source"));
        }
        all.push((PreferenceScope::Global, "reader-scope-global"));
        let names = all.iter().map(|(_, key)| t(key)).collect();
        let at = all.iter().position(|(scope, _)| *scope == self.scope);
        let own = self
            .prefs_from
            .is_some_and(|s| s != PreferenceScope::Global);
        let c = p();
        let scopes: Vec<_> = all.iter().map(|(scope, _)| *scope).collect();
        let mut foot = col().w_full().px(EDGE).pt(10.).pb(12.).gap(8.).child(
            row()
                .w_full()
                .gap(12.)
                .center_y()
                .child(
                    label(t("reader-scope"), body(12.5, 500.), c.ink2)
                        .grow(1.)
                        .shrink()
                        .wrap(),
                )
                .child(select(
                    ui,
                    "scope",
                    t("reader-scope"),
                    names,
                    at,
                    164.,
                    move |ui, i| {
                        act(ui, |r, ui| r.set_scope(ui, scopes[i]));
                    },
                )),
        );
        if own {
            foot = foot.child(
                button("scope-reset", t("reader-scope-reset"))
                    .quiet()
                    .glyph(&icons::RESTORE)
                    .on(|ui, _| act(ui, |r, ui| r.reset_scope(ui))),
            );
        }
        foot
    }

    fn page_tab(&self, ui: &Ui) -> El {
        let pr = &self.prefs;
        let strip = pr.layout == Mode::Strip;
        let whole = Range {
            min: 0.,
            max: 64.,
            step: 1.,
            neutral: 0.,
        };
        let mut list = col()
            .w_full()
            .pt(8.)
            .child(line(
                t("reader-preset"),
                choice(
                    ui,
                    "preset",
                    "pref-preset",
                    pr.preset,
                    |ui, kind: ContentKind| {
                        act(ui, |r, ui| r.use_preset(ui, kind));
                    },
                ),
            ))
            .child(line(t("pref-layout"), bars::layouts(pr.layout)))
            .child(line(t("pref-fit"), bars::fits(ui, pr.fit, 178.)))
            .child(self.flag("rtl", "pref-rtl", pr.rtl, |p, on| p.rtl = on));
        if pr.layout == Mode::Double {
            list = list
                .child(self.flag("cover", "pref-cover", pr.cover, |p, on| p.cover = on))
                .child(self.flag(
                    "smart-pairs",
                    "pref-smart-pairs",
                    pr.smart_pairs,
                    |p, on| p.smart_pairs = on,
                ))
                .child(line(
                    t("command-reader-shift-pairs"),
                    tool(
                        "shift-pairs",
                        &icons::MIGRATE,
                        t("command-reader-shift-pairs"),
                        |ui, _| {
                            act(ui, |r, _| r.shift_pairs());
                        },
                    )
                    .fill(p().raised),
                ));
        }
        if matches!(pr.layout, Mode::Single | Mode::Vertical) {
            list = list.child(self.flag("split", "pref-split", pr.split, |p, on| p.split = on));
        }
        if !strip {
            list = list.child(self.flag("guided", "pref-guided", pr.guided, |p, on| p.guided = on));
        }
        list = list.child(self.flag("crop", "pref-crop", pr.style.crop, |p, on| {
            p.style.crop = on
        }));
        list = list.child(
            self.flag("continuous", "pref-continuous", pr.continuous, |p, on| {
                p.continuous = on
            }),
        );

        list = list.child(head(t("reader-around")));
        list = list.child(line(
            t("pref-background"),
            choice(
                ui,
                "background",
                "pref-background",
                pr.background,
                |ui, v: Backdrop| {
                    act(ui, |r, ui| r.change(ui, |p| p.background = v));
                },
            ),
        ));
        if strip || pr.layout == Mode::Double {
            list = list.child(self.scale(
                "gap",
                "pref-gap",
                f32::from(pr.gap),
                pr.gap.to_string(),
                whole,
                |ui, v| {
                    act(ui, |r, ui| r.change(ui, |p| p.gap = v as u8));
                },
            ));
        }
        if strip {
            list = list
                .child(self.scale(
                    "margin",
                    "pref-margin",
                    f32::from(pr.margin),
                    percent(f64::from(pr.margin) / 100.),
                    Range { max: 45., ..whole },
                    |ui, v| act(ui, |r, ui| r.change(ui, |p| p.margin = v as u8)),
                ))
                .child(line(
                    t("pref-separator"),
                    choice(
                        ui,
                        "separator",
                        "pref-separator",
                        pr.separator,
                        |ui, v: Separator| {
                            act(ui, |r, ui| r.change(ui, |p| p.separator = v));
                        },
                    ),
                ));
        } else {
            list = list.child(stack(
                t("pref-transition"),
                row_of(
                    "transition",
                    self.inner(),
                    pr.transition,
                    |ui, v: PageTransition| {
                        act(ui, |r, ui| r.change(ui, |p| p.transition = v));
                    },
                ),
            ));
        }
        list
    }

    fn image_tab(&self, ui: &Ui) -> El {
        let a = self.prefs.adjust;
        let signed = Range {
            min: -1.,
            max: 1.,
            step: 0.02,
            neutral: 0.,
        };
        let bar = |key: &'static str,
                   title: &'static str,
                   value: f32,
                   shown: String,
                   range: Range,
                   set: fn(&mut Adjust, f32)| {
            self.scale(key, title, value, shown, range, move |ui, v| {
                act(ui, |r, ui| r.change(ui, |p| set(&mut p.adjust, v)));
            })
        };
        let plus = |v: f32| {
            format!("{:+.0}", v * 100.)
                .replace("+0", "0")
                .replace("-0", "0")
        };
        col()
            .w_full()
            .pt(8.)
            .child(line(
                t("adjust-tone"),
                choice(ui, "tone", "adjust-tone", a.tone, |ui, v: Filter| {
                    act(ui, |r, ui| r.change(ui, |p| p.adjust.tone = v));
                }),
            ))
            .child(bar(
                "brightness",
                "adjust-brightness",
                a.brightness,
                plus(a.brightness),
                signed,
                |a, v| a.brightness = v,
            ))
            .child(bar(
                "contrast",
                "adjust-contrast",
                a.contrast,
                plus(a.contrast),
                signed,
                |a, v| a.contrast = v,
            ))
            .child(bar(
                "gamma",
                "adjust-gamma",
                a.gamma,
                format!("{:.2}", a.gamma),
                Range {
                    min: 0.3,
                    max: 3.,
                    step: 0.05,
                    neutral: 1.,
                },
                |a, v| a.gamma = v,
            ))
            .child(bar(
                "saturation",
                "adjust-saturation",
                a.saturation,
                percent(f64::from(a.saturation)),
                Range {
                    min: 0.,
                    max: 2.,
                    step: 0.02,
                    neutral: 1.,
                },
                |a, v| a.saturation = v,
            ))
            .child(bar(
                "temperature",
                "adjust-temperature",
                a.temperature,
                plus(a.temperature),
                signed,
                |a, v| a.temperature = v,
            ))
            .child(bar(
                "sharpness",
                "adjust-sharpness",
                a.sharpness,
                percent(f64::from(a.sharpness)),
                Range {
                    min: 0.,
                    max: 1.,
                    step: 0.02,
                    neutral: 0.,
                },
                |a, v| a.sharpness = v,
            ))
            .child(head(t("reader-levels")))
            .child(bar(
                "black",
                "adjust-black",
                a.black,
                percent(f64::from(a.black)),
                Range {
                    min: 0.,
                    max: 0.9,
                    step: 0.01,
                    neutral: 0.,
                },
                |a, v| a.black = v.min(a.white - 0.05),
            ))
            .child(bar(
                "white",
                "adjust-white",
                a.white,
                percent(f64::from(a.white)),
                Range {
                    min: 0.1,
                    max: 1.,
                    step: 0.01,
                    neutral: 1.,
                },
                |a, v| a.white = v.max(a.black + 0.05),
            ))
            .child(
                row().pt(12.).child(
                    button("adjust-reset", t("adjust-reset"))
                        .glyph(&icons::RESTORE)
                        .disabled(a.is_neutral())
                        .on(|ui, _| {
                            act(ui, |r, ui| r.change(ui, |p| p.adjust = Adjust::default()))
                        }),
                ),
            )
    }

    fn hands_tab(&self, ui: &Ui) -> El {
        let s = &ui.settings().reader;
        let flag = |key: &'static str,
                    title: &'static str,
                    on: bool,
                    set: fn(&mut sumiya_core::ReaderSettings, bool)| {
            line(
                t(title),
                switch(key, t(title), on, move |ui, on| {
                    ui.change(|s| set(&mut s.reader, on))
                }),
            )
        };
        let bar = |key,
                   title,
                   value: f32,
                   shown,
                   range,
                   set: fn(&mut sumiya_core::ReaderSettings, f32)| {
            self.scale(key, title, value, shown, range, move |ui, v| {
                ui.change(|s| set(&mut s.reader, v))
            })
        };
        let pr = &self.prefs;
        col()
            .w_full()
            .pt(8.)
            // A mouse beside a phone is rare: Settings has these for it.
            .children((!frame().mobile).then(|| {
                line(
                    t("set-reader-wheel"),
                    choice(
                        ui,
                        "wheel",
                        "set-reader-wheel",
                        s.wheel,
                        |ui, v: WheelAction| ui.change(|s| s.reader.wheel = v),
                    ),
                )
            }))
            .child(line(t("set-reader-double-click"), {
                let options: Vec<DoubleClick> = double_taps(s.double_click).collect();
                let current = options.iter().position(|v| *v == s.double_click);
                select(
                    ui,
                    "double-click",
                    t("set-reader-double-click"),
                    options.iter().map(|v| v.name()).collect(),
                    current,
                    178.,
                    move |ui, i| ui.change(|s| s.reader.double_click = options[i]),
                )
            }))
            .children((!frame().mobile).then(|| {
                flag(
                    "zoom-at-pointer",
                    "set-reader-zoom-at-pointer",
                    s.zoom_at_pointer,
                    |s, on| s.zoom_at_pointer = on,
                )
            }))
            .child(self.scale(
                "zones",
                "pref-zones",
                f32::from(pr.zones),
                if pr.zones == 0 {
                    t("off").into_owned()
                } else {
                    percent(f64::from(pr.zones) / 100.)
                },
                Range {
                    min: 0.,
                    max: 45.,
                    step: 1.,
                    neutral: 25.,
                },
                |ui, v| act(ui, |r, ui| r.change(ui, |p| p.zones = v as u8)),
            ))
            .children((!frame().mobile).then(|| {
                bar(
                    "scroll-speed",
                    "set-reader-scroll-speed",
                    s.scroll_speed,
                    percent(f64::from(s.scroll_speed)),
                    Range {
                        min: 0.25,
                        max: 4.,
                        step: 0.05,
                        neutral: 1.,
                    },
                    |s, v| s.scroll_speed = v,
                )
            }))
            .child(bar(
                "inertia",
                "set-reader-inertia",
                s.inertia,
                percent(f64::from(s.inertia)),
                Range {
                    min: 0.,
                    max: 1.,
                    step: 0.05,
                    neutral: 0.5,
                },
                |s, v| s.inertia = v,
            ))
            .child(self.scale(
                "preload",
                "pref-preload",
                f32::from(pr.preload),
                pr.preload.to_string(),
                Range {
                    min: 1.,
                    max: 20.,
                    step: 1.,
                    neutral: 3.,
                },
                |ui, v| act(ui, |r, ui| r.change(ui, |p| p.preload = v as u8)),
            ))
            .child(head(t("reader-bars")))
            .children((!frame().mobile).then(|| {
                flag("immersive", "set-reader-immersive", s.immersive, |s, on| {
                    s.immersive = on
                })
            }))
            .child(flag(
                "show-chapter",
                "set-reader-show-chapter",
                s.show_chapter,
                |s, on| s.show_chapter = on,
            ))
            .child(flag(
                "show-page",
                "set-reader-show-page",
                s.show_page,
                |s, on| s.show_page = on,
            ))
            .child(flag(
                "show-line",
                "set-reader-show-progress-line",
                s.show_progress_line,
                |s, on| s.show_progress_line = on,
            ))
            .child(flag(
                "show-clock",
                "set-reader-show-clock",
                s.show_clock,
                |s, on| s.show_clock = on,
            ))
            .child(flag(
                "show-battery",
                "set-reader-show-battery",
                s.show_battery,
                |s, on| s.show_battery = on,
            ))
            .child(head(t("reader-lens")))
            .child(bar(
                "lens-zoom",
                "set-reader-lens-zoom",
                s.lens_zoom,
                format!("{:.2}×", s.lens_zoom),
                Range {
                    min: 1.25,
                    max: 8.,
                    step: 0.25,
                    neutral: 2.5,
                },
                |s, v| s.lens_zoom = v,
            ))
            .child(bar(
                "lens-size",
                "set-reader-lens-size",
                f32::from(s.lens_size),
                s.lens_size.to_string(),
                Range {
                    min: 120.,
                    max: 640.,
                    step: 20.,
                    neutral: 260.,
                },
                |s, v| s.lens_size = v as u16,
            ))
            .child(head(t("reader-advance")))
            .child(bar(
                "advance-seconds",
                "set-reader-advance-seconds",
                s.advance_seconds,
                t_args(
                    "reader-advance-seconds",
                    &[("seconds", &format!("{:.0}", s.advance_seconds))],
                ),
                Range {
                    min: 1.,
                    max: 60.,
                    step: 1.,
                    neutral: 8.,
                },
                |s, v| s.advance_seconds = v,
            ))
            .child(bar(
                "advance-speed",
                "set-reader-advance-speed",
                s.advance_speed,
                t_args(
                    "reader-advance-speed",
                    &[("points", &format!("{:.0}", s.advance_speed))],
                ),
                Range {
                    min: 10.,
                    max: 400.,
                    step: 5.,
                    neutral: 60.,
                },
                |s, v| s.advance_speed = v,
            ))
            .child(head(t("reader-session")))
            .child(line(
                t("reader-incognito-short"),
                switch(
                    "incognito",
                    t("reader-incognito-short"),
                    ui.settings().privacy.incognito,
                    |ui, on| {
                        ui.change(|s| s.privacy.incognito = on);
                    },
                ),
            ))
            .child(flag(
                "keep-awake",
                "set-reader-keep-awake",
                s.keep_awake,
                |s, on| s.keep_awake = on,
            ))
            .child(flag(
                "controller",
                "set-reader-controller",
                s.controller,
                |s, on| s.controller = on,
            ))
    }

    fn better_tab(&self, ui: &Ui) -> El {
        let s = &ui.settings().upscaling;
        let page = self
            .pages_on_screen()
            .map(|(page, _)| sumiya_core::PageId::new(self.chapter, page));
        let view = page.and_then(|p| self.engine.view(p));
        let enhanced = view.map(|v| v.enhanced).unwrap_or_default();
        let show_button =
            frame().mobile && matches!(enhanced, Enhanced::None | Enhanced::Failed(_));
        let state = match enhanced {
            Enhanced::None => t("reader-state-original").into_owned(),
            Enhanced::Working(done) => t_args(
                "reader-state-working",
                &[("done", &percent(f64::from(done)))],
            ),
            Enhanced::Ready(f) => t_args("reader-state-better", &[("factor", &f.to_string())]),
            Enhanced::Failed(e) => sumiya_i18n::error(&e),
        };
        let factors = [t("auto"), Cow::Borrowed("2×"), Cow::Borrowed("4×")];
        let at = match s.factor {
            2 => 1,
            4 => 2,
            _ => 0,
        };
        let width = self.inner();
        let kind = self.compare.as_ref().map(|c| c.kind);
        col()
            .w_full()
            .pt(8.)
            .child(
                row()
                    .w_full()
                    .min_h(40.)
                    .gap(10.)
                    .center_y()
                    .child(icon(&icons::SPARK, 16.).color(p().accent_ink))
                    .child(
                        label(
                            state,
                            body(13., 520.).lh((18. * frame().text).round()),
                            p().ink,
                        )
                        .role("status")
                        .grow(1.)
                        .shrink()
                        .wrap(),
                    ),
            )
            .children(ui.enhancement_note())
            .child(if show_button {
                button("enhance-page", t("upscaling-enhance"))
                    .glyph(&icons::SPARK)
                    .on(|ui, _| act(ui, |r, _| r.toggle_original()))
            } else {
                line(
                    t("upscaling-original"),
                    switch(
                        "original",
                        t("upscaling-original"),
                        self.original,
                        |ui, _| act(ui, |r, _| r.toggle_original()),
                    ),
                )
            })
            .child(line(
                t("upscaling-compare"),
                segmented_icons(
                    "compare-kind",
                    &[
                        ("divider", &icons::COMPARE, t("command-reader-compare")),
                        ("side", &icons::SPLIT, t("command-reader-compare-side")),
                    ],
                    match kind {
                        Some(compare::Kind::Divider) => Some(0),
                        Some(compare::Kind::Side) => Some(1),
                        _ => None,
                    },
                    |ui, i| {
                        let kind = if i == 0 {
                            compare::Kind::Divider
                        } else {
                            compare::Kind::Side
                        };
                        act(ui, |r, _| r.compare_versions(kind));
                    },
                ),
            ))
            .child(head(t("upscaling-title")))
            .child(line(
                t("set-upscaling-mode"),
                choice(
                    ui,
                    "upscale-mode",
                    "set-upscaling-mode",
                    s.mode,
                    |ui, v: AutoMode| ui.change(|s| s.upscaling.mode = v),
                ),
            ))
            .child(stack(
                t("set-upscaling-factor"),
                segmented(
                    "upscale-factor",
                    &factors,
                    Some(at),
                    ((width - 4.) / 3. / frame().text).floor(),
                    |ui, i| {
                        ui.change(|s| s.upscaling.factor = [0, 2, 4][i]);
                    },
                ),
            ))
            .child(line(
                t("set-upscaling-profile"),
                choice(
                    ui,
                    "upscale-profile",
                    "set-upscaling-profile",
                    s.profile,
                    |ui, v: Profile| {
                        ui.change(|s| s.upscaling.profile = v);
                    },
                ),
            ))
            .child(line(
                t("set-upscaling-noise"),
                choice(
                    ui,
                    "upscale-noise",
                    "set-upscaling-noise",
                    s.noise,
                    |ui, v: Noise| ui.change(|s| s.upscaling.noise = v),
                ),
            ))
            .child(self.scale(
                "upscale-ahead",
                "set-upscaling-ahead",
                f32::from(s.ahead),
                s.ahead.to_string(),
                Range {
                    min: 0.,
                    max: 16.,
                    step: 1.,
                    neutral: 2.,
                },
                |ui, v| ui.change(|s| s.upscaling.ahead = v as u8),
            ))
            .child(hint(t("reader-better-hint")))
    }
}

pub fn panel_width() -> f32 {
    let f = frame();
    let room = f.w - f.safe[1] - f.safe[3];
    if f.landscape() {
        f.side_width()
    } else if f.phone() {
        room
    } else {
        (WIDTH * f.text.min(1.2)).round().min(room - 20.)
    }
}
/// A panel at one side of the window, between the bars.
pub fn side_panel(key: &'static str, title: Cow<'static, str>, right: bool, width: f32) -> El {
    let c = p();
    let f = frame();
    if f.landscape() {
        return col()
            .key(format!("{key}-panel"))
            .role("dialog")
            .label(title)
            .pin(
                (!right).then_some(f.safe[3]),
                Some(f.safe[0]),
                right.then_some(f.safe[1]),
                Some(f.safe[2]),
            )
            .w(width)
            .fill(c.surface)
            .shadow(20., 48., c.shadow)
            .modal(true, |ui: &mut Ui| act(ui, |r, _| r.chrome.panel = None))
            .transition(from_side());
    }
    let inset = if f.phone() { 0. } else { 10. };
    col()
        .key(format!("{key}-panel"))
        .role("dialog")
        .label(title)
        .pin(
            if right { None } else { Some(f.safe[3] + inset) },
            Some(top() + inset),
            if right { Some(f.safe[1] + inset) } else { None },
            None,
        )
        // As tall as the window allows, but not an empty wall on a tall one.
        .h((f.h - top() - dock() - 2. * inset).clamp(0., TALLEST))
        .w(width)
        .radius(6.)
        .clip_rounded(6.)
        .fill(c.surface)
        .border(1., c.line_strong)
        .shadow(4., 10., c.shadow)
        .shadow(20., 48., c.shadow)
        .transition(from_side())
}
