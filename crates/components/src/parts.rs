//! Which parts are here, and changing that.
use crate::{
    catalogue::{Catalogue, Hardware, Licence, Part, Take},
    fetch::Fetcher,
    packages::{FORMAT, Package, PackageSource},
    signed::PublicKey,
    unpack::{Written, digest_file, directory, document, plain_name, regular, unpack},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};
use sumiya_core::{
    ComponentPhase, Context, Ctl, Error, ErrorKind, Event, Paths, Result, Timestamp, bail, ensure,
};
use sumiya_exec::Exec;

/// Written last. A part without it does not exist, whatever else is in its folder.
const ACTIVE: &str = "active.json";
/// Missing on the bridges bundled before 0.4.
pub const BRIDGE_VERSION: &str = "shim/version";
const STAGING: &str = ".staging-";
const MAX_ACTIVE: usize = 64 << 20;
/// Free space to leave on the disk after an installation.
const SPARE: u64 = 512 << 20;
/// Age after which an unfinished folder belongs to nobody.
const SETTLED: Duration = Duration::from_secs(600);
/// Bytes between two progress events.
const STEP: u64 = 2 << 20;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Active {
    version: String,
    /// A repair must not unpack over the live copy of the same version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generation: Option<String>,
    installed: Timestamp,
    files: Vec<Written>,
}
impl Active {
    fn directory(&self) -> &str {
        self.generation.as_deref().unwrap_or(&self.version)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum PartState {
    /// Came with the application.
    Bundled,
    Installed,
    /// Installed, but this version of the application wants another one.
    Outdated,
    Missing,
    /// This computer cannot use it. Holds the localisation key of the reason.
    Incompatible(&'static str),
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PartStatus {
    pub id: String,
    /// Localisation key of the name.
    pub title: String,
    /// The version the application wants.
    pub version: String,
    /// The version that is installed.
    pub installed: Option<String>,
    pub state: PartState,
    /// Worth installing on this computer, and not there yet.
    pub recommended: bool,
    pub licence: Licence,
    /// Bytes to download, unless it is a package whose list was not read yet.
    pub download: u64,
    /// Bytes on disk: now if it is there, after installing otherwise.
    pub size: u64,
    pub depends: Vec<Vec<String>>,
}

/// Paths the extension host needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JavaParts {
    /// Folder with `bin/server/jvm.dll`, or `lib/server/libjvm.so`.
    pub home: PathBuf,
    pub compat_jar: PathBuf,
    pub apksig_jar: PathBuf,
    /// Folder with the classes of the bridge.
    pub shim: PathBuf,
}
/// Paths of the libraries for graphics cards. Every one can be missing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OrtParts {
    pub ort_dll: Option<PathBuf>,
    pub rtx_dir: Option<PathBuf>,
    pub cuda_dir: Option<PathBuf>,
    pub cudnn_dir: Option<PathBuf>,
    /// The build of ONNX Runtime with DirectML, and DirectML itself.
    pub directml: Option<(PathBuf, PathBuf)>,
    /// Folder of the provider for every card with Vulkan.
    pub webgpu_dir: Option<PathBuf>,
}

/// Result of comparing an installed part with what was installed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Checked {
    pub files: u32,
    /// Missing or changed files.
    pub damaged: Vec<String>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Space {
    /// Installed parts.
    pub parts: u64,
    /// Unfinished and leftover downloads.
    pub downloads: u64,
    /// Free on the disk that holds them.
    pub free: u64,
}

/// Who may publish the packages made by our own releases, and where they are.
#[derive(Clone, Debug, Default)]
pub struct Trust {
    pub key: Option<PublicKey>,
    pub packages: Option<PackageSource>,
}

struct Shared {
    exec: Exec,
    catalogue: Catalogue,
    root: PathBuf,
    /// `models` of the profile, where version 0.2 kept the networks.
    models: PathBuf,
    /// Folders laid out like `runtime/` of the project, best first.
    bundled: Vec<PathBuf>,
    /// `MANGA_RUNTIME`, which beats everything.
    forced: Option<PathBuf>,
    hardware: Mutex<Option<Hardware>>,
    trust: Trust,
    fetcher: Fetcher,
    /// One installation at a time: they share dependencies and the disk.
    busy: tokio::sync::Mutex<()>,
}
/// Cheap to clone.
#[derive(Clone)]
pub struct Components(Arc<Shared>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Components {
    /// `bundled` is the `runtime` folder beside the executable. Development builds also
    /// look at the one of the project. `more` are parts other crates know about.
    pub fn new(
        exec: Exec,
        paths: &Paths,
        bundled: Option<PathBuf>,
        trust: Trust,
        more: Vec<Part>,
        fetcher: Fetcher,
    ) -> Result<Self> {
        let mut catalogue = Catalogue::built_in()?;
        catalogue.extend(more)?;
        let mut folders: Vec<PathBuf> = bundled.into_iter().collect();
        if cfg!(debug_assertions) {
            folders.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../runtime"));
        }
        Self::with(exec, paths, folders, trust, catalogue, fetcher)
    }
    /// With another catalogue, and only the given folders of bundled parts, best first.
    pub fn with(
        exec: Exec,
        paths: &Paths,
        bundled: Vec<PathBuf>,
        trust: Trust,
        catalogue: Catalogue,
        fetcher: Fetcher,
    ) -> Result<Self> {
        // A caller can supply a catalogue directly, without parsing it first.
        catalogue.check()?;
        Ok(Self(Arc::new(Shared {
            exec,
            catalogue,
            root: paths.components(),
            models: paths.models(),
            bundled: bundled
                .into_iter()
                .filter_map(|f| std::path::absolute(f).ok())
                .collect(),
            forced: std::env::var_os("MANGA_RUNTIME")
                .and_then(|f| std::path::absolute(PathBuf::from(f)).ok()),
            hardware: Mutex::new(None),
            trust,
            fetcher,
            busy: tokio::sync::Mutex::new(()),
        })))
    }
    pub fn catalogue(&self) -> &Catalogue {
        &self.0.catalogue
    }
    /// Updates use the same network settings as parts.
    pub fn fetcher(&self) -> &Fetcher {
        &self.0.fetcher
    }
    pub fn local_package(&self, id: &str) -> bool {
        matches!(self.0.trust.packages, Some(PackageSource::Folder(_)))
            && self.0.catalogue.part(id).is_some_and(|part| part.package)
    }
    /// Say what this computer has. Until then nothing counts as incompatible and only
    /// parts that run anywhere are recommended.
    pub fn set_hardware(&self, hardware: Hardware) {
        *lock(&self.0.hardware) = Some(hardware);
    }

    /// Every part of the catalogue. Blocks on the disk for a moment.
    pub fn status(&self) -> Vec<PartStatus> {
        let hardware = lock(&self.0.hardware).clone();
        self.0
            .catalogue
            .parts
            .iter()
            .map(|part| {
                let unmet = hardware.as_ref().and_then(|h| part.needs.unmet(h));
                let active = self.0.active(&part.id);
                let bundled = self.0.bundled(part);
                let state = match (&active, &bundled, unmet) {
                    (_, _, Some(reason)) => PartState::Incompatible(reason),
                    (Some(a), _, _) if a.version == part.version => PartState::Installed,
                    (_, Some(folder), _) if current_bundle(part, folder) => PartState::Bundled,
                    (_, Some(_), _) => PartState::Outdated,
                    (Some(_), _, _) => PartState::Outdated,
                    _ => PartState::Missing,
                };
                let size = active
                    .as_ref()
                    .map_or(part.size, |a| a.files.iter().map(|f| f.size).sum());
                PartStatus {
                    id: part.id.clone(),
                    title: part.title.clone(),
                    version: part.version.clone(),
                    installed: active.map(|a| a.version),
                    recommended: matches!(state, PartState::Missing | PartState::Outdated)
                        && self.0.recommended(part, hardware.as_ref()),
                    state,
                    licence: part.licence.clone(),
                    download: part.download(),
                    size,
                    depends: part.depends.clone(),
                }
            })
            .collect()
    }

    /// Install a part and what it needs. A download that was interrupted continues.
    pub async fn install(&self, id: &str, ctl: &Ctl) -> Result<()> {
        let _turn = tokio::select! {
            turn = self.0.busy.lock() => turn,
            () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
        };
        let mut order = Vec::new();
        let shared = self.0.clone();
        let wanted = id.to_owned();
        let list = self
            .0
            .exec
            .disk(ctl, move || {
                shared.tidy();
                shared.plan(&wanted, &mut order, 0)?;
                Ok(order)
            })
            .await?;
        for id in list {
            let part = self
                .0
                .catalogue
                .part(&id)
                .or_kind(ErrorKind::NotFound, "part")?;
            let result = self.install_one(part, ctl).await;
            let phase = match &result {
                Ok(()) => ComponentPhase::Ready,
                Err(e) => ComponentPhase::Failed(e.clone()),
            };
            self.0.announce(&id, phase);
            result.map_err(|e| e.context(format!("installing {id}")))?;
        }
        Ok(())
    }

    async fn install_one(&self, part: &Part, ctl: &Ctl) -> Result<()> {
        let shared = &self.0;
        let hardware = lock(&shared.hardware).clone();
        if let Some(reason) = hardware.as_ref().and_then(|h| part.needs.unmet(h)) {
            return Err(Error::new(
                ErrorKind::Unsupported,
                format!("{} does not run on this computer", part.id),
            )
            .key(reason));
        }
        let package = if part.package {
            Some(self.package(part, ctl).await?)
        } else {
            None
        };
        let (download, installed) = package
            .as_ref()
            .map_or((part.download(), part.size), |p| (p.size, p.installed));
        let local = self.local_package(&part.id);
        let files: Vec<_> = part
            .files
            .iter()
            .map(|f| (f.sha256, f.size))
            .chain(
                package
                    .iter()
                    .filter(|_| !local)
                    .map(|p| (p.sha256, p.size)),
            )
            .collect();
        let worker = shared.clone();
        let downloads = shared
            .exec
            .disk(ctl, move || {
                let downloads = worker.root.join("downloads");
                check_space(worker.free()?, installed, &downloads, &files)?;
                Ok(downloads)
            })
            .await?;

        // Bytes of the files before the current one.
        let before = AtomicU64::new(0);
        let shown = AtomicU64::new(u64::MAX);
        let progress = |bytes: u64| {
            let bytes = before.load(Relaxed) + bytes;
            let last = shown.load(Relaxed);
            if last == u64::MAX || bytes >= last + STEP || bytes == download || bytes < last {
                shown.store(bytes, Relaxed);
                shared.announce(
                    &part.id,
                    ComponentPhase::Downloading {
                        bytes,
                        total: download,
                    },
                );
            }
        };
        let mut archives: Vec<(PathBuf, crate::Archive, Vec<Take>)> = Vec::new();
        if let Some(package) = &package {
            let source = shared
                .trust
                .packages
                .as_ref()
                .or_kind(ErrorKind::Component, "no package source")?;
            let file = source
                .file(
                    package,
                    &shared.exec,
                    &shared.fetcher,
                    &downloads,
                    ctl,
                    progress,
                )
                .await?;
            archives.push((file, FORMAT, Vec::new()));
        }
        for file in &part.files {
            let path = shared
                .fetcher
                .file(
                    &shared.exec,
                    &file.url,
                    file.sha256,
                    file.size,
                    &downloads,
                    ctl,
                    progress,
                )
                .await
                .map_err(|e| e.context(file.name.clone()))?;
            before.fetch_add(file.size, Relaxed);
            archives.push((path, file.format, file.take.clone()));
        }
        shared.announce(&part.id, ComponentPhase::Installing);
        let (worker, part, inner) = (shared.clone(), part.clone(), ctl.clone());
        shared
            .exec
            .disk(ctl, move || {
                worker.activate(&part, &archives, installed, &inner)?;
                // A local package always belongs to its publisher, wherever it lives.
                for (path, _, _) in archives.iter().skip(usize::from(local)) {
                    let _ = fs::remove_file(path);
                }
                Ok(())
            })
            .await
    }
    async fn package(&self, part: &Part, ctl: &Ctl) -> Result<Package> {
        let unavailable = |detail: &'static str| {
            Error::new(ErrorKind::Component, detail)
                .key("error-package-unavailable")
                .arg("part", &part.id)
        };
        let source = self
            .0
            .trust
            .packages
            .as_ref()
            .ok_or_else(|| unavailable("no package source is configured"))?;
        let key = self
            .0
            .trust
            .key
            .as_ref()
            .ok_or_else(|| unavailable("this build has no key to check packages with"))?;
        let list = source.list(&self.0.exec, &self.0.fetcher, key, ctl).await?;
        list.into_package(&part.id, &part.version)
            .ok_or_else(|| unavailable("the package list does not have this version"))
    }

    /// Compare every file of an installed part with its digest.
    pub async fn verify(&self, id: &str, ctl: &Ctl) -> Result<Checked> {
        self.0.announce(id, ComponentPhase::Verifying);
        let (shared, id, inner) = (self.0.clone(), id.to_owned(), ctl.clone());
        let name = id.clone();
        let checked = self
            .0
            .exec
            .disk(ctl, move || {
                let active = shared
                    .active(&id)
                    .or_kind(ErrorKind::NotFound, format!("{id} is not installed"))?;
                let folder = shared.folder(&id, active.directory());
                let mut result = Checked::default();
                for file in &active.files {
                    inner.check()?;
                    result.files += 1;
                    let path = crate::unpack::safe(&file.path)?;
                    let library = cfg!(target_os = "android") && path.extension().is_some_and(|ext| ext == "so");
                    if !matches!(regular(&folder, &path), Ok(Some(m)) if m.len() == file.size && (!library || m.permissions().readonly())) {
                        result.damaged.push(file.path.clone());
                        continue;
                    }
                    match digest_file(&folder.join(path), &inner) {
                        Ok(found) if found == (file.sha256, file.size) => {}
                        Err(e) if e.is_cancelled() => return Err(e),
                        _ => result.damaged.push(file.path.clone()),
                    }
                }
                Ok(result)
            })
            .await;
        let phase = match &checked {
            Ok(_) => ComponentPhase::Ready,
            Err(e) => ComponentPhase::Failed(e.clone()),
        };
        self.0.announce(&name, phase);
        checked
    }

    /// Remove an installed part. The next installation or cleanup tries again to
    /// remove any files still in use.
    pub async fn remove(&self, id: &str, ctl: &Ctl) -> Result<()> {
        let _turn = self.0.busy.lock().await;
        let (shared, name) = (self.0.clone(), id.to_owned());
        self.0
            .exec
            .disk(ctl, move || {
                let active = shared
                    .active(&name)
                    .or_kind(ErrorKind::NotFound, format!("{name} is not installed"))?;
                let needing: Vec<&str> = shared
                    .catalogue
                    .parts
                    .iter()
                    .filter(|p| shared.active(&p.id).is_some())
                    .filter(|p| {
                        p.depends.iter().any(|choice| {
                            choice.contains(&name)
                                && !choice
                                    .iter()
                                    .any(|other| other != &name && shared.location(other).is_some())
                        })
                    })
                    // A copy that came with the application takes over.
                    .filter(|_| {
                        shared
                            .catalogue
                            .part(&name)
                            .is_none_or(|p| shared.bundled(p).is_none())
                    })
                    .map(|p| p.id.as_str())
                    .collect();
                if !needing.is_empty() {
                    return Err(Error::new(
                        ErrorKind::Conflict,
                        format!("{name} is needed by {}", needing.join(", ")),
                    )
                    .key("error-component-needed")
                    .arg("parts", needing.join(", ")));
                }
                fs::remove_file(shared.root.join(&name).join(ACTIVE))?;
                discard(&shared.folder(&name, active.directory()));
                Ok(())
            })
            .await?;
        self.0.announce(id, ComponentPhase::Removed);
        Ok(())
    }

    pub async fn space(&self, ctl: &Ctl) -> Result<Space> {
        let shared = self.0.clone();
        self.0
            .exec
            .disk(ctl, move || {
                let parts = shared
                    .catalogue
                    .parts
                    .iter()
                    .filter_map(|p| shared.active(&p.id))
                    .flat_map(|a| a.files)
                    .map(|f| f.size)
                    .sum();
                let downloads = fs::read_dir(shared.root.join("downloads"))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter_map(|e| Some(e.metadata().ok()?.len()))
                    .sum();
                Ok(Space {
                    parts,
                    downloads,
                    free: shared.free()?,
                })
            })
            .await
    }
    /// The cleanup button in the settings discards unfinished downloads and folders
    /// nothing points to.
    pub async fn clean(&self, ctl: &Ctl) -> Result<()> {
        let _turn = self.0.busy.lock().await;
        let shared = self.0.clone();
        self.0
            .exec
            .disk(ctl, move || {
                shared.tidy();
                match fs::remove_dir_all(shared.root.join("downloads")) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                    _ => Ok(()),
                }
            })
            .await
    }

    /// Folder of a part, laid out as the catalogue says, wherever it is.
    pub fn location(&self, id: &str) -> Option<PathBuf> {
        self.0.location(id)
    }
    /// Everything the extension host needs, or nothing.
    pub fn java(&self) -> Option<JavaParts> {
        let suwayomi = self.location("suwayomi")?;
        Some(JavaParts {
            home: self.location("java")?.join("jre"),
            compat_jar: suwayomi.join("compat.jar"),
            apksig_jar: suwayomi.join("apksig.jar"),
            shim: self.location("bridge")?.join("shim"),
        })
    }
    /// The libraries for the graphics card, or nothing if no build of ONNX Runtime is
    /// there.
    pub fn ort(&self) -> Option<OrtParts> {
        // Folder names carry versions, so they come from the catalogue.
        let folder = |id: &str, file: &str| -> Option<PathBuf> {
            let root = self.location(id)?;
            let part = self.0.catalogue.part(id)?;
            let path = part.proof().into_iter().find(|p| p.ends_with(file))?;
            let path = root.join(crate::unpack::safe(path).ok()?);
            Some(path.parent()?.to_owned())
        };
        let dll = |id: &str, file: &str| Some(folder(id, file)?.join(file));
        let [ort, rtx, cuda, cudnn, webgpu] = if cfg!(windows) {
            [
                "onnxruntime.dll",
                "onnxruntime_providers_nv_tensorrt_rtx.dll",
                "onnxruntime_providers_cuda.dll",
                "cudnn64_9.dll",
                "onnxruntime_providers_webgpu.dll",
            ]
        } else {
            [
                "libonnxruntime.so.1",
                "libonnxruntime_providers_nv_tensorrt_rtx.so",
                "libonnxruntime_providers_cuda.so",
                "libcudnn.so.9",
                "libonnxruntime_providers_webgpu.so",
            ]
        };
        let parts = OrtParts {
            // The Android build is the entire WebGPU part, not a plugin.
            ort_dll: dll("onnxruntime", ort).or_else(|| {
                let library = dll("webgpu", "libonnxruntime.so")?;
                let file = library.symlink_metadata().ok()?;
                (file.is_file() && file.len() > 0 && file.permissions().readonly())
                    .then_some(library)
            }),
            rtx_dir: folder("tensorrt-rtx", rtx),
            cuda_dir: folder("cuda", cuda),
            cudnn_dir: folder("cudnn", cudnn),
            directml: dll("directml", ort).zip(dll("directml", "DirectML.dll")),
            webgpu_dir: folder("webgpu", webgpu),
        };
        (parts.ort_dll.is_some() || parts.directml.is_some()).then_some(parts)
    }
    /// Folders to look for networks in, best first. The first one also takes the
    /// networks the reader adds.
    pub fn models(&self) -> Vec<PathBuf> {
        let mut folders = vec![self.0.models.clone()];
        for part in &self.0.catalogue.parts {
            if part.id.starts_with("models-")
                && let Some(folder) = self.location(&part.id)
            {
                let folder = folder.join("model");
                if !folders.contains(&folder) {
                    folders.push(folder);
                }
            }
        }
        folders
    }
}

fn current_bundle(part: &Part, folder: &Path) -> bool {
    part.id != "bridge"
        || document(&folder.join(BRIDGE_VERSION), 128)
            .is_ok_and(|version| version == part.version.as_bytes())
}

impl Shared {
    fn announce(&self, id: &str, phase: ComponentPhase) {
        self.exec.emit(Event::Component {
            id: id.to_owned(),
            phase,
        });
    }
    fn folder(&self, id: &str, version: &str) -> PathBuf {
        self.root.join(id).join(version)
    }
    fn active(&self, id: &str) -> Option<Active> {
        if !plain_name(id) {
            return None;
        }
        let home = self.root.join(id);
        if !directory(&home).ok()? {
            return None;
        }
        let raw = document(&home.join(ACTIVE), MAX_ACTIVE).ok()?;
        let active: Active = serde_json::from_slice(&raw).ok()?;
        let sound = plain_name(&active.version)
            && active
                .generation
                .as_deref()
                .is_none_or(|name| name.starts_with(STAGING) && plain_name(name))
            && self
                .folder(id, active.directory())
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir());
        sound.then_some(active)
    }
    fn complete(part: &Part, folder: &Path) -> bool {
        part.proof()
            .into_iter()
            .all(|p| crate::unpack::safe(p).is_ok_and(|p| folder.join(p).is_file()))
    }
    fn bundled(&self, part: &Part) -> Option<PathBuf> {
        if let Some(found) = self
            .bundled
            .iter()
            .find(|f| Self::complete(part, f))
            .cloned()
        {
            return Some(found);
        }
        // Version 0.2 unpacked the networks into the profile.
        let old = part.id.starts_with("models-")
            && part.files.iter().flat_map(|f| &f.take).all(|t| {
                let name = t.to.rsplit('/').next().unwrap_or_default();
                self.models.join(name).is_file()
            });
        old.then(|| self.models.parent().map(Path::to_owned))?
    }
    fn location(&self, id: &str) -> Option<PathBuf> {
        let part = self.catalogue.part(id)?;
        if let Some(forced) = &self.forced
            && Self::complete(part, forced)
        {
            return Some(forced.clone());
        }
        if let Some(active) = self.active(id) {
            if id == "bridge"
                && active.version != part.version
                && let Some(bundled) = self.bundled(part)
                && current_bundle(part, &bundled)
            {
                return Some(bundled);
            }
            let folder = self.folder(id, active.directory());
            // An older version still serves if it has the files this one looks for.
            if Self::complete(part, &folder) {
                return std::path::absolute(folder).ok();
            }
        }
        self.bundled(part)
    }

