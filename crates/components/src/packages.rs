//! Parts our own releases make because nobody publishes them ready to use: the reduced
//! Java runtime and the bridge to extensions. A signed list says which files belong to
//! which version.
use crate::{
    catalogue::Archive,
    fetch::Fetcher,
    signed::{PublicKey, SecretKey},
    unpack::{document, plain_name},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};
use sumiya_core::{ContentHash, Context, Ctl, Error, ErrorKind, Priority, Result, ensure};
use sumiya_exec::Exec;

pub(crate) const LIST: &str = "packages.json";
const MAX_LIST: usize = 1 << 20;

/// Where packages come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageSource {
    /// A folder on this computer, made by `xtask`.
    Folder(PathBuf),
    /// The address of the folder that holds `packages.json`.
    Url(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PackageList {
    pub format: u32,
    pub packages: Vec<Package>,
}
/// One ZIP file. Its members are laid out like the folder of the part.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    /// Id of the part.
    pub id: String,
    pub version: String,
    pub file: String,
    pub size: u64,
    pub sha256: ContentHash,
    /// Bytes once unpacked.
    pub installed: u64,
}
impl PackageList {
    /// The signed list of an earlier release, read before publishing another.
    pub fn published(path: &Path, key: &PublicKey) -> Result<Self> {
        let raw = document(path, MAX_LIST)?;
        let signature = document(&path.with_added_extension("sig"), 1024)?;
        Self::verified(&raw, &signature, key)
    }

    fn verified(raw: &[u8], signature: &[u8], key: &PublicKey) -> Result<Self> {
        key.verify(raw, &String::from_utf8_lossy(signature))?;
        Self::parse(raw)
    }

    pub fn into_package(self, id: &str, version: &str) -> Option<Package> {
        self.packages
            .into_iter()
            .find(|p| p.id == id && p.version == version)
    }

    fn parse(raw: &[u8]) -> Result<Self> {
        let list: Self = serde_json::from_slice(raw)?;
        ensure!(
            list.format == 1,
            Unsupported,
            "package list format {}",
            list.format
        );
        for p in &list.packages {
            ensure!(
                [&p.id, &p.version, &p.file]
                    .into_iter()
                    .all(|n| plain_name(n)),
                Integrity,
                "impossible names in the package list"
            );
        }
        Ok(list)
    }
}

impl PackageSource {
    pub(crate) async fn list(
        &self,
        exec: &Exec,
        fetcher: &Fetcher,
        key: &PublicKey,
        ctl: &Ctl,
    ) -> Result<PackageList> {
        let (raw, signature) = match self {
            Self::Folder(folder) => {
                let (path, key) = (folder.join(LIST), key.clone());
                return exec
                    .disk(ctl, move || PackageList::published(&path, &key))
                    .await;
            }
            Self::Url(base) => {
                let base = base.trim_end_matches('/');
                (
                    fetcher
                        .document(&format!("{base}/{LIST}"), MAX_LIST, ctl)
                        .await?,
                    fetcher
                        .document(&format!("{base}/{LIST}.sig"), 1024, ctl)
                        .await?,
                )
            }
        };
        PackageList::verified(&raw, &signature, key)
    }
    /// The verified file of a package.
    pub(crate) async fn file(
        &self,
        package: &Package,
        exec: &Exec,
        fetcher: &Fetcher,
        downloads: &Path,
        ctl: &Ctl,
        progress: impl Fn(u64),
    ) -> Result<PathBuf> {
        match self {
            Self::Folder(folder) => {
                let (path, inner, wanted) =
                    (folder.join(&package.file), ctl.clone(), package.sha256);
                let path = exec
                    .disk(ctl, move || {
                        let (found, _) = crate::unpack::digest_file(&path, &inner)?;
                        ensure!(found == wanted, Integrity, "{} changed", path.display());
                        Ok(path)
                    })
                    .await?;
                progress(package.size);
                Ok(path)
            }
            Self::Url(base) => {
                let url = format!("{}/{}", base.trim_end_matches('/'), package.file);
                fetcher
                    .file(
                        exec,
                        &url,
                        package.sha256,
                        package.size,
                        downloads,
                        ctl,
                        progress,
                    )
                    .await
            }
        }
    }
}

/// Every file below `folder` as `(path with slashes, size)`, sorted. Links are refused.
pub(crate) fn files_below(folder: &Path) -> Result<Vec<(String, u64)>> {
    fn walk(root: &Path, folder: &Path, out: &mut Vec<(String, u64)>) -> Result<()> {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let (path, kind) = (entry.path(), entry.file_type()?);
            ensure!(!kind.is_symlink(), Invalid, "{} is a link", path.display());
            if kind.is_dir() {
                walk(root, &path, out)?;
            } else {
                let name = path
                    .strip_prefix(root)
                    .map_err(|e| Error::from_cause(ErrorKind::Internal, e))?
                    .to_str()
                    .or_kind(ErrorKind::Invalid, "file name that is not Unicode")?
                    .replace('\\', "/");
                crate::unpack::safe(&name)?;
                out.push((name, entry.metadata()?.len()));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(folder, folder, &mut out)?;
    out.sort();
    Ok(out)
}

/// Release side: put a folder into `<id>-<version>.zip` below `out`.
pub fn pack_folder(id: &str, version: &str, folder: &Path, out: &Path) -> Result<Package> {
    let file = format!("{id}-{version}.zip");
    ensure!(plain_name(&file), Invalid, "{file:?} is no file name");
    fs::create_dir_all(out)?;
    let mut temp = tempfile::NamedTempFile::new_in(out)?;
    let mut installed = 0;
    {
        let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(temp.as_file_mut()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .compression_level(Some(6));
        for (name, size) in files_below(folder)? {
            zip.start_file(&*name, options)
                .or_kind(ErrorKind::Storage, "writing the package")?;
            std::io::copy(&mut File::open(folder.join(&name))?, &mut zip)?;
            installed += size;
        }
        zip.finish()
            .or_kind(ErrorKind::Storage, "writing the package")?
            .flush()?;
    }
    ensure!(installed > 0, Invalid, "{} is empty", folder.display());
    let target = out.join(&file);
    temp.persist(&target).map_err(|e| e.error)?;
    let (sha256, size) = crate::unpack::digest_file(&target, &Ctl::new(Priority::Background))?;
    Ok(Package {
        id: id.to_owned(),
        version: version.to_owned(),
        file,
        size,
        sha256,
        installed,
    })
}
/// Release side: write the signed list of the packages in `out`.
pub fn write_packages(packages: Vec<Package>, out: &Path, key: &SecretKey) -> Result<()> {
    let raw = serde_json::to_vec_pretty(&PackageList {
        format: 1,
        packages,
    })?;
    ensure!(raw.len() <= MAX_LIST, Invalid, "package list too large");
    PackageList::parse(&raw)?;
    fs::write(out.join(format!("{LIST}.sig")), key.sign(&raw))?;
    fs::write(out.join(LIST), raw)?;
    Ok(())
}

pub(crate) const FORMAT: Archive = Archive::Zip;
