//! How a chapter is shown. Saved per source, per title and per volume, each level
//! falling back on the one above.
use crate::{ChapterId, ContentKind, MangaId, SourceId, model::coded};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Single,
    /// One page at a time, turned downwards.
    Vertical,
    Double,
    /// Pages joined into one strip.
    Strip,
}
impl Mode {
    pub const ALL: [Self; 4] = [Self::Single, Self::Vertical, Self::Double, Self::Strip];
    pub fn next(self) -> Self {
        match self {
            Self::Single => Self::Vertical,
            Self::Vertical => Self::Double,
            Self::Double => Self::Strip,
            Self::Strip => Self::Single,
        }
    }
}
coded! {
    Fit {
        #[default] Page = 0,
        Width = 1,
        Height = 2,
        Original = 3,
        /// Width for tall pages, a little more than the page for wide ones.
        Smart = 4,
    }
}
coded! {
    Tone {
        #[default] None = 0,
        Sepia = 1,
        Invert = 2,
        Grayscale = 3,
        /// Warm and dim, with whites held back.
        Night = 4,
    }
}
coded! {
    Backdrop {
        #[default] Black = 0,
        White = 1,
        Gray = 2,
        /// Follows the system theme.
        Auto = 3,
        /// Takes the colour found along the edges of the page.
        Page = 4,
        /// Follows the theme of the application.
        Theme = 5,
    }
}
coded! {
    /// What stands between two chapters read without a pause.
    Separator {
        #[default] Card = 0,
        Line = 1,
        None = 2,
    }
}
coded! {
    PageTransition {
        #[default] None = 0,
        Slide = 1,
        Fade = 2,
    }
}

/// Adjustments made on the GPU while a page is drawn. The neutral value of every
/// field leaves the picture untouched.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Adjust {
    /// -1 to 1.
    pub brightness: f32,
    /// -1 to 1.
    pub contrast: f32,
    /// 0.3 to 3, 1 is neutral.
    pub gamma: f32,
    /// 0 to 2, 1 is neutral.
    pub saturation: f32,
    /// -1 (cold) to 1 (warm).
    pub temperature: f32,
    /// 0 to 1.
    pub sharpness: f32,
    /// Input level mapped to black, 0 to 0.9.
    pub black: f32,
    /// Input level mapped to white, 0.1 to 1.
    pub white: f32,
    pub tone: Tone,
}
impl Default for Adjust {
    fn default() -> Self {
        Self {
            brightness: 0.,
            contrast: 0.,
            gamma: 1.,
            saturation: 1.,
            temperature: 0.,
            sharpness: 0.,
            black: 0.,
            white: 1.,
            tone: Tone::None,
        }
    }
}
impl Adjust {
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }
    pub fn checked(mut self) -> Self {
        let clean = |v: f32, lo: f32, hi: f32, neutral: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                neutral
            }
        };
        self.brightness = clean(self.brightness, -1., 1., 0.);
        self.contrast = clean(self.contrast, -1., 1., 0.);
        self.gamma = clean(self.gamma, 0.3, 3., 1.);
        self.saturation = clean(self.saturation, 0., 2., 1.);
        self.temperature = clean(self.temperature, -1., 1., 0.);
        self.sharpness = clean(self.sharpness, 0., 1., 0.);
        self.black = clean(self.black, 0., 0.9, 0.);
        self.white = clean(self.white, 0.1, 1., 1.).max(self.black + 0.05);
        self
    }
}

