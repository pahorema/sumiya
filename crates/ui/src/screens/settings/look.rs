//! Themes drawn small, spot colours, the picker of a colour, the entries of the sidebar and
//! of the home page, languages.
use super::own::Own;
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, dialog},
    screens::{
        feed,
        home::{MovedSection, place},
    },
    theme,
};
use rune::TextEdit;
use sumiya_core::{AccentChoice, Appearance, HomeSection, HomeSlot, Theme};
use sumiya_i18n::{Named, language_name, t, t_args};

// ── Themes ───────────────────────────────────────────────────────────────────────────
/// A window of the application as this theme would paint it.
fn preview(a: &Appearance, dark: bool, size: (f32, f32)) -> El {
    let c = theme::palette(a, dark, theme::windows_accent(), None);
    let (w, h) = size;
    let bar = |x: f32, y: f32, wide: f32, tall: f32, ink: Color| {
        el().absolute(x, y).size(wide, tall).radius(1.).fill(ink)
    };
    if frame().phone() {
        let mut face = el()
            .size(w, h)
            .fill(c.bg)
            .child(bar(8., 7., w * 0.42, 4., c.ink))
            .child(bar(w - 14., 6., 6., 6., c.accent))
            .child(bar(0., h - 12., w, 12., c.rail));
        for i in 0..3 {
            let x = 7. + i as f32 * (w - 10.) / 3.;
            face = face
                .child(bar(
                    x,
                    16.,
                    (w - 24.) / 3.,
                    h - 32.,
                    if i == 1 { c.raised } else { c.surface },
                ))
                .child(bar(
                    x + 7.,
                    h - 9.,
                    7.,
                    5.,
                    if i == 0 { c.accent } else { c.ink3 },
                ));
        }
        return face;
    }
    let rail = (w * 0.24).round();
    let mut face = el()
        .size(w, h)
        .fill(c.bg)
        .child(el().absolute(0., 0.).size(rail, h).fill(c.rail));
    face = face
        .child(bar(7., 8., 7., 7., c.accent))
        .child(bar(17., 9., rail - 25., 4., c.ink))
        .child(
            el().absolute(5., 23.)
                .size(rail - 10., 9.)
                .radius(2.)
                .fill(c.raised),
        )
        .child(bar(0., 24., 2., 7., c.accent))
        .child(bar(9., 26., rail - 22., 3., c.ink));
    for n in 0..3 {
        face = face.child(bar(
            9.,
            39. + 10. * n as f32,
            rail - 24. + 4. * (n % 2) as f32,
            3.,
            c.ink3,
        ));
    }
    let left = rail + 10.;
    let free = w - left - 10.;
    face = face.child(bar(left, 10., free * 0.42, 6., c.ink)).child(
        el().absolute(w - 10. - 26., 8.)
            .size(26., 10.)
            .radius(2.)
            .fill(c.accent),
    );
    let each = (free - 10.) / 3.;
    for n in 0..3 {
        let x = left + (each + 5.) * n as f32;
        face = face
            .child(
                el().absolute(x, 27.)
                    .size(each, h - 27. - 18.)
                    .radius(2.)
                    .fill(if n == 1 { c.raised } else { c.surface })
                    .border(1., c.line),
            )
            .child(bar(x, h - 13., each * 0.8, 3., c.ink2));
    }
    face
}
pub fn themes(own: Own, ui: &Ui, width: f32) -> El {
    let c = p();
    let a = &ui.settings().appearance;
    let count = Theme::CHOICES.len() as f32;
    let gap = 14.;
    let cols = ((width + gap) / (touch(108., 108. * frame().text) + gap))
        .floor()
        .clamp(2., count);
    let wide = ((width - gap * (cols - 1.)) / cols).floor().min(200.);
    let tall = (wide * 0.58).round();
    let mut grid = row()
        .key("themes")
        .role("radiogroup")
        .label(t("set-appearance-theme"))
        .w_full()
        .gaps(14., gap)
        .flex_wrap();
    for &choice in Theme::CHOICES {
        let on = a.theme == choice;
        let look = Appearance {
            theme: choice,
            ..a.clone()
        };
        let mut face = el().size(wide, tall).radius(4.).clip_rounded(4.);
        face = if choice == Theme::System {
            // Both of them, one behind the other.
            let half = (wide / 2.).round();
            face.child(preview(&look, false, (wide, tall)).absolute(0., 0.))
                .child(
                    el().absolute(half, 0.)
                        .size(wide - half, tall)
                        .clip_rounded(0.)
                        .child(preview(&look, true, (wide, tall)).absolute(-half, 0.)),
                )
        } else {
            face.child(preview(&look, theme::system_dark(), (wide, tall)))
        };
        let name = choice.name();
        grid = grid.child(
            col()
                .key(format!("theme-{}", choice.code()))
                .role("radio")
                .label(name.clone())
                .checked(on)
                .focusable(true)
                .gap(8.)
                .cursor(Cursor::Pointer)
                .press_scale(0.98)
                .child(
                    el().size(wide, tall).child(face).child(
                        el().absolute(0., 0.)
                            .size(wide, tall)
                            .radius(4.)
                            .border(
                                if on { 2. } else { 1. },
                                if on { c.accent_ink } else { c.line_strong },
                            )
                            .inert(),
                    ),
                )
                .child(
                    row()
                        .w(wide)
                        .gap(6.)
                        .center_y()
                        .children(on.then(|| icon(&icons::CHECK, 14.).color(c.accent_ink)))
                        .child(
                            label(
                                name,
                                body(13., if on { 620. } else { 500. }),
                                if on { c.ink } else { c.ink2 },
                            )
                            .shrink()
                            .wrap(),
                        ),
                )
                .on_press(move |ui: &mut Ui| ui.change(|s| s.appearance.theme = choice)),
        );
    }
    let mut block = col()
        .w_full()
        .child(own.line(ui, el()))
        .child(el().w_full().pt(12.).pb(16.).child(grid));
    if a.theme == Theme::Custom {
        block = block
            .child(own_colour(ui, Slot::Ground, a.custom_ground))
            .child(own_colour(ui, Slot::Ink, a.custom_ink));
    }
    block
}

