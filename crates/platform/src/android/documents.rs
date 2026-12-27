//! Documents of the Storage Access Framework, as paths.
//!
//! What a person allows us to see is a *grant*: a folder with everything in it, or one file.
//! It is known by an address, and Android keeps the list. The path of a document is
//! `/documents/<digest of the address>/<name>/…`, so it says the same after a restart, and
//! reads like a path where it is shown. Below a folder the names lead the way: each program
//! that keeps documents numbers them as it likes, so the number of each is looked up once
//! and remembered.
use super::sys::java::{self, Arg};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
};
use sumiya_files::{DOCUMENTS, Documents, Entry, Kind, Meta};

/// Characters of the digest: enough to tell apart the few hundred grants Android keeps.
const DIGITS: usize = 12;
/// Numbers of documents remembered. A library is rarely larger, and forgetting only costs a
/// question.
const KNOWN: usize = 50_000;

#[derive(Clone, Debug)]
struct Grant {
    address: String,
    /// A folder, and everything in it.
    tree: bool,
}
#[derive(Default)]
struct State {
    grants: HashMap<String, Grant>,
    /// The number each document has with the program that keeps it.
    numbers: HashMap<PathBuf, String>,
}

struct Saf;
pub fn provide() {
    sumiya_files::provide(Box::new(Saf));
}

fn state() -> MutexGuard<'static, State> {
    static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn digest(address: &str) -> String {
    let mut digest = sumiya_core::digest(address.as_bytes());
    digest.truncate(DIGITS);
    digest
}

/// Takes in documents described by `Host` as address, name, and `1` for a folder. Returns
/// their paths. A document that was only lent comes as a copy of ours, with its own path for
/// an address.
pub fn admit(described: &[String]) -> Vec<PathBuf> {
    let mut state = state();
    let (parts, _) = described.as_chunks();
    parts
        .iter()
        .map(|[address, name, tree]| {
            if address.starts_with('/') {
                return PathBuf::from(address);
            }
            let id = digest(address);
            let grant = Grant {
                address: address.clone(),
                tree: tree == "1",
            };
            state.grants.insert(id.clone(), grant);
            // A name is one part of a path, whatever its program calls the document.
            let name = name.replace('/', "∕");
            let name = match name.as_str() {
                "" | "." | ".." => "Documents",
                name => name,
            };
            Path::new(DOCUMENTS).join(id).join(name)
        })
        .collect()
}

/// The grant a path belongs to, and the names below it.
fn split(path: &Path) -> io::Result<(Grant, Vec<&str>)> {
    let gone = || io::Error::new(io::ErrorKind::NotFound, "no such document");
    let mut parts = path
        .strip_prefix(DOCUMENTS)
        .map_err(|_| gone())?
        .components();
    let mut next = || match parts.next() {
        Some(Component::Normal(name)) => name.to_str().map(Some).ok_or_else(gone),
        Some(_) => Err(gone()),
        None => Ok(None),
    };
    let id = next()?.ok_or_else(gone)?;
    // The name of the grant itself is only there to be read.
    next()?.ok_or_else(gone)?;
    let mut names = Vec::new();
    while let Some(name) = next()? {
        names.push(name);
    }
    let known = state().grants.get(id).cloned();
    let grant = match known {
        Some(grant) => grant,
        None => {
            // Given in an earlier run: Android remembers, we ask.
            admit(&java::texts("grants", &[])?);
            state().grants.get(id).cloned().ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "the permission is no longer there")
            })?
        }
    };
    if !grant.tree && !names.is_empty() {
        return Err(gone());
    }
    Ok((grant, names))
}

/// The answers of `Host` about one document each: number, name, `1` for a folder, bytes,
/// milliseconds.
fn described(texts: &[String]) -> impl Iterator<Item = (&str, Entry)> {
    let (parts, _) = texts.as_chunks();
    parts.iter().map(|[number, name, folder, size, modified]| {
        let entry = Entry {
            name: name.clone(),
            meta: Meta {
                kind: if folder == "1" {
                    Kind::Folder
                } else {
                    Kind::File
                },
                size: size.parse().unwrap_or(0),
                modified: modified.parse().unwrap_or(0),
            },
        };
        (number.as_str(), entry)
    })
}