    fn recommended(&self, part: &Part, hardware: Option<&Hardware>) -> bool {
        match part.id.as_str() {
            "java" | "suwayomi" | "bridge" => true,
            // DirectML also hosts the NVIDIA providers and is the faster of the two
            // general ones, so CUDA and the second runtime are for special cases. Where
            // there is no DirectML, WebGPU runs on every card, and brings the runtime.
            "directml" | "webgpu" | "models-manga" | "models-illustration" => hardware.is_some(),
            "tensorrt-rtx" => hardware.is_some_and(|h| h.nvidia),
            _ => false,
        }
    }

    /// The parts to install for `id`, dependencies first.
    fn plan(&self, id: &str, order: &mut Vec<String>, depth: u32) -> Result<()> {
        ensure!(
            depth < 16,
            Invalid,
            "parts depend on each other in a circle"
        );
        let part = self
            .catalogue
            .part(id)
            .or_kind(ErrorKind::NotFound, format!("no part {id}"))?;
        for choice in &part.depends {
            let there = choice
                .iter()
                .any(|c| self.location(c).is_some() || order.contains(c));
            if !there && let Some(first) = choice.first() {
                self.plan(first, order, depth + 1)?;
            }
        }
        if !order.iter().any(|o| o == id) {
            order.push(id.to_owned());
        }
        Ok(())
    }