// ── Colours ──────────────────────────────────────────────────────────────────────────
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Accent,
    Ground,
    Ink,
}
impl Slot {
    fn id(self) -> &'static str {
        match self {
            Self::Accent => "appearance.custom_accent",
            Self::Ground => "appearance.custom_ground",
            Self::Ink => "appearance.custom_ink",
        }
    }
    fn of(self, a: &Appearance) -> u32 {
        match self {
            Self::Accent => a.custom_accent,
            Self::Ground => a.custom_ground,
            Self::Ink => a.custom_ink,
        }
    }
    fn set(self, ui: &mut Ui, rgb: u32) {
        ui.change(|s| {
            let a = &mut s.appearance;
            match self {
                Self::Accent => (a.accent, a.custom_accent) = (AccentChoice::Custom, rgb),
                Self::Ground => a.custom_ground = rgb,
                Self::Ink => a.custom_ink = rgb,
            }
        });
    }
}
/// How well two colours are told apart, in words and as a ratio.
fn told(ratio: f32, enough: f32) -> (String, bool) {
    let good = ratio >= enough;
    let shown = sumiya_i18n::number(f64::from((ratio * 10.).round() / 10.));
    (
        t_args(
            if good {
                "contrast-good"
            } else {
                "contrast-poor"
            },
            &[("ratio", &shown)],
        ),
        good,
    )
}
fn verdict(text: String, good: bool) -> El {
    let c = p();
    row()
        .gap(7.)
        .center_y()
        .child(
            icon(if good { &icons::CHECK } else { &icons::WARNING }, 14.).color(if good {
                c.success
            } else {
                c.danger
            }),
        )
        .child(label(text, body(12.5, 480.), c.ink2).wrap().shrink())
}
fn own_colour(ui: &Ui, slot: Slot, rgb: u32) -> El {
    let id = slot.id();
    let a = &ui.settings().appearance;
    // The ink is pushed until it can be read, so what counts is the colour chosen.
    let (text, good) = told(theme::contrast(a.custom_ink, a.custom_ground), 7.);
    let control = row()
        .gap(12.)
        .center_y()
        .children((slot == Slot::Ink).then(|| verdict(text, good)))
        .child(well(slot, rgb));
    super::line(
        id,
        super::controls::title(id),
        super::controls::hint(id),
        &[],
        None,
        control,
    )
}
/// A colour that opens its picker.
fn well(slot: Slot, rgb: u32) -> El {
    let c = p();
    row()
        .key(format!("well-{slot:?}"))
        .role("button")
        .label(format!("{} #{rgb:06X}", super::controls::title(slot.id())))
        .focusable(true)
        .h(touch(32., 48.))
        .pl(4.)
        .pr(11.)
        .gap(9.)
        .center_y()
        .radius(4.)
        .fill(c.raised)
        .hover(c.hover)
        .cursor(Cursor::Pointer)
        .child(
            el().size(24., 24.)
                .radius(3.)
                .fill(Color::srgb(rgb))
                .border(1., c.ink.alpha(0.2)),
        )
        .child(label(format!("#{rgb:06X}"), mono(12.5), c.ink))
        .on_press(move |ui: &mut Ui| Picker::open(ui, slot))
}
pub fn accents(own: Own, ui: &Ui) -> El {
    let c = p();
    let a = &ui.settings().appearance;
    let side = touch(30., 40.);
    let mut line = row()
        .key("accents")
        .role("radiogroup")
        .label(t("set-appearance-accent"))
        .gap(touch(10., 6.))
        .center_y();
    if frame().phone() {
        line = line.w_full().flex_wrap();
    }
    for &choice in AccentChoice::CHOICES {
        let on = a.accent == choice;
        let look = Appearance {
            accent: choice,
            theme: Theme::Dark,
            ..a.clone()
        };
        let shades = theme::palette(
            &look,
            true,
            theme::windows_accent(),
            ui.cover_tint().or(Some(0x7d63b8)),
        );
        let name = choice.name();
        let mut face = row()
            .size(side, side)
            .center()
            .radius(4.)
            .fill(shades.accent);
        let mark = match choice {
            AccentChoice::Windows => Some(&icons::WINDOW),
            AccentChoice::Dynamic => Some(&icons::LIBRARY),
            AccentChoice::Custom => Some(&icons::EDIT),
            _ => None,
        };
        if let Some(mark) = mark {
            face = face.child(icon(mark, 15.).color(shades.on_accent));
        }
        line = line.child(
            el().key(format!("accent-{}", choice.code()))
                .role("radio")
                .label(name.clone())
                .help(name)
                .checked(on)
                .focusable(true)
                .cursor(Cursor::Pointer)
                .size(side + 8., side + 8.)
                .radius(6.)
                .border(2., if on { c.ink } else { Color::TRANSPARENT })
                .child(face.absolute(2., 2.))
                .on_press(move |ui: &mut Ui| {
                    ui.change(|s| s.appearance.accent = choice);
                    if choice == AccentChoice::Custom {
                        Picker::open(ui, Slot::Accent);
                    }
                }),
        );
    }
    let mut block = col().w_full().child(own.line(ui, line));
    if a.accent == AccentChoice::Custom {
        // As a fill it is used as it is; for writing it is brought closer to the ink.
        let ground = c.bg;
        let ratio = {
            let (x, y) = (Color::srgb(a.custom_accent).luminance(), ground.luminance());
            (x.max(y) + 0.05) / (x.min(y) + 0.05)
        };
        let (text, good) = told(ratio, 3.);
        block = block.child(
            row()
                .w_full()
                .py(10.)
                .gaps(8., 14.)
                .center_y()
                .flex_wrap()
                .justify_end()
                .border_sides([0., 0., 1., 0.], c.line)
                .child(verdict(
                    if good {
                        text
                    } else {
                        format!("{text} {}", t("contrast-accent-note"))
                    },
                    good,
                ))
                .child(well(Slot::Accent, a.custom_accent)),
        );
    }
    block
}

