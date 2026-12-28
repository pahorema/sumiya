//! New versions of the application: a signed list of files, the changed ones taken out of
//! the archive everybody downloads, swapped in at the next start, the old ones kept to go
//! back to.
//!
//! Windows allows renaming a program that runs, but not replacing it. So nothing is
//! ever overwritten: the old file moves away, the new one takes its name.
//!
//! Android replaces an application itself: there the only file is its package, and the
//! system is asked to install it.
//!
//! A version has one list, with a part for each system.
use crate::{
    catalogue::{Archive, PLATFORM, Take},
    fetch::Fetcher,
    packages::files_below,
    signed::{PublicKey, SecretKey},
    unpack::{digest_file, directory, document, plain_name, regular, runnable, safe, unpack},
};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::ErrorKind as Io,
    path::{Path, PathBuf},
};
use sumiya_core::{
    ContentHash, Context, Ctl, Error, ErrorKind, Priority, Result, Timestamp, ensure,
};
use sumiya_exec::Exec;

const MANIFEST: &str = "update.json";
const MAX_MANIFEST: usize = 8 << 20;
/// 1 had a list for each system, and every file published by itself.
const FORMAT: u32 = 2;
/// The folder everything is in, in an archive.
const TOP: &str = "Sumiya/";
/// Lives in the application's own folder: renames only work on one disk.
const FOLDER: &str = ".update";
const STATE: &str = "state.json";
const MAX_STATE: usize = 32 << 20;
/// A new version gets two starts to prove itself. The third goes back to the old one.
const TRIES: u32 = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub format: u32,
    pub version: Version,
    pub published: Timestamp,
    /// Page with the release notes.
    #[serde(default)]
    pub notes: Option<String>,
    /// By platform, as [`PLATFORM`] calls them.
    pub systems: BTreeMap<String, UpdateSystem>,
}
/// The application on one system.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdateSystem {
    pub archive: UpdateArchive,
    /// Every file of the application.
    pub files: Vec<UpdateFile>,
    /// Files of earlier versions that are no longer part of it.
    #[serde(default)]
    pub remove: Vec<String>,
}
/// Where the files are: the archive for new readers, published beside the list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdateArchive {
    pub name: String,
    pub format: Archive,
    pub size: u64,
    pub sha256: ContentHash,
}
impl UpdateArchive {
    pub fn new(name: &str, size: u64, sha256: ContentHash) -> Self {
        let format = if name.ends_with(".zip") {
            Archive::Zip
        } else if name.ends_with(".tar.gz") {
            Archive::Tgz
        } else {
            Archive::Plain
        };
        Self {
            name: name.to_owned(),
            format,
            size,
            sha256,
        }
    }
}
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
    /// A published list and the signature beside it.
    pub fn published(path: &Path, key: &PublicKey) -> Result<Self> {
        let raw = document(path, MAX_MANIFEST)?;
        let signature = document(&path.with_added_extension("sig"), 1024)?;
        key.verify(&raw, &String::from_utf8_lossy(&signature))?;
        Self::parse(&raw)
    }

    fn parse(raw: &[u8]) -> Result<Self> {
        let manifest: Self = serde_json::from_slice(raw)?;
        ensure!(
            manifest.format == FORMAT,
            Unsupported,
            "update format {}",
            manifest.format
        );
        for (platform, system) in &manifest.systems {
            ensure!(!system.files.is_empty(), Corrupt, "an update without files");
            ensure!(
                plain_name(&system.archive.name),
                Integrity,
                "refused archive {:?}",
                system.archive.name
            );
            let names = system.files.iter().map(|f| &f.path);
            let mut seen = HashSet::new();
            for name in names.chain(&system.remove) {
                Self::file_path(name)?;
                let name = if platform.starts_with("win") {
                    name.to_lowercase()
                } else {
                    name.clone()
                };
                ensure!(seen.insert(name), Integrity, "a file is listed twice");
            }
        }
        Ok(manifest)
    }
    /// The part for this system.
    fn here(&self) -> Result<&UpdateSystem> {
        self.systems.get(PLATFORM).or_kind(
            ErrorKind::NotFound,
            format!("no {} for {PLATFORM}", self.version),
        )
    }

    /// The same names are safe in a release archive and in a signed update.
    pub fn file_path(name: &str) -> Result<PathBuf> {
        let path = safe(name)?;
        ensure!(
            !name.ends_with('/')
                && !name
                    .split('/')
                    .next()
                    .is_some_and(|p| p.eq_ignore_ascii_case(FOLDER)),
            Integrity,
            "{name} is not part of the application"
        );
        Ok(path)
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
    archive: UpdateArchive,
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
    /// Alternate backup folders so a failed update cannot destroy the last rollback.
    #[serde(default)]
    alternate: bool,
    /// Only present while the next swap is in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<Box<State>>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Step {
    /// Interrupted if found at a start: go back.
    Swapping,
    /// Done, but the new version has not said that it works.
    Trying(u32),
    Confirmed,
    RollingBack,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Exchange {
    path: String,
    /// The old version had this file.
    old: bool,
    /// Older installations recorded only whether there was a file.
    #[serde(default)]
    digest: Option<ContentHash>,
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
            let skipped =
                document(&folder.join(FOLDER).join("skip"), MAX_MANIFEST).unwrap_or_default();
            if skipped.trim_ascii() == manifest.version.to_string().as_bytes() {
                return Ok(None);
            }
            let system = manifest.here()?;
            let mut changed = Vec::new();
            for file in &system.files {
                if !same(&folder, &safe(&file.path)?, file, &inner)? {
                    changed.push(file.clone());
                }
            }
            let archive = system.archive.clone();
            Ok(Some(Available {
                size: archive.size,
                changed,
                manifest,
                raw,
                signature,
                archive,
                feed,
            }))
        })
        .await
    }

    /// Download the archive, take the changed files out of it and prepare the swap.
    /// `progress` receives bytes done and bytes in all.
    pub async fn download(
        &self,
        update: &Available,
        exec: &Exec,
        fetcher: &Fetcher,
        ctl: &Ctl,
        progress: impl Fn(u64, u64),
    ) -> Result<()> {
        let swap = Swap::new(&self.folder);
        let arrivals = swap.root.join("archive");
        let create = arrivals.clone();
        exec.disk(ctl, move || {
            directory(create.parent().unwrap())?;
            directory(&create)?;
            fs::create_dir_all(create).map_err(|e| {
                Error::from(e)
                    .key("error-update-folder")
                    .context("the folder of the application")
            })
        })
        .await?;
        let Available {
            archive: UpdateArchive {
                name, size, sha256, ..
            },
            feed,
            ..
        } = update;
        let url = format!("{feed}/{name}");
        let archive = fetcher
            .file(exec, &url, *sha256, *size, &arrivals, ctl, |bytes| {
                progress(bytes, *size);
            })
            .await
            .map_err(|e| e.context(name.clone()))?;
        let (update, inner) = (update.clone(), ctl.clone());
        exec.disk(ctl, move || {
            // What waited from another time does not mix with this.
            swap.forget_pending();
            let store = swap.root.join("files");
            fs::create_dir(&store)?;
            if update.archive.format == Archive::Plain {
                fs::rename(&archive, store.join(update.archive.sha256.to_string()))?;
            } else {
                let mut seen = HashSet::new();
                let mut takes = Vec::new();
                let mut limit = 0u64;
                for file in update.changed.iter().filter(|f| seen.insert(f.sha256)) {
                    limit = limit.saturating_add(file.size);
                    takes.push(Take {
                        from: format!("{TOP}{}", file.path),
                        to: file.sha256.to_string(),
                        sha256: Some(file.sha256),
                    });
                }
                let format = update.archive.format;
                unpack(&archive, format, &takes, &store, limit, &inner)?;
            }
            clear(&arrivals)?;
            let signature = swap.root.join(format!("{MANIFEST}.sig"));
            write(&signature, update.signature.as_bytes())?;
            // Written last: its presence says that everything is there.
            write(&swap.root.join(MANIFEST), &update.raw)
        })
        .await
    }

    /// Where the system installs programs: the package that was downloaded, checked again.
    pub fn package(&self, key: Option<&PublicKey>) -> Result<PathBuf> {
        let swap = Swap::new(&self.folder);
        directory(&swap.root)?;
        let raw = document(&swap.root.join(MANIFEST), MAX_MANIFEST)?;
        let manifest = swap.trusted(key, &raw)?;
        ensure!(
            manifest.version > self.version,
            Conflict,
            "{} is not newer",
            manifest.version
        );
        let [file] = manifest.here()?.files.as_slice() else {
            return Err(Error::new(ErrorKind::Corrupt, "more than a package"));
        };
        let store = swap.root.join("files");
        directory(&store)?;
        let staged = PathBuf::from(file.sha256.to_string());
        ensure!(
            same(&store, &staged, file, &Ctl::new(Priority::Visible))?,
            Integrity,
            "{} was not downloaded completely",
            file.path
        );
        Ok(store.join(staged))
    }
    /// Drop the package this version came from, or one it has overtaken.
    pub fn tidy(&self) -> Result<()> {
        let root = self.folder.join(FOLDER);
        if !directory(&root)? {
            return Ok(());
        }
        match document(&root.join(MANIFEST), MAX_MANIFEST) {
            Ok(raw) if UpdateManifest::parse(&raw)?.version <= self.version => clear(&root),
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

fn same(root: &Path, path: &Path, file: &UpdateFile, ctl: &Ctl) -> Result<bool> {
    Ok(regular(root, path)?.is_some_and(|m| m.len() == file.size)
        && digest_file(&root.join(path), ctl)? == (file.sha256, file.size))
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

/// On Unix, keep a link to the old executable and replace its name atomically.
/// A stop between two renames must not leave the reader without a way to start.
fn replace(current: &Path, backup: &Path, had: bool, source: Option<&Path>) -> Result<()> {
    #[cfg(unix)]
    if had && let Some(source) = source {
        let parent = backup.parent().unwrap();
        fs::create_dir_all(parent)?;
        if fs::hard_link(current, backup).is_err() {
            // Portable copies can live on a filesystem without hard links.
            let temp = tempfile::NamedTempFile::new_in(parent)?;
            fs::copy(current, temp.path())?;
            temp.as_file().sync_all()?;
            temp.persist_noclobber(backup).map_err(|e| e.error)?;
        }
        fs::rename(source, current)?;
        return Ok(());
    }
    if had {
        shift(current, backup)?;
    }
    if let Some(source) = source {
        shift(source, current)?;
    }
    Ok(())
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
    /// The folder may be writable by others, so nothing in it is trusted blindly.
    fn trusted(&self, key: Option<&PublicKey>, raw: &[u8]) -> Result<UpdateManifest> {
        let signature = document(&self.root.join(format!("{MANIFEST}.sig")), 1024)?;
        key.or_kind(ErrorKind::Integrity, "no key to check updates with")?
            .verify(raw, &String::from_utf8_lossy(&signature))?;
        UpdateManifest::parse(raw)
    }
    fn state(&self) -> Option<State> {
        serde_json::from_slice(&document(&self.root.join(STATE), MAX_STATE).ok()?).ok()
    }
    fn save(&self, state: &State) -> Result<()> {
        let raw = serde_json::to_vec_pretty(state)?;
        ensure!(raw.len() <= MAX_STATE, Corrupt, "update receipt too large");
        write(&self.root.join(STATE), &raw)
    }
    fn backup(&self, state: &State) -> PathBuf {
        self.root.join(if state.alternate {
            "alternate"
        } else {
            "previous"
        })
    }
    /// Check the entire receipt before moving anything. A missing backup is only
    /// normal in an interrupted transaction, where the old file is still in place.
    fn inspect(&self, state: &State) -> Result<()> {
        let backup = self.backup(state);
        directory(&backup)?;
        let interrupted = matches!(state.step, Step::Swapping | Step::RollingBack);
        let ctl = Ctl::new(Priority::Visible);
        for file in &state.files {
            let path = UpdateManifest::file_path(&file.path)?;
            let current = regular(&self.folder, &path)?.is_some();
            if file.old {
                let saved = regular(&backup, &path)?.is_some();
                ensure!(
                    saved || (interrupted && current),
                    Integrity,
                    "no backup of {}",
                    file.path
                );
                if let Some(digest) = file.digest {
                    let root = if saved { &backup } else { &self.folder };
                    ensure!(
                        digest_file(&root.join(&path), &ctl)?.0 == digest,
                        Integrity,
                        "damaged backup of {}",
                        file.path
                    );
                }
            }
        }
        Ok(())
    }
    /// Put the old files back. Works from any point an exchange stopped at, and can be
    /// repeated if it is interrupted itself.
    fn undo(&self, state: &State) -> Result<()> {
        let undone = self.root.join("undone");
        clear(&undone)?;
        let backup = self.backup(state);
        for file in state.files.iter().rev() {
            let path = UpdateManifest::file_path(&file.path)?;
            let current = self.folder.join(&path);
            let old = backup.join(&path);
            // An old file that never moved is still in place, and must stay there.
            if file.old && !old.try_exists()? {
                continue;
            }
            if current.try_exists()? {
                #[cfg(unix)]
                if file.old {
                    fs::rename(&old, &current)?;
                    continue;
                }
                shift(&current, &undone.join(&path))?;
            }
            if file.old {
                shift(&old, &current)?;
            }
        }
        Ok(())
    }
    fn abort(&self, state: &State) -> Result<()> {
        self.undo(state)?;
        self.forget_pending();
        if let Some(before) = &state.before {
            self.save(before)?;
        } else {
            fs::remove_file(self.root.join(STATE))?;
        }
        Ok(())
    }
    fn previous(&self, state: &State) -> Result<Installation> {
        Ok(Installation {
            folder: self.folder.clone(),
            version: state
                .from
                .parse()
                .or_kind(ErrorKind::Corrupt, "previous version")?,
        })
    }

    /// Return to the old version and do not offer the new one again.
    fn go_back(&self, state: &mut State) -> Result<Applied> {
        self.inspect(state)?;
        if state.step != Step::RollingBack {
            state.step = Step::RollingBack;
            self.save(state)?;
        }
        self.undo(state)?;
        self.forget_pending();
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
/// If it returns something, start the program again and leave. Report failures
/// that leave a usable installation; propagate errors during recovery.
pub fn swap_pending(
    installation: &Installation,
    key: Option<&PublicKey>,
    can_return: impl FnOnce(&Installation) -> Result<()>,
    report: impl FnOnce(&Error),
) -> Result<Option<Applied>> {
    let swap = Swap::new(&installation.folder);
    if !directory(&swap.root)? {
        return Ok(None);
    }
    let mut previous = swap.state();
    if let Some(state) = &mut previous {
        match state.step {
            Step::Swapping => {
                tracing::warn!(to = state.to, "an update was interrupted, going back");
                swap.inspect(state)?;
                swap.abort(state)?;
                // The executable may already have changed when the swap stopped.
                return Ok(
                    (installation.version.to_string() != state.from).then(|| Applied {
                        from: state.to.clone(),
                        to: state.from.clone(),
                        gave_up: true,
                    }),
                );
            }
            Step::RollingBack => return swap.go_back(state).map(Some),
            Step::Trying(n) if n >= TRIES - 1 => {
                if let Err(e) = can_return(&swap.previous(state)?) {
                    report(&e);
                    return Ok(None);
                }
                let back = swap.go_back(state)?;
                return Ok(Some(Applied {
                    gave_up: true,
                    ..back
                }));
            }
            Step::Trying(n) => {
                state.step = Step::Trying(n + 1);
                if let Err(e) = swap.save(state) {
                    tracing::warn!("recording the start of the new version: {e:#}");
                    return Ok(None);
                }
            }
            Step::Confirmed => {}
        }
    }
    let pending = match document(&swap.root.join(MANIFEST), MAX_MANIFEST) {
        Ok(raw) => prepare(&swap, installation, key, &raw, previous),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => Err(e),
    };
    match pending {
        Ok(Some(plan)) => exchange(&swap, plan, report),
        Ok(None) => Ok(None),
        Err(e) => {
            // No installed file has moved. Do not retry a broken download.
            swap.forget_pending();
            report(&e.key("error-update-swap"));
            Ok(None)
        }
    }
}

struct Plan {
    moves: Vec<(PathBuf, Option<PathBuf>, bool)>,
    state: State,
}

fn prepare(
    swap: &Swap,
    installation: &Installation,
    key: Option<&PublicKey>,
    raw: &[u8],
    previous: Option<State>,
) -> Result<Option<Plan>> {
    let manifest = swap.trusted(key, raw)?;
    if manifest.version <= installation.version {
        swap.forget_pending();
        return Ok(None);
    }
    let system = manifest.here()?;
    let ctl = Ctl::new(Priority::Visible);
    let store = swap.root.join("files");
    directory(&store)?;
    let mut files = Vec::new();
    let mut record = |name: &str, file: Option<&UpdateFile>| -> Result<()> {
        let path = safe(name)?;
        let current = swap.folder.join(&path);
        let original = regular(&swap.folder, &path)?;
        let old = original.is_some();
        let digest = if old {
            Some(digest_file(&current, &ctl)?.0)
        } else {
            None
        };
        let source = match file {
            Some(file)
                if digest == Some(file.sha256)
                    && original.is_some_and(|m| m.len() == file.size) =>
            {
                if !cfg!(unix) || is_program(&current)? == file.program {
                    return Ok(());
                }
                // A mode-only change needs a separate inode but no download.
                Some(current)
            }
            Some(file) => {
                let staged = PathBuf::from(file.sha256.to_string());
                ensure!(
                    same(&store, &staged, file, &ctl)?,
                    Integrity,
                    "{} was not downloaded completely",
                    name
                );
                Some(store.join(staged))
            }
            None if !old => return Ok(()),
            None => None,
        };
        let program = file.is_some_and(|f| f.program);
        files.push((
            (path, source, program),
            Exchange {
                path: name.to_owned(),
                old,
                digest,
            },
        ));
        Ok(())
    };
    for file in &system.files {
        record(&file.path, Some(file))?;
    }
    for name in &system.remove {
        record(name, None)?;
    }
    // Programs last: as long as they are untouched, the old version still starts.
    files.sort_by_key(|((_, _, program), entry)| {
        *program
            || entry
                .path
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("exe"))
    });
    let (moves, files): (Vec<_>, Vec<_>) = files.into_iter().unzip();
    let state = State {
        from: installation.version.to_string(),
        to: manifest.version.to_string(),
        step: Step::Swapping,
        files,
        alternate: previous.as_ref().is_some_and(|s| !s.alternate),
        before: previous.map(Box::new),
    };
    let backup = swap.backup(&state);
    clear(&backup)?;
    swap.save(&state)?;
    Ok(Some(Plan { moves, state }))
}

fn exchange(swap: &Swap, plan: Plan, report: impl FnOnce(&Error)) -> Result<Option<Applied>> {
    let Plan { moves, mut state } = plan;
    let backup = swap.backup(&state);
    let work = || -> Result<()> {
        for (i, (path, staged, program)) in moves.iter().enumerate() {
            let current = swap.folder.join(path);
            // Equal bytes may have different permissions. Set them on each final
            // source, not on the shared download before making the copies.
            let copy;
            let source = if let Some(s) = staged {
                let source = if s == &current
                    || moves[i + 1..].iter().any(|(_, o, _)| o.as_ref() == Some(s))
                {
                    copy = tempfile::NamedTempFile::new_in(&swap.root)?.into_temp_path();
                    fs::copy(s, &copy)?;
                    copy.as_ref()
                } else {
                    s.as_path()
                };
                if *program {
                    runnable(source)?;
                }
                #[cfg(unix)]
                if !program && is_program(source)? {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(source, fs::Permissions::from_mode(0o644))?;
                }
                Some(source)
            } else {
                None
            };
            replace(&current, &backup.join(path), state.files[i].old, source)?;
        }
        Ok(())
    };
    let before = state.before.take();
    state.step = Step::Trying(0);
    if let Err(e) = work().and_then(|_| swap.save(&state)) {
        state.before = before;
        swap.abort(&state)?;
        report(&e.key("error-update-swap"));
        return Ok(None);
    }
    if let Some(before) = before {
        let _ = clear(&swap.backup(&before));
    }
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
    if directory(&swap.root)?
        && let Some(mut state) = swap.state()
        && matches!(state.step, Step::Trying(_))
    {
        state.step = Step::Confirmed;
        swap.save(&state)?;
    }
    Ok(())
}
/// Return to the version before the last update, if it is still there. The program has
/// to start again afterwards.
pub fn rollback(
    folder: &Path,
    can_return: impl FnOnce(&Installation) -> Result<()>,
) -> Result<Applied> {
    let swap = Swap::new(folder);
    directory(&swap.root)?;
    let mut state = swap
        .state()
        .filter(|s| s.step != Step::Swapping)
        .or_kind(ErrorKind::NotFound, "there is no previous version")
        .map_err(|e| e.key("error-no-previous-version"))?;
    can_return(&swap.previous(&state)?)?;
    swap.go_back(&mut state)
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

// The side of a release.
impl UpdateSystem {
    /// The files of `folder`, which are those of `archive`. An archive can carry executable
    /// bits that the signing computer cannot store, so `program` says which have them.
    pub fn of(
        folder: &Path,
        archive: UpdateArchive,
        program: impl Fn(&str) -> bool,
    ) -> Result<Self> {
        let ctl = Ctl::new(Priority::Background);
        let mut files = Vec::new();
        for (path, _) in files_below(folder)? {
            let (sha256, size) = digest_file(&folder.join(&path), &ctl)?;
            files.push(UpdateFile {
                program: program(&path),
                path,
                size,
                sha256,
            });
        }
        Ok(Self {
            archive,
            files,
            remove: Vec::new(),
        })
    }
}
impl UpdateManifest {
    /// Sign the list in `out` with one more system. The list of another version starts anew.
    pub fn publish(
        platform: &str,
        mut system: UpdateSystem,
        version: Version,
        notes: Option<String>,
        earlier: Option<&Self>,
        out: &Path,
        key: &SecretKey,
    ) -> Result<Self> {
        if let Some(old) = earlier.and_then(|e| e.systems.get(platform)) {
            let names = old.files.iter().map(|f| &f.path).chain(&old.remove);
            system.remove = names
                .filter(|p| !system.files.iter().any(|f| f.path.eq_ignore_ascii_case(p)))
                .cloned()
                .collect();
        }
        fs::create_dir_all(out)?;
        let path = out.join(MANIFEST);
        let mut manifest = Self::published(&path, &key.public())
            .ok()
            .filter(|m| m.version == version)
            .unwrap_or_else(|| Self {
                format: FORMAT,
                version,
                published: Timestamp::now(),
                notes: None,
                systems: BTreeMap::new(),
            });
        if notes.is_some() {
            manifest.notes = notes;
        }
        manifest.systems.insert(platform.to_owned(), system);
        let raw = serde_json::to_vec_pretty(&manifest)?;
        Self::parse(&raw)?;
        write(&path.with_added_extension("sig"), key.sign(&raw).as_bytes())?;
        write(&path, &raw)?;
        Ok(manifest)
    }
}
