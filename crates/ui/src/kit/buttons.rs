use super::*;
use crate::Ui;
use rune::LoopSpec;

pub fn label(value: impl Into<Cow<'static, str>>, style: TextStyle, color: Color) -> El {
    text(value.into()).font(style).color(color)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// The one action the screen is for.
    Primary,
    Plain,
    /// No fill until hovered.
    Quiet,
    Danger,
}

/// A labelled button being put together. Ends with [`Button::on`].
pub struct Button {
    key: String,
    title: Cow<'static, str>,
    tone: Tone,
    glyph: Option<&'static Icon>,
    busy: bool,
    disabled: bool,
    wide: bool,
    menu: bool,
}
pub fn button(key: impl Into<String>, title: impl Into<Cow<'static, str>>) -> Button {
    Button {
        key: key.into(),
        title: title.into(),
        tone: Tone::Plain,
        glyph: None,
        busy: false,
        disabled: false,
        wide: false,
        menu: false,
    }
}
impl Button {
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
    pub fn primary(self) -> Self {
        self.tone(Tone::Primary)
    }
    pub fn quiet(self) -> Self {
        self.tone(Tone::Quiet)
    }
    pub fn danger(self) -> Self {
        self.tone(Tone::Danger)
    }
    pub fn glyph(mut self, glyph: &'static Icon) -> Self {
        self.glyph = Some(glyph);
        self
    }
    /// Its work is under way: the glyph turns.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// Takes the whole width it is given.
    pub fn wide(mut self) -> Self {
        self.wide = true;
        self
    }
    /// Shows that a menu opens under it.
    pub fn menu(mut self) -> Self {
        self.menu = true;
        self
    }
    pub fn on(self, press: impl Fn(&mut Ui, &mut Tx) + 'static) -> El {
        let c = p();
        let (fill, ink, hover) = match self.tone {
            Tone::Primary => (c.accent, c.on_accent, Color::BLACK.alpha(0.09)),
            Tone::Plain => (c.raised, c.ink, c.hover),
            Tone::Quiet => (Color::TRANSPARENT, c.ink2, c.hover),
            Tone::Danger => (c.raised, c.danger, c.hover),
        };
        let mut face = row()
            .key(self.key)
            .role("button")
            .label(self.title.clone())
            .focusable(!self.disabled)
            .disabled(self.disabled)
            .no_window_drag()
            .min_w(touch(0., 48.))
            .min_h((touch(32., 42.) * frame().text).round().max(touch(0., 48.)))
            .px(if self.glyph.is_some() || self.busy {
                11.
            } else {
                13.
            })
            .gap(7.)
            .center()
            .radius(4.)
            .fill(fill)
            .hover(hover)
            .press(c.press)
            .press_scale(0.97)
            .cursor(Cursor::Pointer);
        if self.disabled {
            face = face.opacity(0.45);
        }
        if self.wide {
            face = face.w_full();
        }
        if self.busy {
            face = face.child(spinner(16., ink));
        } else if let Some(glyph) = self.glyph {
            face = face.child(icon(glyph, 16.).color(ink));
        }
        let caption = label(self.title, body(13., 600.), ink);
        if frame().mobile {
            face = face
                .max_w(room() - 32.)
                .child(caption.shrink().wrap().align(Align::Center));
        } else {
            face = face.child(caption.nowrap());
        }
        if self.menu {
            face = face
                .has_popup(rune::HasPopup::Menu)
                .child(icon(&icons::DOWN, 13.).color(ink).opacity(0.7));
        }
        face.on_press(press)
    }
}