/// Hue in turns, saturation and lightness from 0 to 1.
fn to_hsl(rgb: u32) -> [f32; 3] {
    let [r, g, b] = [16, 8, 0].map(|s| (rgb >> s & 255) as f32 / 255.);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (l, d) = ((max + min) / 2., max - min);
    if d < 1e-6 {
        return [0., 0., l];
    }
    let s = d / (1. - (2. * l - 1.).abs()).max(1e-6);
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.)
    } else if max == g {
        (b - r) / d + 2.
    } else {
        (r - g) / d + 4.
    };
    [h / 6., s.min(1.), l]
}
fn from_hsl([h, s, l]: [f32; 3]) -> u32 {
    let chroma = (1. - (2. * l - 1.).abs()) * s;
    let at = h.rem_euclid(1.) * 6.;
    let x = chroma * (1. - (at % 2. - 1.).abs());
    let (r, g, b) = match at as u32 {
        0 => (chroma, x, 0.),
        1 => (x, chroma, 0.),
        2 => (0., chroma, x),
        3 => (0., x, chroma),
        4 => (x, 0., chroma),
        _ => (chroma, 0., x),
    };
    let base = l - chroma / 2.;
    [r, g, b].into_iter().fold(0, |out, v| {
        out << 8 | ((v + base).clamp(0., 1.) * 255.).round() as u32
    })
}
/// `#fd83ab`, `fd83ab` or `#f8a`.
fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.trim().trim_start_matches('#');
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match digits.len() {
        6 => u32::from_str_radix(digits, 16).ok(),
        3 => digits
            .chars()
            .try_fold(0, |out, c| Some((out << 8) | (c.to_digit(16)? * 17))),
        _ => None,
    }
}

