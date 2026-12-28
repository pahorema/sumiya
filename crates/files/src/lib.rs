//! The reader's own files, wherever the system lets them be.
//!
//! On a computer they are paths, and everything here is `std::fs`. Android gives out
//! documents instead: addresses that another program answers to. Whoever knows how to ask it
//! implements [`Documents`], and each document gets a path below [`DOCUMENTS`]. So paths can
//! still be kept, joined and compared by everybody, and only what touches a file of the
//! reader has to go through here. Files of Sumiya itself never do.
//!
//! A new file is staged and checked before it takes its final name.
#![forbid(unsafe_code)]

mod grants;
mod readback;
pub use grants::{Grant, Sweep, hold, tree};
mod write;
pub use write::{
    Pending, clear_transfers, create_folders, finish, recover, remove_file, retain_folder,
};

use std::{
    collections::HashMap,
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::UNIX_EPOCH,
};

/// Where documents seem to be. No such folder exists.
pub const DOCUMENTS: &str = "/documents";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    Folder,
    #[default]
    File,
    /// A socket, a device.
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    pub kind: Kind,
    /// Bytes, or zero when the provider does not know.
    pub size: u64,
    /// Milliseconds since the Unix epoch, zero when unknown.
    pub modified: i64,
}
impl Meta {
    pub fn is_dir(&self) -> bool {
        self.kind == Kind::Folder
    }
    pub fn is_file(&self) -> bool {
        self.kind == Kind::File
    }
}
impl From<&std::fs::Metadata> for Meta {
    fn from(meta: &std::fs::Metadata) -> Self {
        let modified = match meta.modified().map(|t| t.duration_since(UNIX_EPOCH)) {
            Ok(Ok(after)) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
            Ok(Err(before)) => {
                i64::try_from(before.duration().as_millis()).map_or(i64::MIN, i64::wrapping_neg)
            }
            Err(_) => 0,
        };
        Self {
            kind: if meta.is_dir() {
                Kind::Folder
            } else if meta.is_file() {
                Kind::File
            } else {
                Kind::Other
            },
            size: meta.len(),
            modified,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub meta: Meta,
}

/// Resolve provider IDs by display name, remembering collisions for direct lookups.
pub fn document_index<'a>(
    rows: impl Iterator<Item = (&'a str, Entry)>,
) -> (HashMap<String, Option<String>>, Vec<Entry>) {
    use std::collections::hash_map::Entry as Slot;
    let mut ids = HashMap::new();
    let mut entries = Vec::new();
    let mut ambiguous = false;
    for (number, entry) in rows {
        match ids.entry(entry.name.clone()) {
            Slot::Vacant(slot) => {
                slot.insert(Some(number.to_owned()));
                entries.push(entry);
            }
            Slot::Occupied(mut slot) => {
                slot.insert(None);
                ambiguous = true;
            }
        }
    }
    // A duplicated name is still present. Force the scanner to try opening it
    // even if the first entry happens to have exactly the old book's stamp.
    if ambiguous {
        for entry in &mut entries {
            if ids[&entry.name].is_none() {
                entry.meta.size = 0;
                entry.meta.modified = 0;
            }
        }
    }
    (ids, entries)
}

/// A system that hands out documents. Errors are those a file would give: `NotFound` for
/// what is gone, `PermissionDenied` for what was taken back.
pub trait Documents: Send + Sync {
    fn meta(&self, path: &Path) -> io::Result<Meta>;
    fn list(&self, folder: &Path) -> io::Result<Vec<Entry>>;
    /// The file and its description from the same lookup.
    fn open(&self, path: &Path) -> io::Result<(File, Meta)>;
    /// Open without using a cached copy, even if the date and length still match.
    fn open_fresh(&self, path: &Path) -> io::Result<(File, Meta)> {
        self.open(path)
    }
    /// Private, local storage for staging. The following operations are optional on
    /// read-only systems. Creating and renaming must never overwrite or accept a new name.
    fn scratch(&self) -> io::Result<PathBuf> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// Private receipts must survive pressure on the device's cache.
    fn journal(&self) -> io::Result<PathBuf> {
        self.scratch()
    }
    /// `None` makes a directory. Otherwise copy the local file; discard a failed copy.
    fn create(&self, _path: &Path, _source: Option<&Path>) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn rename(&self, _path: &Path, _target: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// An expired request can still be changing the file on the provider's thread.
    fn pending(&self, _path: &Path) -> io::Result<bool> {
        Ok(false)
    }
    fn remove_file(&self, _path: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// Require persistent write permission and a reachable folder. Free space may be unknown.
    fn writable(&self, _folder: &Path) -> io::Result<Option<u64>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// Reclaim a picked library tree under the same hold as registration.
    fn retain_read(&self, folder: &Path) -> io::Result<()> {
        self.meta(folder).map(drop)
    }
    /// Claim the write access handed out by a folder picker.
    fn retain_write(&self, _folder: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// Tree permissions of this installation, including those from previous runs.
    fn trees(&self) -> io::Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }
    /// Release all access, or just write access if the library still follows the tree.
    fn release(&self, _tree: &Path, _keep_read: bool) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// Whether a separately granted folder lies below another.
    fn contains_tree(&self, _parent: &Path, _child: &Path) -> bool {
        false
    }
}

static SYSTEM: OnceLock<Box<dyn Documents>> = OnceLock::new();

/// Only the first one counts: a process runs on one system.
pub fn provide(documents: Box<dyn Documents>) {
    let _ = SYSTEM.set(documents);
}

/// Whoever answers for this path, if it is not on the disk.
pub fn documents(path: &Path) -> Option<&'static dyn Documents> {
    let system = SYSTEM.get()?;
    path.starts_with(DOCUMENTS).then_some(system.as_ref())
}

/// Paths of separate grants need not have anything in common.
pub fn contains_tree(parent: &Path, child: &Path) -> bool {
    documents(parent).is_some_and(|system| {
        child.starts_with(DOCUMENTS) && parent != child && system.contains_tree(parent, child)
    })
}

pub fn meta(path: &Path) -> io::Result<Meta> {
    match documents(path) {
        Some(documents) => documents.meta(path),
        None => std::fs::metadata(path).map(|meta| Meta::from(&meta)),
    }
}
/// The file, and what it was like when it was opened. A document is described by whoever
/// keeps it: the file behind it may have another time or a length missing from the listing.
pub fn open(path: &Path) -> io::Result<(File, Meta)> {
    match documents(path) {
        Some(documents) => documents.open(path),
        None => {
            let file = File::open(path)?;
            let meta = Meta::from(&file.metadata()?);
            Ok((file, meta))
        }
    }
}
/// Reads for conflict checks and verification cannot use a cached pipe.
pub fn open_fresh(path: &Path) -> io::Result<File> {
    match documents(path) {
        Some(provider) => provider.open_fresh(path).map(|p| p.0),
        None => File::open(path),
    }
}

/// A listing for writers. Don't follow links or mistake a partial answer for a full one.
pub fn files(folder: &Path) -> io::Result<Vec<Entry>> {
    let mut files = Vec::new();
    if let Some(provider) = documents(folder) {
        files = provider.list(folder)?;
        files.retain(|entry| entry.meta.is_file());
    } else {
        for (index, item) in std::fs::read_dir(folder)?.enumerate() {
            if index >= 100_000 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "too many documents",
                ));
            }
            let item = item?;
            let meta = match item.metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                other => other?,
            };
            if meta.is_file()
                && let Ok(name) = item.file_name().into_string()
            {
                files.push(Entry {
                    name,
                    meta: Meta::from(&meta),
                });
            }
        }
    }
    Ok(files)
}

