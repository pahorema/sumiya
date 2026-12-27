//! The networks Sumiya knows, the ones the reader added, and which one suits a page.
use crate::{analysis::Analysis, tiles::Margins};
use std::{collections::HashMap, sync::LazyLock};
use sumiya_core::{ContentHash, ErrorKind, Noise, Profile, Provider, Result, bail, ensure};

/// How a network is built. Decides how much of a tile's border is unreliable, which
/// tile sizes make sense and how long a tile takes.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Arch {
    /// Small convolutional network, 2× colour.
    Span,
    /// Transformer of medium size, 2× and 4× colour.
    FdatM,
    /// The large one, 4× colour.
    FdatXl,
    /// Black and white, 2× and 4×.
    Esrgan,
    /// Added by the reader; nothing is assumed about it.
    Custom,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Use {
    /// Black and white pages about this many pixels tall.
    Gray(u32),
    Color {
        denoise: bool,
    },
    Any,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Model {
    /// File name, which is also how settings refer to it.
    pub name: String,
    pub sha: ContentHash,
    pub factor: u8,
    pub arch: Arch,
    pub purpose: Use,
    /// Set when the file only accepts tiles of one size.
    pub tile: Option<u32>,
    /// Measured for added networks, whose output shape may be unspecified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_channels: Option<u8>,
    pub official: bool,
}

/// `SHA-256  file name`, one per line, computed on the files of the official archives.
const LIST: &str = include_str!("../models.sha256");
static OFFICIAL: LazyLock<Vec<Model>> = LazyLock::new(|| {
    LIST.lines()
        .filter_map(|line| {
            let (sha, name) = line.split_once("  ")?;
            official(sha.parse().ok()?, name.trim())
        })
        .collect()
});

fn official(sha: ContentHash, name: &str) -> Option<Model> {
    let factor = match name.split_once('x')?.0 {
        "2" => 2,
        "4" => 4,
        _ => return None,
    };
    let (arch, purpose) = if let Some(rest) = name.split("_MangaJaNai_").nth(1) {
        (
            Arch::Esrgan,
            Use::Gray(rest.split_once('p')?.0.parse().ok()?),
        )
    } else {
        let arch = if name.contains("_SPAN_S_") {
            Arch::Span
        } else if name.contains("_FDAT_XL_") {
            Arch::FdatXl
        } else if name.contains("_FDAT_M_") {
            Arch::FdatM
        } else {
            return None;
        };
        let denoise = name.contains("denoise");
        (arch, Use::Color { denoise })
    };
    Some(Model {
        name: name.to_owned(),
        sha,
        factor,
        arch,
        purpose,
        tile: None,
        output_channels: None,
        official: true,
    })
}

/// The 22 half precision networks of MangaJaNai V1 and IllustrationJaNai V3.
pub fn official_models() -> &'static [Model] {
    &OFFICIAL
}