fn look(grant: &Grant, number: &str) -> io::Result<(String, Meta)> {
    let answer = java::texts("look", &[Arg::Text(&grant.address), Arg::Text(number)])?;
    let found = described(&answer)
        .next()
        .map(|(number, entry)| (number.to_owned(), entry.meta));
    found.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such document"))
}
fn children(path: &Path, grant: &Grant, number: &str) -> io::Result<Vec<Entry>> {
    let answer = java::texts("children", &[Arg::Text(&grant.address), Arg::Text(number)])?;
    let mut state = state();
    if state.numbers.len() > KNOWN {
        state.numbers.clear();
    }
    Ok(described(&answer)
        // Two documents may have one name, and a name may not be one: only what a path can
        // say is there.
        .filter(|(_, entry)| {
            let name = entry.name.as_str();
            !name.is_empty() && !matches!(name, "." | "..") && !name.contains('/')
        })
        .map(|(number, entry)| {
            state
                .numbers
                .insert(path.join(&entry.name), number.to_owned());
            entry
        })
        .collect())
}

/// The number of a document, and what it is.
fn find(path: &Path) -> io::Result<(Grant, String, Meta)> {
    let (grant, names) = split(path)?;
    let known = state().numbers.get(path).cloned();
    if let Some(number) = known {
        match look(&grant, &number) {
            Ok((number, meta)) => return Ok((grant, number, meta)),
            // It may be there again under another number.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                state().numbers.remove(path);
            }
            Err(e) => return Err(e),
        }
    }
    if names.is_empty() {
        let (number, meta) = look(&grant, "")?;
        state().numbers.insert(path.to_owned(), number.clone());
        return Ok((grant, number, meta));
    }
    // The files of the device are numbered by their names, which saves a walk.
    let guess = java::texts(
        "guess",
        &[Arg::Text(&grant.address), Arg::Text(&names.join("/"))],
    )?;
    if let Some(number) = guess.first() {
        let (number, meta) = look(&grant, number)?;
        state().numbers.insert(path.to_owned(), number.clone());
        return Ok((grant, number, meta));
    }
    let gone = || io::Error::new(io::ErrorKind::NotFound, "no such document");
    let folder = path.parent().ok_or_else(gone)?;
    let (_, above, _) = find(folder)?;
    let name = names.last().copied().unwrap_or_default();
    let entry = children(folder, &grant, &above)?
        .into_iter()
        .find(|entry| entry.name == name)
        .ok_or_else(gone)?;
    let number = state().numbers.get(path).cloned().ok_or_else(gone)?;
    Ok((grant, number, entry.meta))
}

/// Give a permission back. Nothing happens to the documents.
pub fn release(path: &Path) -> io::Result<()> {
    let (grant, names) = split(path)?;
    if names.is_empty() {
        java::number("release", &[Arg::Text(&grant.address)])?;
    }
    Ok(())
}

impl Documents for Saf {
    fn meta(&self, path: &Path) -> io::Result<Meta> {
        find(path).map(|(_, _, meta)| meta)
    }
    fn list(&self, folder: &Path) -> io::Result<Vec<Entry>> {
        let (grant, number, meta) = find(folder)?;
        if !meta.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        children(folder, &grant, &number)
    }
    fn open(&self, path: &Path) -> io::Result<File> {
        let (grant, number, _) = find(path)?;
        let file = java::descriptor("open", &[Arg::Text(&grant.address), Arg::Text(&number)])?;
        let mut file = File::from(file);
        if file.stream_position().is_ok() {
            return Ok(file);
        }
        // A program that makes the document as it goes, such as one that has it on a
        // server, gives a pipe. Pages are read in any order, so it is taken in first.
        let mut whole = tempfile::tempfile_in(super::activity::cache_folder()?)?;
        io::copy(&mut file, &mut whole)?;
        whole.seek(SeekFrom::Start(0))?;
        Ok(whole)
    }
}