struct Picker {
    slot: Slot,
    before: Appearance,
    hsl: [f32; 3],
    hex: TextEdit,
}
const PRESETS: [u32; 10] = [
    0xfd83ab, 0xe8503a, 0xf08a3c, 0xf3c332, 0x5cb865, 0x35b8ad, 0x4aa8e8, 0x7a86f0, 0xb274e0,
    0x9aa0ac,
];
impl Picker {
    fn open(ui: &mut Ui, slot: Slot) {
        let before = ui.settings().appearance.clone();
        let rgb = slot.of(&before);
        ui.overlays().show(Self {
            slot,
            hsl: to_hsl(rgb),
            hex: TextEdit::new(format!("{rgb:06X}")),
            before,
        });
    }
    fn set(ui: &mut Ui, hsl: [f32; 3], typed: bool) {
        let rgb = from_hsl(hsl);
        let Some(d) = ui.overlays().dialog_mut::<Self>() else {
            return;
        };
        d.hsl = hsl;
        if !typed {
            d.hex = TextEdit::new(format!("{rgb:06X}"));
        }
        let slot = d.slot;
        slot.set(ui, rgb);
    }
}
/// A coloured track to pick one part of a colour from.
fn track(
    key: &'static str,
    name: &str,
    value: f32,
    colours: Vec<(f32, Color)>,
    width: f32,
    set: impl Fn(&mut Ui, f32) + Clone + 'static,
) -> El {
    let c = p();
    let (drag, step, exact) = (set.clone(), set.clone(), set);
    let thumb = 8.;
    let height = touch(24., 48.);
    col()
        .gap(5.)
        .child(label(t(name), body(12.5, 520.), c.ink2))
        .child(
            el().key(key)
                .role("slider")
                .label(t(name))
                .range_value(f64::from(value * 100.), 0., 100.)
                .focusable(true)
                .size(width, height)
                .cursor(Cursor::Pointer)
                .child(
                    el().absolute(0., (height - 16.) / 2.)
                        .size(width, 16.)
                        .radius(3.)
                        .linear_gradient(std::f32::consts::FRAC_PI_2, colours)
                        .border(1., c.ink.alpha(0.16)),
                )
                .child(
                    el().absolute((width - thumb) * value, (height - 24.) / 2.)
                        .size(thumb, 24.)
                        .radius(2.)
                        .fill(c.ink)
                        .border(2., c.surface),
                )
                .touch_drag_axis(true)
                .on_drag(move |ui: &mut Ui, d, tx| {
                    if d.cancelled() || (d.touch() && d.phase == rune::Phase::Down) {
                        tx.live_only();
                        return;
                    }
                    tx.instant();
                    drag(ui, (d.x / d.w.max(1.)).clamp(0., 1.));
                })
                .on_step(move |ui: &mut Ui, by, _| {
                    step(ui, (value + by as f32 * 0.01).clamp(0., 1.))
                })
                .on_set_value(move |ui: &mut Ui, v, _| exact(ui, (v as f32 / 100.).clamp(0., 1.))),
        )
}
impl Dialog for Picker {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let width = (frame().w - 32.).min(400.) - 44.;
        let [h, s, l] = self.hsl;
        let rgb = from_hsl(self.hsl);
        let colour = |hsl| Color::srgb(from_hsl(hsl));
        let hues = (0..=6)
            .map(|n| (n as f32 / 6., colour([n as f32 / 6., 0.9, 0.55])))
            .collect();
        let mut chips = row().w_full().gaps(8., 8.).flex_wrap();
        for preset in PRESETS {
            chips = chips.child(
                el().key(format!("preset-{preset:06x}"))
                    .role("button")
                    .label(format!("#{preset:06X}"))
                    .focusable(true)
                    .size(touch(24., 48.), touch(24., 48.))
                    .press_scale(0.94)
                    .radius(3.)
                    .fill(Color::srgb(preset))
                    .border(if preset == rgb { 2. } else { 0. }, c.ink)
                    .cursor(Cursor::Pointer)
                    .on_press(move |ui: &mut Ui| Self::set(ui, to_hsl(preset), false)),
            );
        }
        let content = col()
            .w_full()
            .gap(14.)
            .child(
                row()
                    .w_full()
                    .gap(12.)
                    .center_y()
                    .child(
                        el().size(54., 54.)
                            .radius(4.)
                            .fill(Color::srgb(rgb))
                            .border(1., c.ink.alpha(0.2)),
                    )
                    .child(field(
                        Field {
                            key: "colour-hex",
                            glyph: None,
                            hint: "FD83AB".into(),
                            edit: &self.hex,
                        },
                        |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(|d| &mut d.hex),
                        |ui, _| {
                            let typed = ui
                                .overlays()
                                .dialog_mut::<Self>()
                                .and_then(|d| parse_hex(&d.hex.text));
                            if let Some(rgb) = typed {
                                Self::set(ui, to_hsl(rgb), true);
                            }
                        },
                        |ui, _| {
                            ui.dismiss();
                        },
                    )),
            )
            .child(track(
                "colour-hue",
                "colour-hue",
                h,
                hues,
                width,
                move |ui, v| Self::set(ui, [v.min(0.999), s.max(0.02), l.clamp(0.02, 0.98)], false),
            ))
            .child(track(
                "colour-saturation",
                "colour-saturation",
                s,
                vec![(0., colour([h, 0., l])), (1., colour([h, 1., l]))],
                width,
                move |ui, v| {
                    Self::set(ui, [h, v, l], false);
                },
            ))
            .child(track(
                "colour-lightness",
                "colour-lightness",
                l,
                vec![
                    (0., Color::BLACK),
                    (0.5, colour([h, s, 0.5])),
                    (1., Color::WHITE),
                ],
                width,
                move |ui, v| Self::set(ui, [h, s, v], false),
            ))
            .child(chips);
        let undo = button("colour-undo", t("cancel")).quiet().on(|ui, _| {
            let before = ui.overlays().dialog_mut::<Self>().map(|d| d.before.clone());
            ui.overlays().close_dialog();
            if let Some(before) = before {
                ui.change(|s| s.appearance = before);
            }
        });
        let done = button("dismiss", t("done")).primary().on(|ui, _| {
            ui.dismiss();
        });
        let title = super::controls::title(self.slot.id());
        if frame().mobile {
            return crate::overlay::form("colour", title, content.child(undo), Some(done));
        }
        dialog("colour", title, 400., content, vec![undo, done])
    }
}

