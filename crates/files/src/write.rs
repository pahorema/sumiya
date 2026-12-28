use crate::{Documents, documents, exists, meta, readback};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use sumiya_core::{CancellationToken, ContentHash, Ctl};

/// The chosen root must already be there. Never recreate the mount point of an absent disk.
pub fn create_folders(root: &Path, path: &Path) -> io::Result<PathBuf> {
    let parts = path
        .strip_prefix(root)
        .map_err(|_| ErrorKind::InvalidInput)?;
    if !meta(root)?.is_dir() {
        return Err(ErrorKind::NotADirectory.into());
    }
    let mut folder = root.to_owned();
    for component in parts.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(ErrorKind::InvalidInput.into());
        };
        folder.push(name);
        if let Some(provider) = documents(root) {
            match provider.meta(&folder) {
                Ok(m) if m.is_dir() => continue,
                Ok(_) => return Err(ErrorKind::NotADirectory.into()),
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            // Two downloads may be starting the same series.
            let made = provider.create(&folder, None);
            match provider.meta(&folder) {
                Ok(m) if m.is_dir() => {}
                Ok(_) => return Err(ErrorKind::NotADirectory.into()),
                Err(e) => {
                    made?;
                    return Err(e);
                }
            }
        }
    }
    if documents(root).is_some() {
        Ok(folder)
    } else {
        fs::create_dir_all(&folder)?;
        folder.canonicalize()
    }
}

/// Verify the operations required for publication before offering a provider as a
/// destination. Some nominally writable trees cannot rename files, or change names.
pub fn retain_folder(path: &Path) -> io::Result<()> {
    let Some(provider) = documents(path) else {
        return Ok(());
    };
    provider.retain_write(path)?;
    provider.writable(path)?;
    let token = tempfile::Builder::new()
        .prefix(".sumiya-")
        .rand_bytes(16)
        .suffix(".check")
        .tempfile_in(provider.scratch()?)?;
    let probe = path.join(token.path().file_name().ok_or(ErrorKind::InvalidInput)?);
    Pending::bytes(&probe, b"Sumiya")?.create()?;
    provider.remove_file(&probe)
}

pub fn remove_file(path: &Path) -> io::Result<()> {
    match documents(path) {
        Some(provider) => provider.remove_file(path),
        None => fs::remove_file(path),
    }
}

/// A provider may report a successful close before the complete file is available.
/// Read to EOF, comparing bytes rather than relying on a length or date in a listing.
fn verify(mut copy: File, mut source: File) -> io::Result<ContentHash> {
    let mut digest = Sha256::new();
    let mut a = [0; 32 * 1024];
    let mut b = [0; 32 * 1024];
    loop {
        readback::check()?;
        let n = source.read(&mut a)?;
        if n == 0 {
            if copy.read(&mut b[..1])? == 0 {
                return Ok(ContentHash::from(<[u8; 32]>::from(digest.finalize())));
            }
            break;
        }
        copy.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            break;
        }
        digest.update(&a[..n]);
    }
    Err(io::Error::new(
        ErrorKind::InvalidData,
        "document changed while writing",
    ))
}

/// Documents bound each call independently. A cancelled reader must not interrupt
/// publication or the rollback that restores the reader's previous copy.
pub fn finish<T>(work: impl FnOnce() -> T) -> T {
    Ctl::in_job(CancellationToken::new(), work)
}

const TRANSFERS: &str = "document-transfers";

struct Part {
    provider: &'static dyn Documents,
    _grant: Option<crate::Grant>,
    path: PathBuf,
    receipt: Option<tempfile::NamedTempFile>,
}
fn discard_part(provider: &dyn Documents, path: &Path) -> io::Result<()> {
    match provider.remove_file(path) {
        Err(e)
            if e.kind() == ErrorKind::NotFound
                && crate::tree(path).is_some_and(crate::is_dir)
                && !provider.pending(path)? =>
        {
            Ok(())
        }
        result => result,
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty()
            && finish(|| discard_part(self.provider, &self.path)).is_err()
            && let Some(receipt) = self.receipt.take()
        {
            // The folder may be back on the next start.
            let _ = receipt.keep();
        }
    }
}

