//! Where everything lives on disk. Only names: nothing here creates a folder.
use crate::{ChapterId, MangaId};
use std::path::{Path, PathBuf};

/// `base` belongs to the installation and holds what profiles share. `root` belongs to
/// one profile. The first profile uses `base` itself, as version 0.2 did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    base: PathBuf,
    root: PathBuf,
}
impl Paths {
    pub fn single(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            base: root.clone(),
            root,
        }
    }
    /// A further profile. Its folder name is an identifier made by us, not user text.
    pub fn profile(base: impl Into<PathBuf>, id: &str) -> Self {
        let base = base.into();
        Self {
            root: base.join("profiles").join(id),
            base,
        }
    }
    pub fn base(&self) -> &Path {
        &self.base
    }
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn database(&self) -> PathBuf {
        self.root.join("reader.sqlite")
    }
    pub fn chapters(&self) -> PathBuf {
        self.root.join("chapters")
    }
    /// The pages of one chapter: `0.img`, `1.img`… with the bytes the source sent.
    pub fn chapter(&self, id: ChapterId) -> PathBuf {
        self.chapters().join(id.to_string())
    }
    pub fn page(&self, id: ChapterId, index: u32) -> PathBuf {
        self.chapter(id).join(format!("{index}.img"))
    }
    pub fn covers(&self) -> PathBuf {
        self.root.join("covers")
    }
    pub fn cover(&self, id: MangaId, revision: i64) -> PathBuf {
        self.covers().join(format!("{id}-{revision}.img"))
    }
    /// Outside the cache folder proper: trimming must never reach it.
    pub fn custom_cover(&self, id: MangaId, revision: i64) -> PathBuf {
        self.covers()
            .join("custom")
            .join(format!("{id}-{revision}.img"))
    }
    pub fn extensions(&self) -> PathBuf {
        self.root.join("extensions")
    }
    /// Preferences and cookies of the extensions, one folder per package.
    pub fn jvm(&self) -> PathBuf {
        self.root.join("jvm")
    }
    pub fn upscaled(&self) -> PathBuf {
        self.root.join("upscaled")
    }
    pub fn backups(&self) -> PathBuf {
        self.root.join("backups")
    }
    /// Files that can always be made again.
    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }
    pub fn temp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub fn logs(&self) -> PathBuf {
        self.base.join("logs")
    }
    pub fn models(&self) -> PathBuf {
        self.base.join("models")
    }
    pub fn engines(&self) -> PathBuf {
        self.base.join("engines")
    }
    pub fn components(&self) -> PathBuf {
        self.base.join("components")
    }
    pub fn profiles_file(&self) -> PathBuf {
        self.base.join("profiles.json")
    }
}