impl Model {
    /// How much of a tile's border depends on what lies outside it. Measured against
    /// whole pictures; see docs/BENCHMARKS.md. The small colour network looks 20 pixels
    /// around. The gray ones look further than any overlap worth its time: where they
    /// invent texture, tiles always differ a little. Attention does so as well, and
    /// more overlap does not help it.
    pub(crate) fn margins(&self) -> Margins {
        let (border, edge) = match (self.arch, self.factor) {
            (Arch::Span, _) => (24, 16),
            (Arch::Esrgan | Arch::Custom, _) => (48, 48),
            (Arch::FdatM, 2) => (32, 16),
            (Arch::FdatM | Arch::FdatXl, _) => (32, 32),
        };
        Margins { border, edge }
    }
    /// Tile sizes worth using, small to large.
    pub(crate) fn tiles(&self) -> &'static [u32] {
        match (self.arch, self.factor) {
            (Arch::Span, _) => &[256, 384, 512, 768, 1024],
            (Arch::Esrgan, 2) => &[256, 384, 512, 768],
            (Arch::Esrgan, _) | (Arch::FdatM, 2) => &[256, 384, 512],
            (Arch::FdatM, _) => &[256, 384],
            (Arch::FdatXl, _) => &[192, 256, 384],
            (Arch::Custom, _) => &[256, 512],
        }
    }
    /// Milliseconds for one tile on a GeForce RTX 5070, for estimates made before
    /// anything was measured here.
    pub(crate) fn reference_ms(&self, provider: Provider, tile: u32) -> f64 {
        use Provider::{Cuda, Directml, Webgpu};
        if provider == Webgpu {
            // Not measured on that card. The same work as DirectML, with less of it made for
            // each card.
            return self.reference_ms(Directml, tile) * 1.25;
        }
        // Nanoseconds per input pixel at the best tile size.
        let pixel = match (self.arch, self.factor, provider) {
            (Arch::Span, _, Directml) => 36.,
            (Arch::Span, _, Cuda) => 41.,
            (Arch::Span, _, _) => 23.4,
            (Arch::Esrgan, 2, Directml) => 200.,
            (Arch::Esrgan, 2, Cuda) => 260.,
            (Arch::Esrgan, 2, _) => 131.,
            (Arch::Esrgan, _, Directml) => 830.,
            (Arch::Esrgan, _, Cuda) => 1450.,
            (Arch::Esrgan, _, _) => 560.,
            (Arch::FdatM, 2, Directml) => 340.,
            (Arch::FdatM, 2, Cuda) => 440.,
            (Arch::FdatM, 2, _) => 135.,
            (Arch::FdatM, _, Directml) => 1300.,
            (Arch::FdatM, _, Cuda) => 1600.,
            (Arch::FdatM, _, _) => 650.,
            (Arch::FdatXl, _, Directml) => 8300.,
            (Arch::FdatXl, _, Cuda) => 8000.,
            (Arch::FdatXl, _, _) => 3700.,
            (Arch::Custom, _, _) => 1000.,
        };
        // Attention gets more expensive per pixel on large tiles.
        let growth = match (self.arch, tile) {
            (Arch::FdatM | Arch::FdatXl, 513..) => 1.5,
            (Arch::Esrgan, 513..) => 1.1,
            _ => 1.,
        };
        f64::from(tile) * f64::from(tile) * pixel * growth / 1e6
    }
    /// Memory on the card for a session, before one was ever opened here.
    pub(crate) fn reference_vram(&self, tile: u32) -> u64 {
        // Libraries and weights, then bytes per input pixel.
        let (base, pixel) = match (self.arch, self.factor) {
            (Arch::Span, _) => (200, 720),
            (Arch::Esrgan, 2) => (450, 1000),
            (Arch::Esrgan, _) => (450, 4000),
            (Arch::FdatM, 2) => (200, 1500),
            (Arch::FdatM, _) => (200, 4000),
            (Arch::FdatXl, _) => (400, 12_000),
            (Arch::Custom, _) => (400, 4000),
        };
        (base << 20) + u64::from(tile) * u64::from(tile) * pixel
    }
    /// Milliseconds to open a session on the same card, with its compiled graph on disk.
    pub(crate) fn reference_open_ms(&self, provider: Provider) -> f64 {
        match (provider, self.arch) {
            (Provider::Cuda, Arch::Span) => 100.,
            (Provider::Cuda, Arch::Esrgan) => 900.,
            (Provider::Cuda, _) => 9000.,
            (Provider::Webgpu, Arch::Span) => 100.,
            (Provider::Webgpu, _) => 300.,
            (Provider::Directml, Arch::Span) => 900.,
            (Provider::Directml, _) => 3000.,
            (_, Arch::Span) => 250.,
            (_, _) => 750.,
        }
    }
    /// Milliseconds TensorRT-RTX needs to compile the network the first time.
    pub(crate) fn reference_compile_ms(&self) -> f64 {
        match self.arch {
            Arch::Span => 500.,
            Arch::FdatXl => 20_000.,
            _ => 6000.,
        }
    }
}

/// The height a gray network was trained for. Each covers pages up to a limit.
pub fn bucket(height: u32) -> u32 {
    match height {
        ..=1250 => 1200,
        1251..=1350 => 1300,
        1351..=1450 => 1400,
        1451..=1550 => 1500,
        1551..=1760 => 1600,
        1761..=1984 => 1920,
        _ => 2048,
    }
}

/// Networks chosen by hand, by file name, in place of the automatic choice.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Overrides {
    pub gray_model: Option<String>,
    pub color_model: Option<String>,
    pub provider: Provider,
    /// 0 chooses from measurements.
    pub tile: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelChoice {
    pub model: Model,
    /// The page goes through a network made for black and white.
    pub gray: bool,
    pub denoise: bool,
}