/// The part of the look that changes the pixels before they reach the GPU, so pages
/// with different values are different pictures in the cache. `tone` and `light` are
/// only read, from preferences saved by version 0.2.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    /// Trim the empty margins.
    pub crop: bool,
    #[serde(skip_serializing)]
    pub tone: u8,
    #[serde(skip_serializing)]
    pub light: i8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub layout: Mode,
    #[serde(rename = "mode")]
    pub fit: Fit,
    pub rtl: bool,
    /// Show wide pages one half at a time in single page mode.
    pub split: bool,
    /// The first page stands alone in double page mode.
    pub cover: bool,
    /// Recognise spreads and wide pages when pairing.
    pub smart_pairs: bool,
    pub gap: u8,
    /// Empty space at each side of a strip, percent of the window.
    pub margin: u8,
    pub style: Style,
    pub adjust: Adjust,
    pub background: Backdrop,
    /// Width of the side areas that turn the page, percent. Zero turns them off.
    pub zones: u8,
    pub preload: u8,
    /// Go on into the next chapter without stopping.
    pub continuous: bool,
    pub separator: Separator,
    pub transition: PageTransition,
    /// Move from panel to panel instead of from page to page.
    pub guided: bool,
    /// Which kind of work these preferences were made for.
    pub preset: ContentKind,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            layout: Mode::Single,
            fit: Fit::Page,
            rtl: false,
            split: false,
            cover: true,
            smart_pairs: true,
            gap: 0,
            margin: 0,
            style: Style::default(),
            adjust: Adjust::default(),
            background: Backdrop::Black,
            zones: 25,
            preload: 3,
            continuous: true,
            separator: Separator::Card,
            transition: PageTransition::None,
            guided: false,
            preset: ContentKind::Unknown,
        }
    }
}
impl Preferences {
    /// Values brought into range, looks saved by version 0.2 carried over.
    pub fn checked(mut self) -> Self {
        if self.style.tone != 0 && self.adjust.tone == Tone::None {
            self.adjust.tone = Tone::from_code(i64::from(self.style.tone % 4));
        }
        if self.style.light != 0 && self.adjust.brightness == 0. {
            self.adjust.brightness = f32::from(self.style.light.clamp(-5, 5)) * 0.1;
        }
        self.style.tone = 0;
        self.style.light = 0;
        self.adjust = self.adjust.checked();
        self.preload = self.preload.clamp(1, 20);
        self.gap = self.gap.min(64);
        self.margin = self.margin.min(45);
        self.zones = self.zones.min(45);
        self
    }
    /// A sensible starting point for a kind of work.
    pub fn preset(kind: ContentKind) -> Self {
        let base = Self {
            preset: kind,
            ..Self::default()
        };
        // The screen of a phone or a tablet has the shape of one page.
        let paged = if cfg!(target_os = "android") {
            Mode::Single
        } else {
            Mode::Double
        };
        match kind {
            ContentKind::Manga => Self {
                rtl: true,
                layout: paged,
                ..base
            },
            // A column as wide as is comfortable: across a whole wide screen a strip would
            // show a forehead at a time.
            ContentKind::Manhwa | ContentKind::Manhua => Self {
                layout: Mode::Strip,
                fit: Fit::Smart,
                preload: 6,
                ..base
            },
            ContentKind::Comic => Self {
                layout: paged,
                gap: 0,
                ..base
            },
            ContentKind::Artbook => Self {
                fit: Fit::Page,
                background: Backdrop::Gray,
                transition: PageTransition::Fade,
                zones: 15,
                ..base
            },
            ContentKind::Novel => Self {
                layout: Mode::Vertical,
                fit: Fit::Width,
                ..base
            },
            ContentKind::Unknown => base,
        }
    }
}

/// Where a set of reading preferences applies, from the most general to the most
/// specific. Looking one up starts from the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PreferenceScope {
    Global,
    Source(SourceId),
    Manga(MangaId),
    Chapter(ChapterId),
}
impl PreferenceScope {
    /// The key in the settings table, unchanged since version 0.2.
    pub fn key(self) -> String {
        match self {
            Self::Global => "reader".to_owned(),
            Self::Source(id) => format!("source/{id}"),
            Self::Manga(id) => format!("book/{id}"),
            Self::Chapter(id) => format!("chapter/{id}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn version_0_2_preferences_still_load() {
        let old = r#"{"layout":"Double","mode":4,"rtl":true,"split":false,"cover":false,"gap":12,
            "style":{"crop":true,"tone":1,"light":-2},"background":3,"zones":30,"preload":5,
            "next_key":"n","previous_key":"p"}"#;
        let p: Preferences = serde_json::from_str::<Preferences>(old).unwrap().checked();
        assert_eq!((p.layout, p.fit, p.rtl), (Mode::Double, Fit::Smart, true));
        assert_eq!((p.gap, p.zones, p.preload), (12, 30, 5));
        assert_eq!(p.adjust.tone, Tone::Sepia);
        assert!((p.adjust.brightness + 0.2).abs() < 1e-6);
        assert!(p.style.crop && p.style.tone == 0);
        assert_eq!(p.background, Backdrop::Auto);
        // A second round changes nothing.
        let again: Preferences = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(again.checked(), p);
    }
    proptest! {
        #[test]
        fn adjustments_stay_in_range(v in proptest::array::uniform8(proptest::num::f32::ANY)) {
            let a = Adjust {
                brightness: v[0], contrast: v[1], gamma: v[2], saturation: v[3],
                temperature: v[4], sharpness: v[5], black: v[6], white: v[7], tone: Tone::None,
            }.checked();
            prop_assert!(a.white > a.black && a.gamma >= 0.3 && a.gamma <= 3.);
            prop_assert_eq!(a.checked(), a);
        }
    }
}
