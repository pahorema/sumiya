//! Design tokens. Sumiya is printed in two inks: an indigo that stands in for every
//! neutral, and one spot colour for the thing that matters on the screen: the pink of the
//! bubble on the icon, unless the reader picks another.
use crate::Ui;
use rune::{Color, Cx, El, Family, TextStyle};
use std::cell::{Cell, RefCell};
use sumiya_core::{AccentChoice, Appearance, Motion, Theme};

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    /// The system uses a contrast theme: shades alone are not enough to tell things apart.
    pub contrast: bool,
    /// Window ground.
    pub bg: Color,
    /// Sidebar and reader chrome.
    pub rail: Color,
    /// Fields, hovered rows, floating panels.
    pub surface: Color,
    /// Resting controls.
    pub raised: Color,
    /// The moving part of a control: the chosen segment, a slider's knob.
    pub thumb: Color,
    pub line: Color,
    pub line_strong: Color,
    pub ink: Color,
    pub ink2: Color,
    pub ink3: Color,
    /// Spot colour as a fill, and the ink printed over it.
    pub accent: Color,
    pub on_accent: Color,
    /// Spot colour for text and glyphs on the ground.
    pub accent_ink: Color,
    pub accent_soft: Color,
    pub danger: Color,
    pub success: Color,
    pub hover: Color,
    pub press: Color,
    pub shadow: Color,
    pub scrim: Color,
}

/// What a view needs to know about its window while it builds.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub w: f32,
    pub h: f32,
    /// Device pixels per point.
    pub scale: f32,
    /// Room the caption buttons take at the trailing edge of the top band.
    pub trailing: f32,
    pub motion: bool,
    /// The pointer can rest over things, so controls may wait for it to appear.
    pub hover: bool,
    /// Multiplies every text size.
    pub text: f32,
    /// 0 airy, 1 normal, 2 tight.
    pub density: u8,
    pub sidebar: f32,
    /// Used with fingers, on a screen with bars of the system around it.
    pub mobile: bool,
    /// What those bars, the camera and the keyboard cover of the window: top, right, bottom,
    /// left. `w` and `h` are without it, except for a page that covers everything.
    pub safe: [f32; 4],
    /// The whole window, corner and size, from where `w` and `h` start.
    pub whole: [f32; 4],
    /// Height of the places at the bottom of the window, on a phone.
    pub nav: f32,
    pub back: bool,
    pub keyboard: bool,
    /// What must stay free under messages.
    pub low: f32,
}
impl Frame {
    /// One hand holds it: the places are at the bottom, and one thing at a time is on show.
    pub fn phone(&self) -> bool {
        self.mobile && self.whole[2] < PHONE
    }
    /// Use the whole display: opening the keyboard does not turn a tablet into a phone.
    pub fn landscape(&self) -> bool {
        self.mobile && self.whole[2] >= PHONE && self.whole[3] < PHONE
    }
    pub fn side_width(&self) -> f32 {
        (self.w * 0.48).clamp(318., 420.)
    }
    /// Height left to a page between the band at the top and what is at the bottom.
    pub fn page(&self) -> f32 {
        self.h - BAR - self.nav
    }
}
/// The interface is for fingers: Android, or a picture of it (`MANGA_MOBILE=24,0,24,0`, what
/// the system covers of the window) made on a computer.
pub fn is_mobile() -> bool {
    cfg!(target_os = "android") || pretended().is_some()
}
#[cfg(feature = "headless")]
fn pretended() -> Option<[f32; 4]> {
    static COVERED: std::sync::LazyLock<Option<[f32; 4]>> = std::sync::LazyLock::new(|| {
        let text = std::env::var("MANGA_MOBILE").ok()?;
        let mut sides = text.split(',').map(|n| n.trim().parse().unwrap_or(0.));
        Some(std::array::from_fn(|_| sides.next().unwrap_or(0.)))
    });
    *COVERED
}
#[cfg(not(feature = "headless"))]
fn pretended() -> Option<[f32; 4]> {
    None
}
/// A measure for the pointer, and one for a finger.
pub fn touch(pointer: f32, finger: f32) -> f32 {
    if frame().mobile { finger } else { pointer }
}

