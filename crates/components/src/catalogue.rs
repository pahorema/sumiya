//! What can be installed. One data file, compiled in.
//!
//! To add a part, append it to `catalogue.json`: the address, the SHA-256 and the exact
//! size of every file, and the members to take out of it. `to` is relative to the folder
//! of the part and should start with a folder of its own, because `runtime/` beside the
//! executable is one such folder shared by all of them. Official upscaling networks also
//! need an entry in `crates/inference/models.sha256` with a name `official()` understands.
//! Other parts get their paths from [`crate::Components::location`]. A part that differs
//! by system appears once for each, with the same `id` and a `platform`.
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, sync::LazyLock};
use sumiya_core::{ContentHash, ErrorKind, Result, ensure};

const BUILT_IN: &str = include_str!("../catalogue.json");
/// What this program runs on, as the catalogue, archives and updates call it.
pub const PLATFORM: &str = if cfg!(all(windows, target_arch = "x86_64")) {
    "win-x64"
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    "linux-x64"
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    "linux-aarch64"
} else if cfg!(all(target_os = "android", target_arch = "aarch64")) {
    "android-arm64"
} else {
    "other"
};
/// Parts that run networks. Where there is none of them networks are of no use.
const ENGINES: [&str; 3] = ["directml", "onnxruntime", "webgpu"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Catalogue {
    pub format: u32,
    pub parts: Vec<Part>,
}

/// Something that can be installed or removed as a whole.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub id: String,
    /// Where it runs, one of the values of [`PLATFORM`]. Nothing means everywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// Localisation key of its name. The key with `-text` at the end explains it.
    pub title: String,
    pub version: String,
    /// Made by our own releases instead of downloaded from its author. The files are
    /// then listed in the signed package list.
    #[serde(default)]
    pub package: bool,
    pub files: Vec<Download>,
    /// Files that show that a package is there, relative to its folder.
    #[serde(default)]
    pub key: Vec<String>,
    #[serde(default)]
    pub needs: Needs,
    /// Each entry is a choice: one of its parts has to be there. The first is installed
    /// when none is.
    #[serde(default)]
    pub depends: Vec<Vec<String>>,
    pub licence: Licence,
    /// Bytes on disk once installed.
    pub size: u64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Download {
    pub name: String,
    pub url: String,
    pub sha256: ContentHash,
    pub size: u64,
    pub format: Archive,
    pub take: Vec<Take>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Archive {
    /// The file itself.
    Plain,
    Zip,
    Seven,
    /// `tar.gz`, as most things for Linux come.
    Tgz,
    /// `tar.xz`
    Txz,
}
/// A member of an archive and where it goes. A name with `/` at the end stands for the
/// whole folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Take {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<ContentHash>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Needs {
    /// A graphics card that can run networks: DirectX 12 on Windows, Vulkan elsewhere.
    pub gpu: bool,
    /// The weights cannot be expanded to full precision.
    pub halves: bool,
    pub nvidia: bool,
    /// Oldest NVIDIA driver, such as `580.88`.
    pub driver: Option<String>,
    /// Lowest CUDA compute capability, such as `8.6`.
    pub compute: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Licence {
    pub name: String,
    pub url: String,
    /// Our own ZIP may contain it.
    pub bundle: bool,
}

/// What this computer has, as far as parts care. Filled in by whoever looked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Hardware {
    pub gpu: bool,
    pub halves: bool,
    pub nvidia: bool,
    pub driver: Option<(u32, u32)>,
    pub compute: Option<(u32, u32)>,
}

impl Needs {
    /// The localisation key of what is missing here, if anything is.
    pub fn unmet(&self, hardware: &Hardware) -> Option<&'static str> {
        // An unknown value does not stand in the way: trying is the better test.
        let below = |wanted: &Option<String>, have: Option<(u32, u32)>| {
            wanted
                .as_deref()
                .and_then(numbers)
                .zip(have)
                .is_some_and(|(wanted, have)| have < wanted)
        };
        if self.nvidia && !hardware.nvidia {
            Some("component-needs-nvidia")
        } else if self.gpu && !hardware.gpu {
            Some("component-needs-gpu")
        } else if self.halves && !hardware.halves {
            Some("error-gpu-precision")
        } else if below(&self.compute, hardware.compute) {
            Some("component-needs-compute")
        } else if below(&self.driver, hardware.driver) {
            Some("component-needs-driver")
        } else {
            None
        }
    }
}
fn numbers(text: &str) -> Option<(u32, u32)> {
    let (major, minor) = text.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

impl Catalogue {
    pub fn built_in() -> Result<Self> {
        Self::parse(BUILT_IN)
    }
    pub fn parse(text: &str) -> Result<Self> {
        Self::parse_for(text, PLATFORM)
    }
    pub(crate) fn parse_for(text: &str, platform: &str) -> Result<Self> {
        let mut all: Self = serde_json::from_str(text)?;
        all.parts
            .retain(|p| p.platform.as_deref().is_none_or(|p| p == platform));
        // Unlike the desktop builds, Android has only one engine. Installing
        // page models by themselves must bring it along too.
        if platform == "android-arm64" && all.part("webgpu").is_some() {
            for part in all
                .parts
                .iter_mut()
                .filter(|p| p.id.starts_with("models-") && p.depends.is_empty())
            {
                part.depends.push(vec!["webgpu".into()]);
            }
        }
        all.settle();
        all.check()?;
        Ok(all)
    }
    pub fn part(&self, id: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.id == id)
    }
    /// Add parts known only at run time.
    pub fn extend(&mut self, parts: impl IntoIterator<Item = Part>) -> Result<()> {
        self.parts.extend(parts);
        self.settle();
        self.check()
    }
    /// Leave out of each choice what exists only for other systems, and with it the parts
    /// that cannot work here for lack of it.
    fn settle(&mut self) {
        static EVERYWHERE: LazyLock<HashSet<String>> = LazyLock::new(|| {
            let all = serde_json::from_str::<Catalogue>(BUILT_IN);
            all.into_iter()
                .flat_map(|a| a.parts)
                .map(|p| p.id)
                .collect()
        });
        let engine = self.parts.iter().any(|p| ENGINES.contains(&p.id.as_str()));
        self.parts.retain(|p| engine || !p.needs.gpu);
        loop {
            let here: HashSet<String> = self.parts.iter().map(|p| p.id.clone()).collect();
            let before = self.parts.len();
            self.parts.retain_mut(|part| {
                part.depends.iter_mut().all(|choice| {
                    let written = choice.len();
                    choice.retain(|id| here.contains(id) || !EVERYWHERE.contains(id));
                    // Empty from the start is a mistake, which `check` finds.
                    written == 0 || !choice.is_empty()
                })
            });
            if self.parts.len() == before {
                return;
            }
        }
    }
    pub(crate) fn check(&self) -> Result<()> {
        ensure!(
            self.format == 1,
            Unsupported,
            "catalogue format {}",
            self.format
        );
        let mut seen = HashSet::new();
        for part in &self.parts {
            // Ids and versions become folder names.
            for name in [&part.id, &part.version] {
                ensure!(
                    crate::unpack::plain_name(name),
                    Invalid,
                    "{name:?} cannot be a folder"
                );
            }
            ensure!(
                seen.insert(&part.id),
                Invalid,
                "{} is listed twice",
                part.id
            );
            ensure!(
                part.package != part.files.iter().any(|f| !f.take.is_empty()),
                Invalid,
                "{} needs files or has to be a package",
                part.id
            );
            for take in part.files.iter().flat_map(|f| &f.take) {
                crate::unpack::safe(&take.to)
                    .map_err(|e| e.with_kind(ErrorKind::Invalid).context(part.id.clone()))?;
            }
            for choice in &part.depends {
                ensure!(!choice.is_empty(), Invalid, "empty choice in {}", part.id);
                for id in choice {
                    ensure!(
                        self.part(id).is_some_and(|p| p.id != part.id),
                        Invalid,
                        "{} depends on {id}, which does not exist",
                        part.id
                    );
                }
            }
        }
        Ok(())
    }
}
impl Part {
    /// Files that must exist for the part to be usable, relative to its folder.
    pub fn proof(&self) -> Vec<&str> {
        if !self.key.is_empty() {
            return self.key.iter().map(String::as_str).collect();
        }
        self.files
            .iter()
            .flat_map(|f| &f.take)
            .map(|t| t.to.as_str())
            // Losing a licence text does not make a library unusable.
            .filter(|to| {
                !to.ends_with('/')
                    && to
                        .rsplit('/')
                        .next()
                        .is_some_and(|n| n.contains('.') && !n.ends_with(".txt"))
            })
            .collect()
    }
    /// Bytes to download, as far as the catalogue knows.
    pub fn download(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// For every system, whichever one this runs on.
    #[test]
    fn the_built_in_catalogue_is_sound() {
        let platforms = ["win-x64", "linux-x64", "linux-aarch64", "android-arm64"];
        for platform in platforms {
            sound(platform);
        }
        let networks: Vec<Part> = serde_json::from_str::<Catalogue>(BUILT_IN).unwrap().parts;
        let known = |p: &Part| {
            let platform = p.platform.as_deref();
            platform.is_none_or(|p| platforms.contains(&p))
        };
        assert!(networks.iter().all(known));
    }
    /// Nothing is offered that could not work, and nothing keeps the program from starting.
    #[test]
    fn a_system_without_parts_has_a_catalogue_all_the_same() {
        let all = Catalogue::parse_for(BUILT_IN, "other").unwrap();
        assert!(all.parts.is_empty());
    }
    fn sound(platform: &str) {
        let all = Catalogue::parse_for(BUILT_IN, platform).unwrap();
        for part in &all.parts {
            assert!(part.size > 0 && !part.proof().is_empty(), "{}", part.id);
            for file in &part.files {
                assert!(file.url.starts_with("https://") && file.size > 0);
                let whole = file.take.iter().any(|t| t.from.ends_with('/'));
                assert!(!whole || !part.key.is_empty(), "{}: what shows it", part.id);
            }
        }
        let card = if platform.starts_with("win") {
            "directml"
        } else {
            "webgpu"
        };
        assert!(all.part(card).is_some(), "{card} for {platform}");
        for id in ["java", "suwayomi", "bridge", "tensorrt-rtx", "cuda"] {
            assert_eq!(
                all.part(id).is_some(),
                platform != "android-arm64",
                "{id} for {platform}"
            );
        }
        // The networks may not be sold, so they never travel with the application.
        for part in all.parts.iter().filter(|p| p.id.starts_with("models-")) {
            assert!(!part.licence.bundle);
            assert!(part.files[0].take.iter().all(|t| t.sha256.is_some()));
        }
        let networks = all.parts.iter().filter(|p| p.id.starts_with("models-"));
        let count: usize = networks.map(|p| p.files[0].take.len()).sum();
        assert_eq!(count, 22);
    }
    #[test]
    fn android_finds_the_runtime_without_a_separate_provider() {
        use crate::{Components, Fetcher, Trust};
        use sumiya_core::Paths;
        let catalogue = Catalogue::parse_for(BUILT_IN, "android-arm64").unwrap();
        assert!(catalogue.part("webgpu").unwrap().depends.is_empty());
        for model in ["models-manga", "models-illustration"] {
            assert_eq!(catalogue.part(model).unwrap().depends, [["webgpu"]]);
        }
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("runtime");
        let library = folder.join("webgpu/libonnxruntime.so");
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        let components = Components::with(
            sumiya_exec::Exec::new(Default::default()).unwrap(),
            &Paths::single(root.path()),
            vec![folder],
            Trust::default(),
            catalogue,
            Fetcher::new().unwrap(),
        )
        .unwrap();
        assert!(components.ort().is_none());
        std::fs::write(&library, []).unwrap();
        assert!(components.ort().is_none());
        std::fs::write(&library, b"\x7fELF").unwrap();
        let file = std::fs::File::open(&library).unwrap();
        assert!(components.ort().is_none());
        let mut mode = file.metadata().unwrap().permissions();
        mode.set_readonly(true);
        file.set_permissions(mode).unwrap();
        drop(file);
        let ort = components.ort().unwrap();
        assert_eq!(ort.ort_dll, Some(library));
        assert!(ort.webgpu_dir.is_none());
    }
    #[test]
    fn mistakes_in_a_catalogue_are_found() {
        let good = Catalogue::parse_for(BUILT_IN, "linux-x64").unwrap();
        let broken = |change: fn(&mut Part)| {
            let mut copy = good.clone();
            change(&mut copy.parts[1]);
            let text = serde_json::to_string(&copy).unwrap();
            assert!(Catalogue::parse_for(&text, "linux-x64").is_err());
        };
        broken(|p| p.id = "../up".into());
        broken(|p| p.id = "java".into());
        broken(|p| p.files[0].take[0].to = "..\\evil.dll".into());
        broken(|p| p.depends.push(vec!["nothing".into()]));
        broken(|p| p.files.clear());
    }
    #[test]
    fn hardware_requirements() {
        let all = Catalogue::parse_for(BUILT_IN, "linux-aarch64").unwrap();
        let rtx = &all.part("tensorrt-rtx").unwrap().needs;
        let mut card = Hardware {
            gpu: true,
            halves: true,
            nvidia: true,
            driver: Some((621, 47)),
            compute: Some((12, 0)),
        };
        assert_eq!(rtx.unmet(&card), None);
        card.driver = Some((572, 10));
        assert_eq!(rtx.unmet(&card), Some("component-needs-driver"));
        card.compute = Some((7, 5));
        assert_eq!(rtx.unmet(&card), Some("component-needs-compute"));
        card.nvidia = false;
        assert_eq!(rtx.unmet(&card), Some("component-needs-nvidia"));
        assert!(all.part("onnxruntime").unwrap().needs.gpu);
        let windows = Catalogue::parse_for(BUILT_IN, "win-x64").unwrap();
        assert!(!windows.part("onnxruntime").unwrap().needs.gpu);
        assert_eq!(all.part("models-manga").unwrap().needs.unmet(&card), None);
        assert!(Needs::default().unmet(&Hardware::default()).is_none());
        let translation = Needs {
            gpu: true,
            halves: true,
            ..Default::default()
        };
        assert_eq!(translation.unmet(&card), None);
        card.halves = false;
        assert_eq!(translation.unmet(&card), Some("error-gpu-precision"));
        assert_eq!(all.part("models-manga").unwrap().needs.unmet(&card), None);
    }
}
