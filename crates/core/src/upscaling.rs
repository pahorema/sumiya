//! Choices about image enhancement, independent of how it is carried out.
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// Order of urgency for any kind of work. A page on screen comes before everything;
/// work nobody is waiting for comes last.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub enum Priority {
    /// Someone is looking at an empty space until this finishes.
    #[default]
    Visible,
    /// The page a turn away.
    Adjacent,
    /// Further ahead in the reading direction.
    Prefetch,
    /// Covers and page thumbnails on screen.
    Thumbnail,
    /// Downloads, updates, indexing.
    Background,
}
impl Priority {
    pub const ALL: [Self; 5] = [
        Self::Visible,
        Self::Adjacent,
        Self::Prefetch,
        Self::Thumbnail,
        Self::Background,
    ];
}

/// When the reader processes pages without being asked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AutoMode {
    Off,
    /// Only pages shown larger than their own pixels.
    Needed,
    #[default]
    Always,
}

/// Noise reduction for colour pages; the manga networks have no variant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Noise {
    #[default]
    Off,
    Detect,
    On,
}

/// How much time and energy a page may cost.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub enum Profile {
    /// Only what is on screen, smallest networks, nothing ahead.
    Saver,
    #[default]
    #[serde(alias = "Fast")]
    Speed,
    /// Larger networks. Version 0.2 called this level High, and before that Balanced.
    #[serde(alias = "High", alias = "Balanced")]
    Quality,
    /// The largest network available for the factor, whatever it takes.
    Maximum,
}
impl Profile {
    pub const ALL: [Self; 4] = [Self::Saver, Self::Speed, Self::Quality, Self::Maximum];
}

/// Where inference runs. There is deliberately no processor option.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Auto,
    /// TensorRT for RTX.
    Rtx,
    Cuda,
    /// Any card with DirectX 12, on Windows.
    Directml,
    /// Any card with Vulkan: the one for everybody on Linux.
    Webgpu,
}
impl Provider {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Rtx,
        Self::Cuda,
        Self::Directml,
        Self::Webgpu,
    ];
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Rtx => "rtx",
            Self::Cuda => "cuda",
            Self::Directml => "directml",
            Self::Webgpu => "webgpu",
        }
    }
    pub const fn title(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Rtx => "TensorRT-RTX",
            Self::Cuda => "CUDA",
            Self::Directml => "DirectML",
            Self::Webgpu => "WebGPU",
        }
    }
}
impl fmt::Display for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for Provider {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|p| p.as_str().eq_ignore_ascii_case(s))
            .ok_or_else(|| format!("unknown provider {s}"))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpscaleSettings {
    pub mode: AutoMode,
    /// 0 picks 2× or 4× from the room on screen.
    pub factor: u8,
    pub profile: Profile,
    pub noise: Noise,
    pub provider: Provider,
    /// Pages processed ahead of the one on screen.
    pub ahead: u8,
    /// 0 lets calibration choose.
    pub tile: u32,
    /// Process pages while a chapter downloads.
    pub downloads: bool,
    pub download_factor: u8,
    /// Prepare saved chapters while the computer is not in use.
    pub idle: bool,
    /// Prepare saved chapters between these two minutes of the day.
    pub schedule: Option<(u16, u16)>,
    /// Keep working on battery.
    pub on_battery: bool,
    /// A network chosen by hand for black and white pages, by file name.
    pub gray_model: Option<String>,
    /// A network chosen by hand for colour pages, by file name.
    pub color_model: Option<String>,
}
impl Default for UpscaleSettings {
    fn default() -> Self {
        Self {
            mode: AutoMode::Always,
            factor: 0,
            profile: Profile::Speed,
            noise: Noise::Off,
            provider: Provider::Auto,
            ahead: 2,
            tile: 0,
            downloads: false,
            download_factor: 2,
            idle: false,
            schedule: None,
            on_battery: false,
            gray_model: None,
            color_model: None,
        }
    }
}
impl UpscaleSettings {
    pub fn checked(mut self) -> Self {
        if !matches!(self.factor, 0 | 2 | 4) {
            self.factor = 0;
        }
        if !matches!(self.download_factor, 2 | 4) {
            self.download_factor = 2;
        }
        self.ahead = self.ahead.min(16);
        if self.tile != 0 {
            self.tile = self.tile.clamp(160, 1024).next_multiple_of(16);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_from_earlier_versions() {
        for (old, new) in [
            ("Fast", Profile::Speed),
            ("Balanced", Profile::Quality),
            ("High", Profile::Quality),
        ] {
            assert_eq!(
                serde_json::from_str::<Profile>(&format!("\"{old}\"")).unwrap(),
                new
            );
        }
        assert_eq!("RTX".parse(), Ok(Provider::Rtx));
        assert!("cpu".parse::<Provider>().is_err());
        assert!(Priority::Visible < Priority::Background);
    }
}