thread_local! {
    static PALETTE: Cell<Option<Palette>> = const { Cell::new(None) };
    static FRAME: Cell<Frame> = const { Cell::new(Frame { w: 1280., h: 820., scale: 1., trailing: 0., motion: true, hover: true, text: 1., density: 1, sidebar: 212., mobile: false, safe: [0.; 4], whole: [0., 0., 1280., 820.], nav: 0., back: false, keyboard: false, low: 0. }) };
    /// Whether the system is dark, and its accent, for settings that show other themes.
    static SYSTEM: Cell<(bool, Option<u32>)> = const { Cell::new((true, None)) };
    static LAYER: RefCell<Vec<El>> = const { RefCell::new(Vec::new()) };
}

/// Height of the band at the top of the window.
pub const BAR: f32 = 48.;
/// The tabs are in the band at the top, with the buttons of the window beside them, also on
/// the desktops of Linux that would add a band of their own above it.
pub fn titlebar() -> rune::Titlebar {
    rune::Titlebar::new(BAR).own_frame(true)
}
pub const SIDEBAR_SLIM: f32 = 60.;
/// Under this width a screen for fingers is a phone.
const PHONE: f32 = 600.;
/// Height of the places at the bottom of a phone.
const NAV: f32 = 62.;

const DISPLAY: Family = Family::Named("Bahnschrift");

fn sized(size: f32) -> f32 {
    size * FRAME.get().text
}
/// Condensed display face: titles, numerals, anything set like a spine label.
pub fn display(size: f32, weight: f32) -> TextStyle {
    let size = sized(size);
    TextStyle::new(size, weight)
        .family(DISPLAY)
        .variations("'wdth' 82")
        .lh((size * 1.12).round())
}
/// Tabular figures in the display face, for counters that change in place.
pub fn figures(size: f32, weight: f32) -> TextStyle {
    display(size, weight).features("'tnum' 1")
}
pub fn body(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(sized(size), weight)
}
pub fn mono(size: f32) -> TextStyle {
    TextStyle::new(sized(size), 500.).family(Family::SystemMono)
}

fn srgb(rgb: u32) -> Color {
    Color::srgb(rgb)
}
/// `a` moved towards `b`, in sRGB numbers.
pub fn blend(a: u32, b: u32, t: f32) -> u32 {
    (0..3).fold(0, |out, i| {
        let shift = 16 - 8 * i;
        let (x, y) = ((a >> shift & 255) as f32, (b >> shift & 255) as f32);
        out | ((x + (y - x) * t).round() as u32) << shift
    })
}
fn luminance(rgb: u32) -> f32 {
    srgb(rgb).luminance()
}
/// WCAG contrast between two colours.
pub fn contrast(a: u32, b: u32) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}
/// `color` pushed towards black or white until it can be read on `ground`.
pub fn readable(color: u32, ground: u32, ratio: f32) -> u32 {
    let end = if luminance(ground) > 0.18 {
        0x000000
    } else {
        0xffffff
    };
    (0..=20)
        .map(|i| blend(color, end, i as f32 / 20.))
        .find(|c| contrast(*c, ground) >= ratio)
        .unwrap_or(end)
}

/// Like [`readable`], for a colour that has to stay itself. Mixing with black alone turns a
/// light pink into mauve: on light grounds the darker it gets, the purer it gets.
fn deepened(color: u32, ground: u32, ratio: f32) -> u32 {
    if luminance(ground) <= 0.18 {
        return readable(color, ground, ratio);
    }
    (0..=20)
        .map(|i| {
            let t = i as f32 / 20.;
            let dark = blend(color, 0x000000, t);
            let channels = [16, 8, 0].map(|s| (dark >> s & 255) as f32);
            let (max, min) = channels
                .iter()
                .fold((0f32, 255f32), |(a, b), v| (a.max(*v), b.min(*v)));
            let mid = (max + min) / 2.;
            channels.iter().fold(0, |out, v| {
                out << 8 | (mid + (v - mid) * (1. + 1.6 * t)).clamp(0., 255.).round() as u32
            })
        })
        .find(|c| contrast(*c, ground) >= ratio)
        .unwrap_or(0x000000)
}