/// The files and folders in a folder, in no order. Links stand for what they lead to, and
/// what cannot be looked at is left out.
pub fn list(folder: &Path) -> io::Result<Box<dyn Iterator<Item = Entry>>> {
    if let Some(documents) = documents(folder) {
        return Ok(Box::new(documents.list(folder)?.into_iter()));
    }
    let entries = std::fs::read_dir(folder)?.flatten().filter_map(|entry| {
        Some(Entry {
            name: entry.file_name().to_string_lossy().into_owned(),
            meta: Meta::from(&std::fs::metadata(entry.path()).ok()?),
        })
    });
    Ok(Box::new(entries))
}

/// A provider that did not answer has not said the file is gone.
pub fn exists(path: &Path) -> io::Result<bool> {
    match meta(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
pub fn is_dir(path: &Path) -> bool {
    meta(path).is_ok_and(|meta| meta.is_dir())
}
pub fn is_file(path: &Path) -> bool {
    meta(path).is_ok_and(|meta| meta.is_file())
}

/// A path as a person knows it: without the part that only tells documents apart.
pub fn shown(path: &Path) -> PathBuf {
    let Ok(rest) = path.strip_prefix(DOCUMENTS) else {
        return path.to_owned();
    };
    if SYSTEM.get().is_none() {
        return path.to_owned();
    }
    rest.components().skip(1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        sync::atomic::{AtomicUsize, Ordering},
    };

    static READS: AtomicUsize = AtomicUsize::new(0);

    /// Documents that are really in a folder, as the tests of other crates see them too.
    struct Elsewhere(PathBuf);
    impl Elsewhere {
        fn real(&self, path: &Path) -> PathBuf {
            let rest = path.strip_prefix(DOCUMENTS).unwrap();
            self.0.join(rest)
        }
    }
    impl Documents for Elsewhere {
        fn meta(&self, path: &Path) -> io::Result<Meta> {
            READS.fetch_add(1, Ordering::Relaxed);
            if path.ends_with("busy.cbz") {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::fs::metadata(self.real(path)).map(|m| Meta::from(&m))
        }
        fn list(&self, folder: &Path) -> io::Result<Vec<Entry>> {
            super::list(&self.real(folder)).map(Iterator::collect)
        }
        fn open(&self, path: &Path) -> io::Result<(File, Meta)> {
            let file = File::open(self.real(path))?;
            Ok((file, self.meta(path)?))
        }
    }

    #[test]
    fn documents_and_files_answer_alike() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("a1/Manga");
        std::fs::create_dir_all(folder.join("Serie")).unwrap();
        let file = folder.join("uno.cbz");
        File::create(&file).unwrap().write_all(b"pagine").unwrap();

        // Before anybody provides documents their paths are ordinary ones.
        let book = Path::new("/documents/a1/Manga/uno.cbz");
        assert!(documents(book).is_none() && !exists(book).unwrap());
        assert_eq!(shown(book), book);
        provide(Box::new(Elsewhere(dir.path().to_owned())));
        let busy = book.with_file_name("busy.cbz");
        assert_eq!(exists(&busy).unwrap_err().kind(), io::ErrorKind::TimedOut);

        for (folder, book) in [
            (folder.as_path(), file.as_path()),
            (Path::new("/documents/a1/Manga"), book),
        ] {
            assert!(is_dir(folder) && is_file(book) && exists(book).unwrap());
            let mut names: Vec<_> = list(folder).unwrap().collect();
            names.sort_by(|a, b| a.name.cmp(&b.name));
            assert_eq!(names[0].name, "Serie");
            assert!(names[0].meta.is_dir());
            assert_eq!((names[1].name.as_str(), names[1].meta.size), ("uno.cbz", 6));
            let before = READS.load(Ordering::Relaxed);
            let (mut opened, seen) = open(book).unwrap();
            let lookups = READS.load(Ordering::Relaxed) - before;
            assert_eq!(lookups, usize::from(documents(book).is_some()));
            assert_eq!(seen, meta(book).unwrap());
            let mut text = String::new();
            opened.read_to_string(&mut text).unwrap();
            assert_eq!(text, "pagine");
            let gone = folder.join("due.cbz");
            assert_eq!(meta(&gone).unwrap_err().kind(), io::ErrorKind::NotFound);
            assert!(open(&gone).is_err() && list(&gone).is_err() && !exists(&gone).unwrap());
        }
        assert_eq!(shown(book), Path::new("Manga/uno.cbz"));
        assert_eq!(shown(&file), file);
        assert!(documents(Path::new("/documentsx/a")).is_none());
    }
}