/// A process killed during an upload leaves a random working name, never a partial
/// book. Only remove names recorded privately, not a reader's similarly named files.
pub fn clear_transfers() -> io::Result<()> {
    let Some(provider) = documents(Path::new(crate::DOCUMENTS)) else {
        return Ok(());
    };
    let dir = provider.journal()?.join(TRANSFERS);
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    let mut failure = None;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if !name
            .to_str()
            .and_then(|n| n.strip_prefix(".sumiya-")?.strip_suffix(".part"))
            .is_some_and(|s| s.len() == 16 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let path = entry.path();
        let file = match File::options().read(true).write(true).open(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            result => result?,
        };
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => continue,
            Err(fs::TryLockError::Error(e)) => return Err(e),
        }
        let folder = io::read_to_string(file.take(32 * 1024))?;
        let folder = Path::new(&folder);
        if documents(folder).is_some() {
            let part = folder.join(name);
            if let Err(e) = finish(|| discard_part(provider, &part)) {
                failure.get_or_insert(e);
                continue;
            }
        }
        fs::remove_file(path)?;
    }
    failure.map_or(Ok(()), Err)
}

/// A complete file, not yet visible under its final name. Check any condition on the
/// previous version *after* staging: a remote upload may take several minutes.
pub struct Pending<'a> {
    target: &'a Path,
    file: Staged,
}
enum Staged {
    Disk(tempfile::NamedTempFile),
    Document(Part, ContentHash),
}

impl<'a> Pending<'a> {
    pub fn bytes(target: &'a Path, bytes: &[u8]) -> io::Result<Self> {
        let folder = match documents(target) {
            Some(provider) => provider.scratch()?,
            None => target.parent().ok_or(ErrorKind::InvalidInput)?.to_owned(),
        };
        let mut file = tempfile::Builder::new()
            .prefix(".part-")
            .tempfile_in(folder)?;
        file.write_all(bytes)?;
        if let Some(provider) = documents(target) {
            return Self::upload(target, provider, file.path());
        }
        file.as_file().sync_all()?;
        Ok(Self {
            target,
            file: Staged::Disk(file),
        })
    }

    /// Publish an already verified local file without changing the source.
    pub fn copy(target: &'a Path, source: &Path) -> io::Result<Self> {
        if let Some(provider) = documents(target) {
            return Self::upload(target, provider, source);
        }
        let mut file = tempfile::Builder::new()
            .prefix(".part-")
            .tempfile_in(target.parent().ok_or(ErrorKind::InvalidInput)?)?;
        io::copy(&mut File::open(source)?, &mut file)?;
        file.as_file().sync_all()?;
        Ok(Self {
            target,
            file: Staged::Disk(file),
        })
    }

    fn upload(
        target: &'a Path,
        provider: &'static dyn Documents,
        source: &Path,
    ) -> io::Result<Self> {
        let grant = crate::hold(target);
        let dir = provider.journal()?.join(TRANSFERS);
        fs::create_dir_all(&dir)?;
        let mut receipt = tempfile::Builder::new()
            .prefix(".sumiya-")
            .rand_bytes(16)
            .suffix(".part")
            .tempfile_in(dir)?;
        receipt.as_file().try_lock().map_err(io::Error::other)?;
        let folder = target
            .parent()
            .and_then(Path::to_str)
            .ok_or(ErrorKind::InvalidInput)?;
        if folder.len() >= 32 * 1024 {
            return Err(ErrorKind::InvalidInput.into());
        }
        receipt.write_all(folder.as_bytes())?;
        receipt.as_file().sync_all()?;
        let path =
            target.with_file_name(receipt.path().file_name().ok_or(ErrorKind::InvalidInput)?);
        let mut part = Part {
            provider,
            _grant: grant,
            path,
            receipt: Some(receipt),
        };
        if let Err(e) = provider.create(&part.path, Some(source)) {
            if e.kind() == ErrorKind::AlreadyExists {
                // Never remove a file we didn't create.
                part.path.clear();
            } else if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::ConnectionAborted)
                && let Some(receipt) = part.receipt.take()
            {
                // A late create can appear after the immediate clean-up saw nothing.
                receipt.keep().map_err(|e| e.error)?;
            }
            return Err(e);
        }
        let check = part.path.clone();
        let original = File::open(source)?;
        let hash = readback::run(Duration::from_secs(300), move || {
            verify(provider.open_fresh(&check)?.0, original)
        })?;
        Ok(Self {
            target,
            file: Staged::Document(part, hash),
        })
    }

    /// Create only. A concurrent writer keeps its file.
    pub fn create(self) -> io::Result<()> {
        match self.file {
            Staged::Disk(file) => file
                .persist_noclobber(self.target)
                .map(drop)
                .map_err(|e| e.error),
            Staged::Document(mut part, hash) => finish(|| part.publish(self.target, hash)),
        }
    }

    /// Replace a file without ever opening the old one for writing. Documents do not
    /// have replace-by-rename: keep the previous version until the second rename succeeds.
    pub fn replace(self) -> io::Result<()> {
        let target = self.target;
        match self.file {
            Staged::Disk(file) => file.persist(target).map(drop).map_err(|e| e.error),
            Staged::Document(mut part, hash) => finish(|| {
                let old = previous(target)?;
                let provider = part.provider;
                let marker = receipt(provider, target)?;
                if exists(&old)? {
                    return Err(ErrorKind::AlreadyExists.into());
                }
                let mut file = tempfile::NamedTempFile::new_in(provider.journal()?)?;
                file.as_file().try_lock().map_err(io::Error::other)?;
                file.write_all(hash.bytes())?;
                file.as_file().sync_all()?;
                let _locked = file.persist_noclobber(&marker).map_err(|e| e.error)?;
                #[cfg(unix)]
                File::open(provider.journal()?)?.sync_all()?;
                if let Err(e) = provider.rename(target, &old) {
                    // Even an exception from the name check can come after the rename.
                    if e.kind() == ErrorKind::AlreadyExists {
                        fs::remove_file(marker)?;
                    } else {
                        restore(provider, target, hash, &marker)?;
                    }
                    return Err(e);
                }
                if let Err(e) = part.publish(target, hash) {
                    restore(provider, target, hash, &marker)?;
                    return Err(e);
                }
                provider.remove_file(&old)?;
                fs::remove_file(marker)
            }),
        }
    }
}