/// The spot colour of Sumiya.
const BUBBLEGUM: u32 = 0xfd83ab;
/// The fill of the spot colour, `0xRRGGBB`.
fn accent(a: &Appearance, windows: Option<u32>, cover: Option<u32>) -> u32 {
    match a.accent {
        AccentChoice::Bubblegum => BUBBLEGUM,
        AccentChoice::Saffron => 0xf3c332,
        AccentChoice::Sky => 0x5ec8f2,
        AccentChoice::Windows => windows.unwrap_or(BUBBLEGUM),
        AccentChoice::Dynamic => cover.map_or(BUBBLEGUM, lively),
        AccentChoice::Custom => a.custom_accent & 0xffffff,
    }
}
/// A cover's colour made fit to be a spot colour: enough light and enough chroma.
fn lively(rgb: u32) -> u32 {
    let [r, g, b] = [16, 8, 0].map(|s| (rgb >> s & 255) as f32 / 255.);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max - min < 0.06 {
        return BUBBLEGUM;
    }
    // Stretch around the grey axis, then lift to a common brightness.
    let mid = (max + min) / 2.;
    let gain = (0.62 / (max - min)).clamp(1., 2.6);
    let stretched = [r, g, b].map(|v| (mid + (v - mid) * gain).clamp(0., 1.));
    let top = stretched.iter().copied().fold(0.01, f32::max);
    stretched.iter().fold(0, |out, v| {
        out << 8 | (v / top * 0.96 * 255.).round() as u32
    })
}

pub fn palette(a: &Appearance, dark: bool, windows: Option<u32>, cover: Option<u32>) -> Palette {
    let theme = match a.theme {
        Theme::System if dark => Theme::Dark,
        Theme::System => Theme::Light,
        t => t,
    };
    let (ground, ink) = match theme {
        Theme::Light => (0xf5f5f1, 0x181c3a),
        Theme::Amoled => (0x000000, 0xeeeadf),
        Theme::Custom => {
            let ground = a.custom_ground & 0xffffff;
            (ground, readable(a.custom_ink & 0xffffff, ground, 7.))
        }
        _ => (0x151829, 0xeeeadf),
    };
    let dark = luminance(ground) < 0.18;
    let fill = accent(a, windows, cover);
    let accent = srgb(fill);
    let on_accent = if contrast(fill, 0x14172a) >= contrast(fill, 0xffffff) {
        0x14172a
    } else {
        0xffffff
    };
    let accent_ink = deepened(fill, ground, 4.5);
    let common = |p: Palette| Palette {
        dark,
        bg: srgb(ground),
        ink: srgb(ink),
        accent,
        on_accent: srgb(on_accent),
        accent_ink: srgb(accent_ink),
        accent_soft: accent.alpha(if dark { 0.14 } else { 0.28 }),
        hover: srgb(ink).alpha(if dark { 0.055 } else { 0.06 }),
        press: srgb(ink).alpha(if dark { 0.10 } else { 0.11 }),
        ..p
    };
    let night = Palette {
        dark: true,
        contrast: false,
        bg: srgb(ground),
        rail: srgb(0x101322),
        surface: srgb(0x1c2036),
        raised: srgb(0x252a45),
        thumb: srgb(0x3b4268),
        line: srgb(0x2c3250),
        line_strong: srgb(0x414972),
        ink: srgb(ink),
        ink2: srgb(0xa7acc8),
        ink3: srgb(0x7f86aa),
        accent,
        on_accent: srgb(on_accent),
        accent_ink: srgb(accent_ink),
        accent_soft: accent.alpha(0.14),
        // Towards orange, to stay clear of the pink.
        danger: srgb(0xff6a3d),
        success: srgb(0x6fd39a),
        hover: Color::WHITE.alpha(0.055),
        press: Color::WHITE.alpha(0.10),
        shadow: Color::BLACK.alpha(0.42),
        scrim: srgb(0x06070f).alpha(0.62),
    };
    common(match theme {
        Theme::Light => Palette {
            rail: srgb(0xecece5),
            surface: srgb(0xffffff),
            raised: srgb(0xe4e4dc),
            thumb: srgb(0xffffff),
            line: srgb(0xd8d8ce),
            line_strong: srgb(0xb9b9ae),
            ink2: srgb(0x4b5078),
            ink3: srgb(0x6a6f93),
            danger: srgb(0xc2371f),
            success: srgb(0x1f7a48),
            shadow: srgb(0x181c3a).alpha(0.18),
            scrim: srgb(0x181c3a).alpha(0.34),
            ..night
        },
        Theme::Amoled => Palette {
            rail: Color::BLACK,
            surface: srgb(0x0e1020),
            raised: srgb(0x181b30),
            thumb: srgb(0x343a5e),
            line: srgb(0x22263f),
            line_strong: srgb(0x363c60),
            ..night
        },
        Theme::Custom => {
            // Every other tone is the ground on its way towards the ink.
            let step = |t: f32| srgb(blend(ground, ink, t));
            Palette {
                rail: srgb(blend(ground, 0x000000, if dark { 0.22 } else { 0.05 })),
                surface: if dark {
                    step(0.05)
                } else {
                    srgb(blend(ground, 0xffffff, 0.6))
                },
                raised: step(0.10),
                thumb: if dark {
                    step(0.22)
                } else {
                    srgb(blend(ground, 0xffffff, 0.85))
                },
                line: step(0.14),
                line_strong: step(0.27),
                ink2: srgb(readable(blend(ground, ink, 0.66), ground, 4.5)),
                ink3: srgb(readable(blend(ground, ink, 0.48), ground, 3.6)),
                danger: srgb(readable(0xe8503a, ground, 4.5)),
                success: srgb(readable(0x3aa56a, ground, 4.5)),
                shadow: Color::BLACK.alpha(if dark { 0.42 } else { 0.16 }),
                scrim: srgb(blend(ground, 0x000000, 0.6)).alpha(0.55),
                ..night
            }
        }
        _ => night,
    })
}

