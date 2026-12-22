//! New versions of the application: a signed list of files, only the changed ones
//! downloaded, swapped in at the next start, the old ones kept to go back to.
//!
//! Windows allows renaming a program that runs, but not replacing it. So nothing is
//! ever overwritten: the old file moves away, the new one takes its name.
//!
//! Every system has a manifest of its own, so that none is offered the programs of another.
use crate::{
    catalogue::PLATFORM,
    fetch::Fetcher,
    packages::files_below,
    signed::{PublicKey, SecretKey},
    unpack::{digest_file, runnable, safe},
};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind as Io,
    path::{Path, PathBuf},
};
use sumiya_core::{
    ContentHash, Context, Ctl, Error, ErrorKind, Priority, Result, Timestamp, ensure,
};
use sumiya_exec::Exec;

/// Windows was the only one when this was the name of it.
const fn manifest_of(platform: &str) -> &'static str {
    match platform.as_bytes() {
        b"linux-x64" => "update-linux-x64.json",
        b"linux-aarch64" => "update-linux-aarch64.json",
        _ => "update.json",
    }
}
const MANIFEST: &str = manifest_of(PLATFORM);
const MAX_MANIFEST: usize = 8 << 20;
/// Lives in the application's own folder: renames only work on one disk.
const FOLDER: &str = ".update";
const STATE: &str = "state.json";
/// Starts a new version gets to prove itself.
const TRIES: u32 = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub format: u32,
    pub version: Version,
    pub published: Timestamp,
    /// Page with the release notes.
    #[serde(default)]
    pub notes: Option<String>,
    /// Every file of the application.
    pub files: Vec<UpdateFile>,
    /// Files of earlier versions that are no longer part of it.
    #[serde(default)]
    pub remove: Vec<String>,
}
/// Published beside the manifest, under its SHA-256: places such as the releases of
/// GitHub have no folders.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateFile {
    pub path: String,
    pub size: u64,
    pub sha256: ContentHash,
    /// A program, where files have to say so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub program: bool,
}
impl UpdateManifest {
    fn parse(raw: &[u8]) -> Result<Self> {
        let manifest: Self = serde_json::from_slice(raw)?;
        ensure!(
            manifest.format == 1,
            Unsupported,
            "update format {}",
            manifest.format
        );
        ensure!(
            !manifest.files.is_empty(),
            Corrupt,
            "an update without files"
        );
        let names = manifest.files.iter().map(|f| &f.path);
        for name in names.chain(&manifest.remove) {
            let path = safe(name)?;
            ensure!(
                !path.starts_with(FOLDER),
                Integrity,
                "{name} is not part of the application"
            );
        }
        Ok(manifest)
    }
}

/// The application on this computer.
#[derive(Clone, Debug)]
pub struct Installation {
    /// Folder of the executable.
    pub folder: PathBuf,
    pub version: Version,
}

/// An update that can be downloaded.
#[derive(Clone, Debug)]
pub struct Available {
    pub manifest: UpdateManifest,
    /// Files that differ from the installed ones.
    pub changed: Vec<UpdateFile>,
    /// Bytes to download.
    pub size: u64,
    raw: Vec<u8>,
    signature: String,
    feed: String,
}

