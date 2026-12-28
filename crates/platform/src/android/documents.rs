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
    io,
    path::{Component, Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
};
use sumiya_files::{DOCUMENTS, Documents, Entry, Kind, Meta};

/// Characters of the digest: enough to tell apart the few hundred grants Android keeps.
const DIGITS: usize = 12;
mod numbers;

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
    numbers: numbers::Numbers,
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
        if names.len() == 128 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "document path too deep",
            ));
        }
        names.push(name);
    }
    let known = state().grants.get(id).cloned();
    let grant = match known {
        Some(grant) => grant,
        None => {
            // Given in an earlier run: Android remembers, we ask.
            admit(&java::texts("grants", &[])?);
            state().grants.get(id).cloned().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the permission is no longer there",
                )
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

fn look(grant: &Grant, number: &str, name: Option<&str>) -> io::Result<(String, Meta)> {
    let answer = java::texts("look", &[Arg::Text(&grant.address), Arg::Text(number)])?;
    let found = described(&answer)
        .next()
        .filter(|(_, entry)| name.is_none_or(|n| n == entry.name))
        .map(|(number, entry)| (number.to_owned(), entry.meta));
    found.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such document"))
}
fn children(grant: &Grant, number: &str) -> io::Result<(numbers::Listing, Vec<Entry>)> {
    let answer = java::texts("children", &[Arg::Text(&grant.address), Arg::Text(number)])?;
    let valid = described(&answer).filter(|(_, entry)| {
        let name = entry.name.as_str();
        !name.is_empty() && !matches!(name, "." | "..") && !name.contains('/')
    });
    Ok(sumiya_files::document_index(valid))
}

/// The number of a document, and what it is.
fn find(path: &Path) -> io::Result<(Grant, String, Meta)> {
    let (grant, names) = split(path)?;
    let known = state().numbers.get(path)?.cloned();
    if let Some(number) = known {
        match look(&grant, &number, names.last().copied()) {
            Ok((number, meta)) => return Ok((grant, number, meta)),
            // It may be there again under another number.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    if names.is_empty() {
        let (number, meta) = look(&grant, "", None)?;
        return Ok((grant, number, meta));
    }
    // The files of the device are numbered by their names, which saves a walk.
    let guess = java::texts(
        "guess",
        &[Arg::Text(&grant.address), Arg::Text(&names.join("/"))],
    )?;
    if let Some(number) = guess.first() {
        let (number, meta) = look(&grant, number, names.last().copied())?;
        return Ok((grant, number, meta));
    }
    let gone = || io::Error::new(io::ErrorKind::NotFound, "no such document");
    let folder = path.parent().ok_or_else(gone)?;
    let (_, above, _) = find(folder)?;
    let name = names.last().copied().unwrap_or_default();
    let (ids, entries) = children(&grant, &above)?;
    // The ID and its metadata must come from the same listing. A concurrent
    // publication may invalidate this folder as soon as the lock is released.
    let number = {
        let mut state = state();
        state.numbers.replace(folder, ids);
        state.numbers.get(path)?.cloned().ok_or_else(gone)?
    };
    let entry = entries
        .into_iter()
        .find(|entry| entry.name == name)
        .ok_or_else(gone)?;
    Ok((grant, number, entry.meta))
}

/// Give a permission back. Nothing happens to the documents.
pub fn release(path: &Path) -> io::Result<()> {
    let (grant, names) = split(path)?;
    if names.is_empty() {
        java::number("release", &[Arg::Text(&grant.address), Arg::Yes(false)])?;
        // A new folder selection may already be waiting for this release. It
        // needs the address to claim its grant again before saving the root.
        if !grant.tree {
            state().grants.remove(&digest(&grant.address));
        }
    }
    Ok(())
}

fn child(path: &Path) -> io::Result<(&Path, &str)> {
    let (_, names) = split(path)?;
    Ok((
        path.parent().ok_or(io::ErrorKind::InvalidInput)?,
        *names.last().ok_or(io::ErrorKind::PermissionDenied)?,
    ))
}

/// Do not mutate a document on the strength of an old number. A cloud service can
/// move it, reuse its number or return two entries with the same name.
fn current(path: &Path) -> io::Result<(Grant, String, Meta)> {
    let (parent, _) = child(path)?;
    state().numbers.replace(parent, HashMap::new());
    find(path)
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
        let (ids, entries) = children(&grant, &number)?;
        state().numbers.replace(folder, ids);
        Ok(entries)
    }
    fn open(&self, path: &Path) -> io::Result<(File, Meta)> {
        let (grant, number, meta) = find(path)?;
        let file = java::descriptor(
            "open",
            &[
                Arg::Text(&grant.address),
                Arg::Text(&number),
                Arg::Number(meta.size.try_into().unwrap_or(i64::MAX)),
                Arg::Number(meta.modified),
            ],
        )?;
        Ok((File::from(file), meta))
    }
    fn open_fresh(&self, path: &Path) -> io::Result<(File, Meta)> {
        let (grant, number, meta) = current(path)?;
        let file = java::descriptor(
            "open",
            &[
                Arg::Text(&grant.address),
                Arg::Text(&number),
                Arg::Number(meta.size.try_into().unwrap_or(i64::MAX)),
                Arg::Number(-1),
            ],
        )?;
        Ok((File::from(file), meta))
    }
    fn scratch(&self) -> io::Result<PathBuf> {
        super::activity::cache_folder()
    }
    fn journal(&self) -> io::Result<PathBuf> {
        super::activity::files_folder().map_err(io::Error::other)
    }
    fn create(&self, path: &Path, source: Option<&Path>) -> io::Result<()> {
        let (folder, name) = child(path)?;
        let (grant, parent, _) = find(folder)?;
        let from = source
            .unwrap_or(Path::new(""))
            .to_str()
            .ok_or(io::ErrorKind::InvalidInput)?;
        java::number(
            "makeDocument",
            &[
                Arg::Text(&grant.address),
                Arg::Text(&parent),
                Arg::Text(name),
                Arg::Text(from),
            ],
        )?;
        state().numbers.replace(folder, HashMap::new());
        Ok(())
    }
    fn rename(&self, path: &Path, target: &Path) -> io::Result<()> {
        let (folder, old) = child(path)?;
        let (parent, name) = child(target)?;
        if parent != folder {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (grant, number, meta) = current(path)?;
        if !meta.is_file() {
            return Err(io::ErrorKind::IsADirectory.into());
        }
        if sumiya_files::exists(target)? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        java::number(
            "renameDocument",
            &[
                Arg::Text(&grant.address),
                Arg::Text(&number),
                Arg::Text(old),
                Arg::Text(name),
            ],
        )?;
        state().numbers.replace(folder, HashMap::new());
        Ok(())
    }
    fn pending(&self, path: &Path) -> io::Result<bool> {
        let (grant, names) = split(path)?;
        let name = names.last().ok_or(io::ErrorKind::InvalidInput)?;
        Ok(java::number(
            "pendingRename",
            &[Arg::Text(&grant.address), Arg::Text(name)],
        )? != 0)
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let (parent, name) = child(path)?;
        let (grant, number, meta) = current(path)?;
        if !meta.is_file() {
            return Err(io::ErrorKind::IsADirectory.into());
        }
        java::number(
            "removeDocument",
            &[
                Arg::Text(&grant.address),
                Arg::Text(&number),
                Arg::Text(name),
            ],
        )?;
        state().numbers.replace(parent, HashMap::new());
        Ok(())
    }
    fn writable(&self, folder: &Path) -> io::Result<Option<u64>> {
        let (grant, _) = split(folder)?;
        let free = java::number("writable", &[Arg::Text(&grant.address)])?;
        Ok(u64::try_from(free).ok())
    }
    fn retain_read(&self, folder: &Path) -> io::Result<()> {
        let (grant, _) = split(folder)?;
        java::number("retainRead", &[Arg::Text(&grant.address)])?;
        Ok(())
    }
    fn retain_write(&self, folder: &Path) -> io::Result<()> {
        let (grant, _) = split(folder)?;
        java::number("retainWrite", &[Arg::Text(&grant.address)])?;
        Ok(())
    }
    fn release(&self, tree: &Path, keep_read: bool) -> io::Result<()> {
        if !keep_read {
            return release(tree);
        }
        let (grant, _) = split(tree)?;
        java::number("release", &[Arg::Text(&grant.address), Arg::Yes(true)])?;
        Ok(())
    }
    fn trees(&self) -> io::Result<Vec<PathBuf>> {
        let grants = java::texts("grants", &[])?;
        let (groups, rest) = grants.as_chunks::<3>();
        if !rest.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(admit(&grants)
            .into_iter()
            .zip(groups)
            .filter_map(|(path, grant)| (grant[2] == "1").then_some(path))
            .collect())
    }
    fn contains_tree(&self, parent: &Path, child: &Path) -> bool {
        let (Ok((above, a)), Ok((below, b))) = (split(parent), split(child)) else {
            return false;
        };
        above.tree
            && below.tree
            && a.is_empty()
            && b.is_empty()
            && java::number(
                "containsTree",
                &[Arg::Text(&above.address), Arg::Text(&below.address)],
            )
            .is_ok_and(|yes| yes != 0)
    }
}