// ── Entries of the sidebar and of the home page ──────────────────────────────────────
pub fn sidebar(own: Own, ui: &Ui) -> El {
    let hidden = &ui.settings().appearance.sidebar_hidden;
    let mut chips = row().w_full().gaps(8., 8.).flex_wrap().pt(4.).pb(14.);
    for (key, title) in crate::shell::places() {
        let on = !hidden.iter().any(|h| h == key);
        chips = chips.child(chip(format!("side-{key}"), t(title), on, move |ui, _| {
            ui.change(|s| {
                let hidden = &mut s.appearance.sidebar_hidden;
                if on {
                    hidden.push(key.to_owned());
                } else {
                    hidden.retain(|h| h != key);
                }
            });
        }));
    }
    col().w_full().child(own.line(ui, el())).child(chips)
}

pub fn home(ui: &Ui) -> El {
    let c = p();
    let slots = HomeSlot::complete(&ui.settings().home);
    let last = slots.len() - 1;
    let mut list = col().key("home-slots").role("list").w_full().child(
        label(
            t("settings-home-hint"),
            body(12.5, 450.).lh((18. * frame().text).round()),
            c.ink3,
        )
        .w_full()
        .wrap()
        .py(10.),
    );
    for (i, slot) in slots.iter().enumerate() {
        let name = slot.section.name();
        let on = slot.visible;
        let section: HomeSection = slot.section;
        let key = format!("home-{}", section.code());
        let end = |key: String, glyph, tip: &str, on: bool| {
            row()
                .key(key)
                .role("button")
                .label(t(tip))
                .help(t(tip))
                .focusable(on)
                .disabled(!on)
                .size(touch(30., 48.), touch(30., 48.))
                .press(c.press)
                .center()
                .radius(4.)
                .hover(c.hover)
                .opacity(if on { 1. } else { 0.3 })
                .cursor(Cursor::Pointer)
                .child(icon(glyph, 15.).color(c.ink2))
        };
        list = list.child(
            row()
                .key(key.clone())
                .role("listitem")
                .label(name.clone())
                .w_full()
                .min_h((50. * frame().text).round().max(touch(0., 52.)))
                .gap(touch(12., 6.))
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line)
                .hover(c.hover)
                .fill(c.bg)
                .children(
                    (!frame().mobile)
                        .then(|| icon(&icons::DRAG, 18.).color(c.ink3).cursor(Cursor::Grab)),
                )
                .child(
                    label(
                        name.clone(),
                        body(13.5, 560.),
                        if on { c.ink } else { c.ink3 },
                    )
                    .grow(1.)
                    .shrink()
                    .wrap(),
                )
                .child(
                    end(format!("{key}-up"), &icons::UP, "move-up", i > 0)
                        .on_press(move |ui: &mut Ui| place(ui, section, i.saturating_sub(1))),
                )
                .child(
                    end(format!("{key}-down"), &icons::DOWN, "move-down", i < last)
                        .on_press(move |ui: &mut Ui| place(ui, section, i + 2)),
                )
                .child(switch(
                    format!("{key}-show"),
                    name.clone(),
                    on,
                    move |ui, on| {
                        ui.change(|s| {
                            let mut slots = HomeSlot::complete(&s.home);
                            for slot in slots.iter_mut().filter(|x| x.section == section) {
                                slot.visible = on;
                            }
                            s.home = slots;
                        });
                    },
                ))
                .draggable(move |_: &Ui| Some(rune::DragPayload::new(MovedSection(section))))
                .drag_preview_label(name)
                .accepts_payload(|_: &Ui, payload| payload.is::<MovedSection>())
                .on_payload_drop_as(move |ui: &mut Ui, from: &MovedSection, _, _| {
                    place(ui, from.0, i)
                }),
        );
    }
    list
}