/// What happened to the files at this start. The program has to start again to run
/// from the new ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub from: String,
    pub to: String,
    /// The new version never started properly, so the old one is back.
    pub gave_up: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct State {
    from: String,
    to: String,
    step: Step,
    /// Files to exchange, in order.
    files: Vec<Exchange>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Step {
    /// Interrupted if found at a start: go back.
    Swapping,
    /// Done, but the new version has not said that it works.
    Trying(u32),
    Confirmed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Exchange {
    path: String,
    /// The old version had this file.
    old: bool,
}

impl Installation {
    /// Ask the feed for a newer version. Without a feed nothing is contacted. Versions
    /// that are not newer, or were given up before, are no update.
    pub async fn check(
        &self,
        feed: &str,
        key: Option<&PublicKey>,
        exec: &Exec,
        fetcher: &Fetcher,
        ctl: &Ctl,
    ) -> Result<Option<Available>> {
        let feed = feed.trim().trim_end_matches('/').to_owned();
        if feed.is_empty() {
            return Ok(None);
        }
        let key = key.ok_or_else(|| {
            Error::new(
                ErrorKind::Integrity,
                "this build has no key to check updates with",
            )
            .key("error-update-unsigned")
        })?;
        let raw = fetcher
            .document(&format!("{feed}/{MANIFEST}"), MAX_MANIFEST, ctl)
            .await?;
        let signature = fetcher
            .document(&format!("{feed}/{MANIFEST}.sig"), 1024, ctl)
            .await?;
        let signature = String::from_utf8_lossy(&signature).into_owned();
        key.verify(&raw, &signature)?;
        let manifest = UpdateManifest::parse(&raw)?;
        if manifest.version <= self.version {
            return Ok(None);
        }
        let (folder, inner) = (self.folder.clone(), ctl.clone());
        exec.disk(ctl, move || {
            let skipped = fs::read_to_string(folder.join(FOLDER).join("skip")).unwrap_or_default();
            if skipped.trim() == manifest.version.to_string() {
                return Ok(None);
            }
            let mut changed = Vec::new();
            for file in &manifest.files {
                if !same(&folder.join(safe(&file.path)?), file, &inner)? {
                    changed.push(file.clone());
                }
            }
            Ok(Some(Available {
                size: changed.iter().map(|f| f.size).sum(),
                changed,
                manifest,
                raw,
                signature,
                feed,
            }))
        })
        .await
    }

    /// Download the changed files and prepare the swap. `progress` receives bytes done
    /// and bytes in all.
    pub async fn download(
        &self,
        update: &Available,
        exec: &Exec,
        fetcher: &Fetcher,
        ctl: &Ctl,
        progress: impl Fn(u64, u64),
    ) -> Result<()> {
        let root = self.folder.join(FOLDER);
        let store = root.join("files");
        let create = store.clone();
        exec.disk(ctl, move || {
            fs::create_dir_all(create).map_err(|e| {
                Error::from(e)
                    .key("error-update-folder")
                    .context("the folder of the application")
            })
        })
        .await?;
        let mut before = 0;
        for file in &update.changed {
            let url = format!("{}/{}", update.feed, file.sha256);
            fetcher
                .file(exec, &url, file.sha256, file.size, &store, ctl, |bytes| {
                    progress(before + bytes, update.size);
                })
                .await
                .map_err(|e| e.context(file.path.clone()))?;
            before += file.size;
        }
        let (raw, signature) = (update.raw.clone(), update.signature.clone());
        exec.disk(ctl, move || {
            write(&root.join(format!("{MANIFEST}.sig")), signature.as_bytes())?;
            // Written last: its presence says that everything is there.
            write(&root.join(MANIFEST), &raw)
        })
        .await
    }
}

fn same(path: &Path, file: &UpdateFile, ctl: &Ctl) -> Result<bool> {
    match path.metadata() {
        Ok(meta) if meta.is_file() && meta.len() == file.size => {
            Ok(digest_file(path, ctl)?.0 == file.sha256)
        }
        _ => Ok(false),
    }
}
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let folder = path
        .parent()
        .or_kind(ErrorKind::Internal, "file without a folder")?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    std::io::Write::write_all(&mut temp, bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
/// Move a file, making the folder it goes to.
fn shift(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    ensure!(!to.exists(), Conflict, "{} is in the way", to.display());
    fs::rename(from, to).map_err(|e| Error::from(e).context(format!("moving {}", from.display())))
}
fn clear(folder: &Path) -> Result<()> {
    match fs::remove_dir_all(folder) {
        Err(e) if e.kind() != Io::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

struct Swap {
    folder: PathBuf,
    root: PathBuf,
}
impl Swap {
    fn new(folder: &Path) -> Self {
        Self {
            folder: folder.to_owned(),
            root: folder.join(FOLDER),
        }
    }
    fn state(&self) -> Option<State> {
        serde_json::from_slice(&fs::read(self.root.join(STATE)).ok()?).ok()
    }
    fn save(&self, state: &State) -> Result<()> {
        write(&self.root.join(STATE), &serde_json::to_vec_pretty(state)?)
    }
    /// Put the old files back. Works from any point an exchange stopped at, and can be
    /// repeated if it is interrupted itself.
    fn undo(&self, state: &State) -> Result<()> {
        let undone = self.root.join("undone");
        clear(&undone)?;
        for file in state.files.iter().rev() {
            let path = safe(&file.path)?;
            let current = self.folder.join(&path);
            let old = self.root.join("previous").join(&path);
            // An old file that never moved is still in place, and must stay there.
            if file.old && !old.exists() {
                continue;
            }
            if current.exists() {
                shift(&current, &undone.join(&path))?;
            }
            if file.old {
                shift(&old, &current)?;
            }
        }
        Ok(())
    }
    /// Return to the old version and do not offer the new one again.
    fn go_back(&self, state: &State) -> Result<Applied> {
        self.undo(state)?;
        write(&self.root.join("skip"), state.to.as_bytes())?;
        fs::remove_file(self.root.join(STATE))?;
        Ok(Applied {
            from: state.to.clone(),
            to: state.from.clone(),
            gave_up: false,
        })
    }
    fn forget_pending(&self) {
        for name in [MANIFEST.to_owned(), format!("{MANIFEST}.sig")] {
            let _ = fs::remove_file(self.root.join(name));
        }
        let _ = fs::remove_dir_all(self.root.join("files"));
    }
}

/// Exchange the files if an update waits, undo one that stopped half way, give up one
/// that never works. Call first thing at the start, before anything else is loaded.
/// If it returns something, start the program again and leave.
pub fn swap_pending(
    installation: &Installation,
    key: Option<&PublicKey>,
) -> Result<Option<Applied>> {
    let swap = Swap::new(&installation.folder);
    if !swap.root.is_dir() {
        return Ok(None);
    }
    if let Some(mut state) = swap.state() {
        match state.step {
            Step::Swapping => {
                tracing::warn!(to = state.to, "an update was interrupted, going back");
                swap.undo(&state)?;
                fs::remove_file(swap.root.join(STATE))?;
            }
            Step::Trying(n) if n + 1 >= TRIES => {
                let back = swap.go_back(&state)?;
                return Ok(Some(Applied {
                    gave_up: true,
                    ..back
                }));
            }
            Step::Trying(n) => {
                state.step = Step::Trying(n + 1);
                swap.save(&state)?;
            }
            Step::Confirmed => {}
        }
    }
    let Ok(raw) = fs::read(swap.root.join(MANIFEST)) else {
        return Ok(None);
    };
    let outcome = exchange(&swap, installation, key, &raw);
    if outcome.is_err() {
        // A broken download must not fail again at every start.
        swap.forget_pending();
    }
    outcome
}

fn exchange(
    swap: &Swap,
    installation: &Installation,
    key: Option<&PublicKey>,
    raw: &[u8],
) -> Result<Option<Applied>> {
    // The folder may be writable by others, so nothing in it is trusted blindly.
    let signature = fs::read_to_string(swap.root.join(format!("{MANIFEST}.sig")))?;
    key.or_kind(ErrorKind::Integrity, "no key to check updates with")?
        .verify(raw, &signature)?;
    let manifest = UpdateManifest::parse(raw)?;
    if manifest.version <= installation.version {
        swap.forget_pending();
        return Ok(None);
    }
    let ctl = Ctl::new(Priority::Visible);
    let mut files = Vec::new();
    for file in &manifest.files {
        let path = safe(&file.path)?;
        if same(&swap.folder.join(&path), file, &ctl)? {
            continue;
        }
        let staged = swap.root.join("files").join(file.sha256.to_string());
        ensure!(
            same(&staged, file, &ctl)?,
            Integrity,
            "{} was not downloaded completely",
            file.path
        );
        if file.program {
            runnable(&staged)?;
        }
        files.push((path, Some(staged), file.path.clone()));
    }
    for name in &manifest.remove {
        let path = safe(name)?;
        if swap.folder.join(&path).is_file() {
            files.push((path, None, name.clone()));
        }
    }
    // Programs last: as long as they are untouched, the old version still starts.
    let program = |name: &str| {
        let listed = manifest.files.iter().any(|f| f.program && f.path == name);
        listed || name.to_ascii_lowercase().ends_with(".exe")
    };
    files.sort_by_key(|(_, _, name)| program(name));
    clear(&swap.root.join("previous"))?;
    let mut state = State {
        from: installation.version.to_string(),
        to: manifest.version.to_string(),
        step: Step::Swapping,
        files: files
            .iter()
            .map(|(path, _, name)| Exchange {
                path: name.clone(),
                old: swap.folder.join(path).exists(),
            })
            .collect(),
    };
    swap.save(&state)?;
    let work = || -> Result<()> {
        for (i, (path, staged, _)) in files.iter().enumerate() {
            let current = swap.folder.join(path);
            // Equal files are downloaded once: all but the last one get a copy. Made
            // before the old file moves, to keep the gap without a file short.
            let source = match staged {
                Some(s) if files[i + 1..].iter().any(|(_, o, _)| o.as_ref() == Some(s)) => {
                    let copy = swap.root.join("copy");
                    fs::copy(s, &copy)?;
                    Some(copy)
                }
                other => other.clone(),
            };
            if current.exists() {
                shift(&current, &swap.root.join("previous").join(path))?;
            }
            if let Some(source) = source {
                shift(&source, &current)?;
            }
        }
        Ok(())
    };
    if let Err(e) = work() {
        swap.undo(&state)?;
        fs::remove_file(swap.root.join(STATE))?;
        return Err(e.key("error-update-swap"));
    }
    state.step = Step::Trying(0);
    swap.save(&state)?;
    swap.forget_pending();
    Ok(Some(Applied {
        from: state.from,
        to: state.to,
        gave_up: false,
    }))
}

/// The new version works: call once the window is up. The previous one is kept.
pub fn confirm(folder: &Path) -> Result<()> {
    let swap = Swap::new(folder);
    if let Some(mut state) = swap.state()
        && matches!(state.step, Step::Trying(_))
    {
        state.step = Step::Confirmed;
        swap.save(&state)?;
    }
    Ok(())
}
/// Return to the version before the last update, if it is still there. The program has
/// to start again afterwards.
pub fn rollback(folder: &Path) -> Result<Applied> {
    let swap = Swap::new(folder);
    let state = swap
        .state()
        .filter(|s| s.step != Step::Swapping && swap.root.join("previous").is_dir())
        .or_kind(ErrorKind::NotFound, "there is no previous version")
        .map_err(|e| e.key("error-no-previous-version"))?;
    swap.go_back(&state)
}

fn is_program(path: &Path) -> Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Ok(fs::metadata(path)?.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(false)
    }
}

/// Release side: publish a folder as a version. `out` receives the signed manifest and
/// the files, named after their digests, ready to be uploaded as they are.
pub fn pack_update(
    platform: &str,
    folder: &Path,
    version: Version,
    notes: Option<String>,
    earlier: Option<&UpdateManifest>,
    out: &Path,
    key: &SecretKey,
) -> Result<UpdateManifest> {
    let store = out.to_owned();
    fs::create_dir_all(&store)?;
    let ctl = Ctl::new(Priority::Background);
    let mut files = Vec::new();
    for (path, _) in files_below(folder)? {
        let source = folder.join(&path);
        let (sha256, size) = digest_file(&source, &ctl)?;
        let target = store.join(sha256.to_string());
        if !target.is_file() {
            let temp = tempfile::NamedTempFile::new_in(&store)?;
            fs::copy(&source, temp.path())?;
            temp.persist(&target).map_err(|e| e.error)?;
        }
        files.push(UpdateFile {
            program: is_program(&source)?,
            path,
            size,
            sha256,
        });
    }
    let remove = earlier
        .map(|e| {
            e.files
                .iter()
                .map(|f| &f.path)
                .chain(&e.remove)
                .filter(|p| !files.iter().any(|f| f.path.eq_ignore_ascii_case(p)))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let manifest = UpdateManifest {
        format: 1,
        version,
        published: Timestamp::now(),
        notes,
        files,
        remove,
    };
    let raw = serde_json::to_vec_pretty(&manifest)?;
    UpdateManifest::parse(&raw)?;
    let name = manifest_of(platform);
    write(&out.join(format!("{name}.sig")), key.sign(&raw).as_bytes())?;
    write(&out.join(name), &raw)?;
    Ok(manifest)
}