    fn free(&self) -> Result<u64> {
        // The folder may not exist yet; its closest parent is on the same disk.
        let folder = self
            .root
            .ancestors()
            .find(|p| p.is_dir())
            .or_kind(ErrorKind::Storage, "the disk of the profile is gone")?;
        Ok(fs4::available_space(folder)?)
    }

    /// Publish the new directory by replacing the receipt, never the active directory.
    fn activate(
        &self,
        part: &Part,
        archives: &[(PathBuf, crate::Archive, Vec<Take>)],
        size: u64,
        ctl: &Ctl,
    ) -> Result<()> {
        let home = self.root.join(&part.id);
        if !directory(&home)? {
            fs::create_dir_all(&home)?;
        }
        let staging = tempfile::Builder::new().prefix(STAGING).tempdir_in(&home)?;
        let mut files = Vec::new();
        // Catalogue sizes are exact today; leave room for rounding, not for surprises.
        let mut left = size + size / 8 + (1 << 20);
        for (archive, format, takes) in archives {
            let all;
            let takes = if takes.is_empty() {
                all = whole(archive)?;
                &all
            } else {
                takes
            };
            let written = unpack(archive, *format, takes, staging.path(), left, ctl)?;
            left -= written.iter().map(|w| w.size).sum::<u64>();
            files.extend(written);
        }
        if !Self::complete(part, staging.path()) {
            bail!(Corrupt, "the package of {} is incomplete", part.id);
        }
        ctl.check()?;
        let replaced = self.active(&part.id);
        let target = home.join(&part.version);
        // Keep the new directory under its unique name if the usual one is live
        // or still contains old files. Only an empty abandoned directory may go.
        let repair = directory(&target)?
            && (replaced
                .as_ref()
                .is_some_and(|a| a.directory() == part.version)
                || fs::remove_dir(&target).is_err());
        let active = Active {
            version: part.version.clone(),
            generation: repair.then(|| {
                staging
                    .path()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            }),
            installed: Timestamp::now(),
            files,
        };
        let mut temp = tempfile::NamedTempFile::new_in(&home)?;
        serde_json::to_writer(&mut temp, &active)?;
        ensure!(
            temp.as_file().metadata()?.len() <= MAX_ACTIVE as u64,
            Corrupt,
            "too many installed files"
        );
        temp.as_file().sync_all()?;
        if !repair {
            fs::rename(staging.path(), &target)?;
        }
        if let Err(e) = temp.persist(home.join(ACTIVE)) {
            if !repair {
                discard(&target);
            }
            return Err(e.error.into());
        }
        let _ = staging.keep();
        if let Some(old) = replaced {
            discard(&home.join(old.directory()));
        }
        Ok(())
    }