/// A glyph-only control. Its name lives in the tooltip and the accessibility label.
pub fn tool(
    key: impl Into<String>,
    glyph: &'static Icon,
    tip: impl Into<Cow<'static, str>>,
    press: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    tool_state(key, glyph, tip, false, press)
}
pub fn tool_state(
    key: impl Into<String>,
    glyph: &'static Icon,
    tip: impl Into<Cow<'static, str>>,
    active: bool,
    press: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    let c = p();
    let tip = tip.into();
    let side = touch(32., 48.);
    let tool = row().key(key.into()).role("button").label(tip.clone());
    (if frame().mobile { tool } else { tool.help(tip) })
        .focusable(true)
        .no_window_drag()
        .size(side, side)
        .center()
        .radius(4.)
        .fill(if active {
            c.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .hover(c.hover)
        .press(c.press)
        .press_scale(0.94)
        .cursor(Cursor::Pointer)
        .child(icon(glyph, touch(17., 21.)).color(if active { c.accent_ink } else { c.ink2 }))
        .on_press(press)
}

/// Selection on a touch screen: count and select-all stay visible. A named menu
/// replaces a strip of unlabeled tools that could slide off the right edge.
pub fn selection_bar(
    n: usize,
    clear: fn(&mut Ui),
    all: fn(&mut Ui),
    more: fn(&mut Ui, &mut Tx),
) -> El {
    use sumiya_i18n::{t, t_args};
    let c = p();
    let count = t_args("selected-count", &[("count", &n.to_string())]);
    row()
        .key("bulk")
        .role("toolbar")
        .label(count.clone())
        .pin(Some(0.), None, Some(0.), Some(0.))
        .px(8.)
        .py(6.)
        .gap(6.)
        .center_y()
        .fill(c.surface)
        .border_sides([1., 0., 0., 0.], c.line)
        .child(tool(
            "bulk-close",
            &icons::CLOSE,
            t("select-none"),
            move |ui, _| clear(ui),
        ))
        .child(
            label(count, body(14., 620.), c.ink)
                .grow(1.)
                .shrink()
                .wrap()
                .live_region(rune::LiveRegion::Polite),
        )
        .child(tool(
            "bulk-all",
            &icons::CHECK_ALL,
            t("select-all"),
            move |ui, _| all(ui),
        ))
        .child(
            button("bulk-more", t("more"))
                .primary()
                .disabled(n == 0)
                .on(more),
        )
}

/// A filter that is either applied or not.
pub fn chip(
    key: impl Into<String>,
    title: impl Into<Cow<'static, str>>,
    on: bool,
    press: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    let c = p();
    let title = title.into();
    row()
        .key(key.into())
        .role("button")
        .label(title.clone())
        .checked(on)
        .focusable(true)
        .no_window_drag()
        .min_w(touch(0., 48.))
        .h((touch(28., 36.) * frame().text).round().max(touch(0., 48.)))
        .px(touch(10., 12.))
        .center()
        .radius(3.)
        .fill(if on {
            c.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .border(1., if on { c.accent_ink.alpha(0.55) } else { c.line })
        .hover(c.hover)
        .press(c.press)
        .cursor(Cursor::Pointer)
        .child(
            label(
                title,
                body(12.5, if on { 620. } else { 500. }),
                if on { c.accent_ink } else { c.ink2 },
            )
            .nowrap(),
        )
        .on_press(press)
}
/// A fact about the item beside it: a genre, a language code, a rating.
pub fn tag(title: impl Into<Cow<'static, str>>) -> El {
    let c = p();
    row()
        .h((22. * frame().text).round())
        .px(7.)
        .center()
        .radius(2.)
        .border(1., c.line)
        .child(label(title, body(11.5, 520.), c.ink2).nowrap())
}
/// The same, filled with the spot colour: something the reader did or chose.
pub fn badge(title: impl Into<Cow<'static, str>>) -> El {
    let c = p();
    row()
        .h((20. * frame().text).round())
        .min_w(22.)
        .px(6.)
        .center()
        .radius(2.)
        .fill(c.accent)
        .child(label(title, figures(12.5, 700.), c.on_accent).nowrap())
}

pub fn spinner(size: f32, color: Color) -> El {
    icon(&icons::SPIN, size)
        .color(color)
        .looping(LoopSpec::rotation(0.85).essential(true))
}
/// Work with no known length: a short run of ink sweeping the top of the page.
pub fn working(width: f32, top: f32) -> El {
    let run = (width * 0.22).clamp(90., 260.);
    el().key("working")
        .absolute(0., top)
        .size(width, 2.)
        .clip_rounded(0.)
        .inert()
        .a11y_hidden()
        .transition(transition(false))
        .enter_delay(0.25)
        .child(
            el().size(run, 2.)
                .fill(p().accent)
                .looping(LoopSpec::slide(1.25, [-run, 0.], [width, 0.]).essential(true)),
        )
}
/// Determinate progress on a thin rule.
pub fn meter(fraction: f32) -> El {
    meter_with(fraction, 3., p().accent)
}
pub fn meter_with(fraction: f32, height: f32, color: Color) -> El {
    el().w_full()
        .h(height)
        .radius(height / 2.)
        .fill(p().line)
        .motion(rune::tok::motion::GLIDE)
        .child(
            el().h(height)
                .w_frac(fraction.clamp(0., 1.))
                .radius(height / 2.)
                .fill(color),
        )
}

/// Five stars over a 1–100 score, in steps of half a star. Pressing the current value
/// clears it.
pub fn stars(
    key: &str,
    value: Option<u8>,
    set: impl Fn(&mut Ui, Option<u8>) + Clone + 'static,
) -> El {
    let c = p();
    let current = value.unwrap_or(0);
    let mut line = row()
        .key(key.to_owned())
        .role("slider")
        .label(sumiya_i18n::t("rating"))
        .range_value(f64::from(current), 0., 100.)
        .focusable(true)
        .center_y();
    let step = set.clone();
    line = line.on_step(move |ui: &mut Ui, by, _| {
        let next = (i32::from(current) + by * 10).clamp(0, 100) as u8;
        step(ui, (next > 0).then_some(next));
    });
    let (width, height, size) = if frame().mobile {
        (40., 48., 32.)
    } else {
        (22., 24., 20.)
    };
    let (x, y) = ((width - size) / 2., (height - size) / 2.);
    if frame().mobile {
        let rate = set.clone();
        line = line
            .range_step(10.)
            .press_scale(0.98)
            .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                if let Some(at) = tx.press_point() {
                    let score = ((at.x / at.w * 10.).floor() as u8).min(9) * 10 + 10;
                    rate(ui, (score != current).then_some(score));
                }
            });
    }
    for star in 0..5u8 {
        let filled = |half: u8| current >= star * 20 + half * 10;
        let mut cell = el().size(width, height).child(
            icon(&icons::STAR, size)
                .color(if filled(1) { c.accent } else { c.ink3 })
                .absolute(x, y),
        );
        if filled(1) {
            // Half a star is the solid glyph behind a clip.
            cell = cell.child(
                el().absolute(x, y)
                    .size(if filled(2) { size } else { size / 2. }, size)
                    .clip_rounded(0.)
                    .child(icon(&icons::STAR_ON, size).color(c.accent)),
            );
        }
        if frame().mobile {
            line = line.child(cell);
            continue;
        }
        for half in 1..=2u8 {
            let score = star * 20 + half * 10;
            let set = set.clone();
            cell = cell.child(
                el().key(format!("{key}-{score}"))
                    .absolute(if half == 1 { 0. } else { 11. }, 0.)
                    .size(11., 24.)
                    .cursor(Cursor::Pointer)
                    .on_press(move |ui: &mut Ui| {
                        set(ui, (current != score).then_some(score));
                    }),
            );
        }
        line = line.child(cell);
    }
    line
}