/// Choose the network for a page. `custom` holds the networks the reader added.
///
/// | factor | Saver, Speed | Quality, Maximum |
/// | --- | --- | --- |
/// | 2× colour | SPAN S | FDAT M |
/// | 4× colour | FDAT M | FDAT XL |
///
/// Black and white pages have one network per factor and page height.
pub fn select(
    analysis: &Analysis,
    size: (u32, u32),
    factor: u8,
    profile: Profile,
    noise: Noise,
    overrides: &Overrides,
    custom: &HashMap<String, Model>,
) -> Result<ModelChoice> {
    ensure!(matches!(factor, 2 | 4), Invalid, "factor {factor}");
    let gray = analysis.gray;
    let denoise = !gray
        && match noise {
            Noise::Off => false,
            Noise::Detect => analysis.noisy,
            Noise::On => true,
        };
    let by_hand = if gray {
        &overrides.gray_model
    } else {
        &overrides.color_model
    };
    if let Some(name) = by_hand {
        let found = custom
            .get(name)
            .or_else(|| OFFICIAL.iter().find(|m| &m.name == name));
        match found {
            Some(model) => {
                return Ok(ModelChoice {
                    model: model.clone(),
                    gray,
                    denoise,
                });
            }
            // The file was removed since. The automatic choice is better than nothing.
            None => tracing::warn!(name, "the chosen network is gone"),
        }
    }
    let wanted = if gray {
        let (w, h) = size;
        // A strip holds several pages on top of each other; its width tells their size.
        let height = if h > w.saturating_mul(3) {
            (u64::from(w) * 14 / 10) as u32
        } else {
            h
        };
        (Arch::Esrgan, Use::Gray(bucket(height)))
    } else {
        let large = profile >= Profile::Quality;
        let arch = match (factor, large) {
            (2, false) => Arch::Span,
            (4, true) => Arch::FdatXl,
            _ => Arch::FdatM,
        };
        (arch, Use::Color { denoise })
    };
    match OFFICIAL
        .iter()
        .find(|m| m.factor == factor && (m.arch, m.purpose) == wanted)
    {
        Some(model) => Ok(ModelChoice {
            model: model.clone(),
            gray,
            denoise,
        }),
        None => bail!(Internal, "no network for {wanted:?} at {factor}×"),
    }
}

/// The error for a network that is not installed.
pub(crate) fn missing(model: &Model) -> sumiya_core::Error {
    sumiya_core::Error::new(
        ErrorKind::Component,
        format!("{} is not installed", model.name),
    )
    .key("error-models-missing")
    .arg("model", &model.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose(gray: bool, size: (u32, u32), factor: u8, profile: Profile, noise: Noise) -> String {
        let analysis = Analysis {
            gray,
            noisy: true,
            ..Analysis::default()
        };
        let (o, c) = (Overrides::default(), HashMap::new());
        select(&analysis, size, factor, profile, noise, &o, &c)
            .unwrap()
            .model
            .name
    }

    #[test]
    fn the_catalogue_is_complete() {
        let all = official_models();
        assert_eq!(all.len(), 22);
        let gray = all.iter().filter(|m| m.arch == Arch::Esrgan).count();
        assert_eq!(gray, 14);
        // Every combination a page can ask for exists.
        for factor in [2, 4] {
            for profile in Profile::ALL {
                for noise in [Noise::Off, Noise::On] {
                    choose(false, (800, 800), factor, profile, noise);
                }
            }
            for height in [900, 1300, 1400, 1500, 1700, 1900, 4000] {
                choose(true, (1200, height), factor, Profile::Speed, Noise::Off);
            }
        }
    }
    #[test]
    fn thresholds() {
        for (height, network) in [
            (1250, 1200),
            (1251, 1300),
            (1760, 1600),
            (1761, 1920),
            (1984, 1920),
            (1985, 2048),
        ] {
            assert_eq!(bucket(height), network);
        }
        let strip = choose(true, (1000, 3200), 2, Profile::Speed, Noise::Off);
        assert!(strip.contains("1400p"), "{strip}");
    }
    #[test]
    fn same_networks_as_version_0_2() {
        let size = (64, 64);
        for (factor, profile, arch) in [
            (2, Profile::Saver, "_SPAN_S_"),
            (2, Profile::Speed, "_SPAN_S_"),
            (2, Profile::Quality, "_FDAT_M_"),
            (2, Profile::Maximum, "_FDAT_M_"),
            (4, Profile::Speed, "_FDAT_M_"),
            (4, Profile::Quality, "_FDAT_XL_"),
        ] {
            let name = choose(false, size, factor, profile, Noise::Off);
            assert!(
                name.starts_with(&format!("{factor}x_")) && name.contains(arch),
                "{name}"
            );
            assert!(name.contains("detail"));
        }
        let clean = choose(false, size, 4, Profile::Quality, Noise::Detect);
        assert!(clean.contains("denoise_FDAT_XL"));
        // The gray networks have no variant for noise.
        assert!(!choose(true, size, 4, Profile::Quality, Noise::On).contains("denoise"));
    }
    #[test]
    fn a_choice_by_hand_wins_while_the_file_exists() {
        let mine = Model {
            name: "mine.onnx".into(),
            sha: ContentHash::of(b"mine"),
            factor: 3,
            arch: Arch::Custom,
            purpose: Use::Any,
            tile: Some(256),
            output_channels: Some(3),
            official: false,
        };
        let mut custom = HashMap::from([(mine.name.clone(), mine)]);
        let overrides = Overrides {
            color_model: Some("mine.onnx".into()),
            ..Overrides::default()
        };
        let page = Analysis::default();
        let pick = |custom: &HashMap<_, _>| {
            select(
                &page,
                (9, 9),
                2,
                Profile::Speed,
                Noise::Off,
                &overrides,
                custom,
            )
            .unwrap()
            .model
        };
        assert_eq!(pick(&custom).factor, 3);
        custom.clear();
        assert_eq!(pick(&custom).arch, Arch::Span);
    }
}