impl Part {
    fn publish(&mut self, target: &Path, hash: ContentHash) -> io::Result<()> {
        let renamed = self
            .provider
            .rename(&self.path, target)
            .and_then(|()| self.provider.meta(target));
        if let Err(e) = renamed {
            // A timeout or a failed lookup is not evidence that the rename failed.
            if e.kind() == ErrorKind::AlreadyExists {
                return Err(e);
            }
            // A late rename may have won the race with removal.
            if exists(&self.path)? && self.provider.remove_file(&self.path).is_ok() {
                self.path.clear();
                return Err(e);
            }
            if !matches_copy(self.provider, target, hash)? || exists(&self.path)? {
                return Err(e);
            }
        }
        self.path.clear();
        Ok(())
    }
}

fn matches_copy(
    provider: &'static dyn Documents,
    path: &Path,
    expected: ContentHash,
) -> io::Result<bool> {
    // This is on the uncancellable side of publication. Leave time to roll back
    // before shutdown, or keep the receipt for the next recovery.
    let path = path.to_owned();
    readback::run(Duration::from_secs(3), move || {
        let mut source = provider.open_fresh(&path)?.0.take((4 << 30) + 1);
        let mut digest = Sha256::new();
        let mut block = [0; 32 * 1024];
        loop {
            readback::check()?;
            let n = source.read(&mut block)?;
            if n == 0 {
                return Ok(source.limit() > 0 && digest.finalize().as_slice() == expected.bytes());
            }
            digest.update(&block[..n]);
        }
    })
}

fn receipt(provider: &dyn Documents, path: &Path) -> io::Result<PathBuf> {
    Ok(provider.journal()?.join(format!(
        "replace-{}",
        ContentHash::of(path.as_os_str().as_encoded_bytes())
    )))
}

fn previous(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(ErrorKind::InvalidInput)?;
    Ok(path.with_file_name(format!(".sumiya-previous-{name}")))
}

/// Called by the owner of the file, never by observers of another device's writes.
pub fn recover(path: &Path) -> io::Result<()> {
    let Some(provider) = documents(path) else {
        return Ok(());
    };
    let marker = receipt(provider, path)?;
    let mut file = match File::options().read(true).write(true).open(&marker) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    file.try_lock().map_err(io::Error::other)?;
    let mut bytes = [0; 32];
    file.read_exact(&mut bytes)?;
    finish(|| restore(provider, path, ContentHash::from(bytes), &marker))
}

fn restore(
    provider: &'static dyn Documents,
    path: &Path,
    hash: ContentHash,
    marker: &Path,
) -> io::Result<()> {
    let old = previous(path)?;
    if provider.pending(path)? || provider.pending(&old)? {
        return Err(ErrorKind::TimedOut.into());
    }
    if exists(&old)? {
        if exists(path)? {
            if !matches_copy(provider, path, hash)? {
                return Err(io::Error::new(
                    ErrorKind::AlreadyExists,
                    "another file took the name",
                ));
            }
            provider.remove_file(&old)?;
        } else {
            provider.rename(&old, path)?;
        }
    } else if !exists(path)? && !crate::tree(path).is_some_and(crate::is_dir) {
        return Err(ErrorKind::NotFound.into());
    }
    fs::remove_file(marker)
}