// ── Languages and the detail of the logs ─────────────────────────────────────────────
/// The languages sources come in most, in the order people look for them.
const LANGUAGES: [&str; 20] = [
    "it", "en", "ja", "ko", "zh", "zh-Hant", "fr", "de", "es", "es-419", "pt-BR", "pt", "ru", "pl",
    "tr", "ar", "id", "vi", "th", "uk",
];
pub fn languages(own: Own, ui: &Ui) -> El {
    let chosen = &ui.settings().network.languages;
    let mut codes: Vec<String> = LANGUAGES.iter().map(|c| (*c).to_owned()).collect();
    codes.extend(
        chosen
            .iter()
            .filter(|c| !LANGUAGES.contains(&c.as_str()))
            .cloned(),
    );
    let mut chips = row().w_full().gaps(8., 8.).flex_wrap().pt(4.).pb(14.);
    chips = chips.child(chip(
        "language-all",
        t("settings-languages-all"),
        chosen.is_empty(),
        |ui, _| ui.change(|s| s.network.languages.clear()),
    ));
    for code in codes {
        let on = chosen.contains(&code);
        chips = chips.child(chip(
            format!("language-{code}"),
            feed::capital(&language_name(&code)),
            on,
            move |ui, _| {
                ui.change(|s| {
                    let list = &mut s.network.languages;
                    if on {
                        list.retain(|c| *c != code);
                    } else {
                        list.push(code.clone());
                    }
                });
            },
        ));
    }
    col().w_full().child(own.line(ui, el())).child(chips)
}
pub fn level(ui: &Ui) -> El {
    const LEVELS: [&str; 5] = ["error", "warn", "info", "debug", "trace"];
    let now = &ui.settings().diagnostics.level;
    let names = LEVELS.iter().map(|l| t(&format!("log-{l}"))).collect();
    let current = LEVELS.iter().position(|l| l == now);
    select(
        ui,
        "set-diagnostics-level",
        t("set-diagnostics-level"),
        names,
        current,
        200.,
        |ui, i| {
            ui.change(|s| s.diagnostics.level = LEVELS[i].to_owned());
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn dragging_a_home_section_down_places_it_before_the_target() {
        crate::test_window(crate::Route::Settings(Some("home")), |window| {
            window.frame(1. / 60.);
            let before = window.state.settings().home.clone();
            let key = |i: usize| format!("home-{}", before[i].section.code());
            let (x, y) = window.find(&key(0)).unwrap();
            let (to_x, to_y) = window.find(&key(2)).unwrap();
            window.pointer_down(x, y);
            window.pointer_move(to_x, to_y);
            window.frame(1. / 60.);
            window.pointer_up(to_x, to_y);
            window.frame(1. / 60.);
            assert_eq!(
                &window.state.settings().home[..3],
                &[before[1], before[0], before[2]]
            );
            window.click(&format!("{}-down", key(0)));
            assert_eq!(
                &window.state.settings().home[..3],
                &[before[1], before[2], before[0]]
            );
        });
    }
    #[test]
    fn colours_can_be_typed() {
        assert_eq!(parse_hex(" #FD83ab "), Some(0xfd83ab));
        assert_eq!(parse_hex("f8a"), Some(0xff88aa));
        for wrong in ["", "#", "12345", "gggggg", "+12345"] {
            assert_eq!(parse_hex(wrong), None, "{wrong}");
        }
    }
    proptest! {
        #[test]
        fn a_colour_survives_the_picker(rgb in 0u32..0x1000000) {
            let back = from_hsl(to_hsl(rgb));
            for shift in [16, 8, 0] {
                prop_assert!((rgb >> shift & 255).abs_diff(back >> shift & 255) <= 1, "{rgb:06x} {back:06x}");
            }
        }
    }
}