/// System contrast themes: only the colours the reader chose, no tints.
fn high_contrast(dark: bool, accent: u32) -> Palette {
    let (bg, ink) = if dark {
        (0x000000, 0xffffff)
    } else {
        (0xffffff, 0x000000)
    };
    let spot = readable(accent, bg, 7.);
    Palette {
        dark,
        contrast: true,
        bg: srgb(bg),
        rail: srgb(bg),
        surface: srgb(bg),
        raised: srgb(blend(bg, ink, 0.14)),
        thumb: srgb(blend(bg, ink, 0.34)),
        line: srgb(blend(bg, ink, 0.6)),
        line_strong: srgb(ink),
        ink: srgb(ink),
        ink2: srgb(ink),
        ink3: srgb(blend(bg, ink, 0.8)),
        accent: srgb(spot),
        on_accent: srgb(bg),
        accent_ink: srgb(spot),
        accent_soft: srgb(spot).alpha(0.3),
        danger: srgb(readable(0xe8503a, bg, 7.)),
        success: srgb(readable(0x3aa56a, bg, 7.)),
        hover: srgb(ink).alpha(0.16),
        press: srgb(ink).alpha(0.26),
        shadow: Color::TRANSPARENT,
        scrim: srgb(bg).alpha(0.8),
    }
}

