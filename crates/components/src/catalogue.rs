//! What can be installed. One data file, compiled in.
//!
//! To add a part, append it to `catalogue.json`: the address, the SHA-256 and the exact
//! size of every file, and the members to take out of it. `to` is relative to the folder
//! of the part and should start with a folder of its own, because `runtime/` beside the
//! executable is one such folder shared by all of them. Networks need no code; anything
//! else gets its path from [`crate::Components::location`].
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use sumiya_core::{ContentHash, ErrorKind, Result, ensure};

const BUILT_IN: &str = include_str!("../catalogue.json");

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
    pub directx12: bool,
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
    pub directx12: bool,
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
        } else if self.directx12 && !hardware.directx12 {
            Some("component-needs-directx12")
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
        let all: Self = serde_json::from_str(text)?;
        all.check()?;
        Ok(all)
    }
    pub fn part(&self, id: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.id == id)
    }
    /// Add parts known only at run time.
    pub fn extend(&mut self, parts: impl IntoIterator<Item = Part>) -> Result<()> {
        self.parts.extend(parts);
        self.check()
    }
    fn check(&self) -> Result<()> {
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

    #[test]
    fn the_built_in_catalogue_is_sound() {
        let all = Catalogue::built_in().unwrap();
        for part in &all.parts {
            assert!(part.size > 0 && !part.proof().is_empty(), "{}", part.id);
            for file in &part.files {
                assert!(file.url.starts_with("https://") && file.size > 0);
            }
        }
        for id in [
            "java",
            "suwayomi",
            "bridge",
            "directml",
            "tensorrt-rtx",
            "cuda",
        ] {
            assert!(all.part(id).is_some(), "{id}");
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
    fn mistakes_in_a_catalogue_are_found() {
        let good = Catalogue::built_in().unwrap();
        let broken = |change: fn(&mut Part)| {
            let mut copy = good.clone();
            change(&mut copy.parts[1]);
            let text = serde_json::to_string(&copy).unwrap();
            assert!(Catalogue::parse(&text).is_err());
        };
        broken(|p| p.id = "../up".into());
        broken(|p| p.id = "java".into());
        broken(|p| p.files[0].take[0].to = "..\\evil.dll".into());
        broken(|p| p.depends.push(vec!["nothing".into()]));
        broken(|p| p.files.clear());
    }
    #[test]
    fn hardware_requirements() {
        let all = Catalogue::built_in().unwrap();
        let rtx = &all.part("tensorrt-rtx").unwrap().needs;
        let mut card = Hardware {
            directx12: true,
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
        assert_eq!(all.part("directml").unwrap().needs.unmet(&card), None);
        assert!(Needs::default().unmet(&Hardware::default()).is_none());
    }
}