    /// Remove unfinished and replaced folders. What is in use stays for the next time,
    /// and so does what is only minutes old: another window may be working on it.
    fn tidy(&self) {
        for part in &self.catalogue.parts {
            let home = self.root.join(&part.id);
            if !matches!(directory(&home), Ok(true)) {
                continue;
            }
            let current = self.active(&part.id);
            for entry in fs::read_dir(&home).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let settled = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > SETTLED));
                if settled
                    && entry.path().is_dir()
                    && name.to_str() != current.as_ref().map(Active::directory)
                {
                    discard(&entry.path());
                }
            }
        }
    }
}
/// Partial and complete files count against free space already. A local package
/// needs room only for its installed files.
fn check_space(
    free: u64,
    installed: u64,
    downloads: &Path,
    files: &[(sumiya_core::ContentHash, u64)],
) -> Result<()> {
    let mut needed = installed.saturating_add(SPARE);
    for &(digest, size) in files {
        let path = downloads.join(digest.to_string());
        let present = |path: &Path| {
            path.symlink_metadata()
                .ok()
                .filter(|m| m.is_file())
                .map_or(0, |m| m.len())
        };
        let have = if present(&path) == size {
            size
        } else {
            present(&path.with_extension("part")).min(size)
        };
        needed = needed.saturating_add(size - have);
    }
    if free < needed {
        return Err(Error::new(
            ErrorKind::Storage,
            format!("{needed} bytes needed, {free} free"),
        )
        .key("error-disk-space")
        .arg("needed", needed)
        .arg("free", free));
    }
    Ok(())
}