/// Resolve colours and measures for the window about to be built.
pub fn set(ui: &Ui, cx: &mut Cx<Ui>, reading: bool) {
    let settings = ui.settings();
    let a = &settings.appearance;
    let dark = cx.system_dark();
    let windows = Some(to_rgb(cx.accent()));
    SYSTEM.set((dark, windows));
    let palette = if cx.system_contrast().is_some() {
        high_contrast(dark, accent(a, windows, ui.cover_tint()))
    } else {
        palette(a, dark, windows, ui.cover_tint())
    };
    PALETTE.set(Some(palette));
    let window = cx.window_size();
    let mobile = is_mobile();
    let keyboard = cx.keyboard_inset();
    let safe = match pretended() {
        Some(safe) => safe,
        None if mobile => {
            let mut safe = cx.safe_area();
            safe[2] = safe[2].max(keyboard);
            safe
        }
        None => [0.; 4],
    };
    // What covers the window makes room for the system by itself.
    let [top, right, bottom, left] = if reading { [0.; 4] } else { safe };
    let (w, h) = (window.0 - left - right, window.1 - top - bottom);
    let phone = mobile && window.0 < PHONE;
    let nav = if phone && !reading && keyboard <= 0. {
        NAV
    } else {
        0.
    };
    let motion = match a.motion {
        Motion::Full => true,
        Motion::Reduced => false,
        Motion::System => !cx.system_reduced_motion(),
    };
    cx.reduced_motion(!motion);
    let slim = a.sidebar_collapsed || w < 960.;
    FRAME.set(Frame {
        w,
        h,
        scale: cx.env().scale,
        trailing: cx.chrome_insets().trailing,
        motion,
        hover: !mobile && !cx.hover_none(),
        text: f32::from(a.text_scale) / 100. * cx.system_text_scale().clamp(1., 1.6),
        density: a.density,
        sidebar: if phone {
            0.
        } else if mobile && window.1 < PHONE {
            80.
        } else if slim {
            SIDEBAR_SLIM
        } else {
            f32::from(a.sidebar_width).min(w * 0.4)
        },
        mobile,
        safe,
        whole: [-left, -top, window.0, window.1],
        nav,
        back: mobile && ui.can_go(false) && !crate::shell::primary(ui.route()),
        keyboard: keyboard > 0.,
        low: if reading { safe[2] } else { nav },
    });
    if mobile {
        ui.window().heading.bind();
    }
    cx.titlebar_height(if mobile {
        0.
    } else if reading {
        crate::reader::TOP
    } else {
        BAR
    });
    cx.caption_color(palette.ink);
    cx.foreground(palette.ink);
    cx.focus_ring(2., 2., palette.accent_ink);
    // As everywhere on Windows, Return presses what has the focus.
    cx.press_on_return();
    cx.help_look(
        rune::HelpLook::system(palette.dark)
            .fill(palette.ink)
            .ink(palette.bg)
            .ring(0., Color::TRANSPARENT)
            .radius(3.)
            .padding(8., 5.)
            .font(body(12., 520.).lh(16.))
            .gap(6.)
            .delay(0.45)
            .skip_delay(0.3)
            .fade(0.09, 0.06, 0.97)
            .keycaps(
                palette.bg.alpha(0.14),
                palette.bg.alpha(0.8),
                body(11., 600.).lh(11.),
                false,
            ),
    );
}
/// [`readable`] for colours that are already ink.
pub fn legible(color: Color, ground: Color, ratio: f32) -> Color {
    srgb(readable(to_rgb(color), to_rgb(ground), ratio))
}
/// Two opaque colours mixed in the numbers they are written with, as an eye expects.
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    srgb(blend(to_rgb(a), to_rgb(b), t))
}
fn to_rgb(c: Color) -> u32 {
    [c.r, c.g, c.b].iter().fold(0, |out, v| {
        let v = v.clamp(0., 1.);
        let s = if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        out << 8 | (s * 255.).round() as u32
    })
}

pub fn system_dark() -> bool {
    SYSTEM.get().0
}
pub fn windows_accent() -> Option<u32> {
    SYSTEM.get().1
}
pub fn p() -> Palette {
    PALETTE
        .get()
        .unwrap_or_else(|| palette(&Appearance::default(), true, None, None))
}
pub fn frame() -> Frame {
    FRAME.get()
}
/// Virtual rows are built after the screen has returned, in the same frame.
#[cfg(test)]
pub(crate) fn phone_frame(ui: &Ui, cx: &mut Cx<Ui>) {
    set(ui, cx, false);
    let f = frame();
    FRAME.set(Frame {
        mobile: true,
        hover: false,
        sidebar: if f.w < PHONE { 0. } else { 80. },
        ..f
    });
    ui.window().heading.bind();
}
#[cfg(test)]
pub(crate) fn on_phone(safe: [f32; 4], draw: impl FnOnce() -> El) -> El {
    let before = FRAME.replace(Frame {
        mobile: true,
        safe,
        ..frame()
    });
    let element = draw();
    FRAME.set(before);
    element
}
/// Only glyphs beside the page. A phone has no sidebar: its places are lines of a sheet.
pub fn compact_sidebar() -> bool {
    let sidebar = frame().sidebar;
    sidebar > 0. && sidebar <= SIDEBAR_SLIM
}
/// Width left for the page beside the sidebar.
pub fn room() -> f32 {
    let f = frame();
    (f.w - f.sidebar).max(320.)
}
/// Empty space at each side of a column at most `max` points wide, centred in the page.
pub fn gutter(max: f32) -> f32 {
    let room = room();
    let edge = if room < 620. {
        16.
    } else if room < 980. {
        24.
    } else {
        36.
    };
    ((room - max) * 0.5).max(edge)
}
/// Picks a measure by the density the reader chose: airy, normal, tight.
pub fn dense(airy: f32, normal: f32, tight: f32) -> f32 {
    [airy, normal, tight][usize::from(frame().density.min(2))]
}