fn discard(folder: &Path) {
    if let Err(e) = fs::remove_dir_all(folder) {
        tracing::debug!(path = %folder.display(), "still in use: {e}");
    }
}

/// Everything in one of our own packages, under its own name.
fn whole(archive: &Path) -> Result<Vec<Take>> {
    let zip = zip::ZipArchive::new(std::io::BufReader::new(fs::File::open(archive)?))
        .or_kind(ErrorKind::Corrupt, "opening the package")?;
    let mut takes = Vec::new();
    for name in zip.file_names() {
        let name = name
            .or_kind(ErrorKind::Corrupt, "name in the package")?
            .into_owned();
        if !name.ends_with('/') {
            takes.push(Take {
                from: name.clone(),
                to: name,
                sha256: None,
            });
        }
    }
    Ok(takes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::ContentHash;

    #[test]
    fn an_old_bundled_bridge_can_be_updated_and_a_new_one_beats_an_old_install() {
        let tmp = tempfile::tempdir().unwrap();
        let bundled = tmp.path().join("runtime");
        let paths = Paths::single(tmp.path());
        let installed = paths.components().join("bridge");
        let mut parts = Components::with(
            Exec::new(Default::default()).unwrap(),
            &paths,
            vec![bundled.clone()],
            Trust::default(),
            Catalogue::parse_for(include_str!("../catalogue.json"), "win-x64").unwrap(),
            Fetcher::new().unwrap(),
        )
        .unwrap();
        Arc::get_mut(&mut parts.0).unwrap().forced = None;
        let part = parts.catalogue().part("bridge").unwrap();
        let status = || {
            parts
                .status()
                .into_iter()
                .find(|s| s.id == "bridge")
                .unwrap()
                .state
        };
        for folder in [&bundled, &installed.join("0.3.0")] {
            for file in part.proof() {
                let path = folder.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, "class").unwrap();
            }
        }
        assert_eq!(status(), PartState::Outdated);
        assert_eq!(parts.location("bridge"), Some(bundled.clone()));
        fs::write(bundled.join(BRIDGE_VERSION), "0.3.0").unwrap();
        assert_eq!(status(), PartState::Outdated);
        fs::write(
            installed.join(ACTIVE),
            r#"{"version":"0.3.0","installed":1,"files":[]}"#,
        )
        .unwrap();
        assert_eq!(parts.location("bridge"), Some(installed.join("0.3.0")));
        fs::write(bundled.join(BRIDGE_VERSION), &part.version).unwrap();
        assert_eq!(status(), PartState::Bundled);
        assert_eq!(parts.location("bridge"), Some(bundled));
    }

    #[test]
    fn resuming_needs_room_only_for_the_remaining_bytes_and_the_installation() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path();
        let files = [(ContentHash::of(b"a"), 100), (ContentHash::of(b"b"), 20)];
        fs::write(
            folder.join(files[0].0.to_string()).with_extension("part"),
            [1; 90],
        )
        .unwrap();
        fs::write(folder.join(files[1].0.to_string()), [2; 20]).unwrap();
        let room = SPARE + 150 + 10;
        check_space(room, 150, folder, &files).unwrap();
        assert_eq!(
            check_space(room - 1, 150, folder, &files)
                .unwrap_err()
                .message_key(),
            "error-disk-space"
        );
    }
}