/// Presence of surfaces that arrive over the page.
pub fn transition(slide: bool) -> rune::Transition {
    if !frame().motion {
        return rune::Transition::none();
    }
    let fade = rune::Transition::opacity().springs(rune::tok::motion::pair::SNAP);
    if slide {
        fade.combined(rune::Transition::offset(0., -6.))
    } else {
        fade
    }
}
pub fn rise() -> rune::Transition {
    from(0., 8.)
}
pub fn from_side() -> rune::Transition {
    from(14., 0.)
}
fn from(x: f32, y: f32) -> rune::Transition {
    if !frame().motion {
        return rune::Transition::none();
    }
    rune::Transition::opacity()
        .combined(rune::Transition::offset(x, y))
        .springs(rune::tok::motion::pair::SNAP)
}

/// Floating surfaces built while the page is laid out are parked here and mounted
/// last, above everything else.
pub fn float(layer: El) {
    LAYER.with_borrow_mut(|v| v.push(layer));
}
pub fn floats() -> Vec<El> {
    LAYER.with_borrow_mut(std::mem::take)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn check(a: &Appearance, dark: bool, cover: Option<u32>) {
        let c = palette(a, dark, Some(0x0078d4), cover);
        let rgb = to_rgb;
        assert!(contrast(rgb(c.ink), rgb(c.bg)) >= 7., "ink");
        assert!(contrast(rgb(c.ink2), rgb(c.bg)) >= 4.4, "ink2");
        assert!(
            contrast(rgb(c.ink3), rgb(c.bg)) >= 3.5,
            "ink3 {:.2}",
            contrast(rgb(c.ink3), rgb(c.bg))
        );
        assert!(contrast(rgb(c.accent_ink), rgb(c.bg)) >= 4.4, "accent ink");
        assert!(contrast(rgb(c.on_accent), rgb(c.accent)) >= 4., "on accent");
        assert!(contrast(rgb(c.danger), rgb(c.bg)) >= 4., "danger");
    }

    #[test]
    fn every_theme_and_accent_can_be_read() {
        for theme in Theme::ALL {
            for accent in AccentChoice::ALL {
                for dark in [true, false] {
                    let a = Appearance {
                        theme: *theme,
                        accent: *accent,
                        ..Appearance::default()
                    };
                    check(&a, dark, Some(0x7a1f10));
                }
            }
        }
    }
    proptest! {
        #[test]
        fn custom_colours_can_be_read(ground in 0..0x1000000u32, ink in 0..0x1000000u32, cover in 0..0x1000000u32) {
            let a = Appearance {
                theme: Theme::Custom, accent: AccentChoice::Dynamic,
                custom_ground: ground, custom_ink: ink, ..Appearance::default()
            };
            let c = palette(&a, true, None, Some(cover));
            // A mid grey ground cannot give seven to one with any ink.
            let best = contrast(ground, 0).max(contrast(ground, 0xffffff));
            prop_assert!(contrast(to_rgb(c.ink), to_rgb(c.bg)) >= best.min(7.) - 0.15);
            prop_assert!(contrast(to_rgb(c.accent_ink), to_rgb(c.bg)) >= best.min(4.5) - 0.15);
            prop_assert!(contrast(to_rgb(c.on_accent), to_rgb(c.accent)) >= 4.);
        }
    }
}
