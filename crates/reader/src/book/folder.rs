//! Folders of pictures, and telling a book from a folder that holds books.
use super::{FoundEntry, index::Place};
use crate::{
    image::is_page_name,
    limits::{MAX_DEPTH, MAX_ENTRIES},
    naming::order_key,
    source::{Stamp, unreachable},
};
use std::{
    collections::HashSet,
    fs::Metadata,
    path::{Path, PathBuf},
};
use sumiya_core::{ContentHash, Ctl, Error, ErrorKind, Priority, Result, text};
use sumiya_files::Meta;

/// Marked as hidden or as part of the system. Elsewhere than on Windows the name says it,
/// which [`is_junk_name`] sees.
fn is_marked(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        const HIDDEN: u32 = 0x2;
        const SYSTEM: u32 = 0x4;
        std::os::windows::fs::MetadataExt::file_attributes(meta) & (HIDDEN | SYSTEM) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// Names that belong to tools, not to the reader.
pub(crate) fn is_junk_name(name: &str) -> bool {
    (name.starts_with('.') && !matches!(name, "." | ".."))
        || name.starts_with("~$")
        || [
            "__MACOSX",
            "@eaDir",
            "$RECYCLE.BIN",
            "System Volume Information",
            "#recycle",
            "lost+found",
        ]
        .iter()
        .any(|junk| name.eq_ignore_ascii_case(junk))
}
pub(crate) fn is_junk_path(path: &str) -> bool {
    path.split(['/', '\\']).any(is_junk_name)
}

pub fn is_archive_name(name: &str) -> bool {
    crate::image::extension(name).is_some_and(|e| {
        matches!(
            e.as_str(),
            "cbz" | "zip" | "cbr" | "rar" | "cb7" | "7z" | "epub" | "cbt" | "tar"
        )
    })
}

pub(crate) struct Item {
    pub path: PathBuf,
    pub name: String,
    pub meta: Meta,
    /// Reached through a link.
    pub link: bool,
}
impl Item {
    pub fn is_folder(&self) -> bool {
        self.meta.is_dir()
    }
}
/// What is in a folder, without what is hidden, in natural order. Links to folders are
/// followed only when asked, because they can go in circles.
pub(crate) fn list(folder: &Path, links: bool) -> Result<Vec<Item>> {
    let mut out = Vec::new();
    let mut add = |item: Item| {
        if out.len() >= MAX_ENTRIES {
            return Err(
                Error::new(ErrorKind::Invalid, "too many files in one folder")
                    .key("error-book-too-many")
                    .arg("count", MAX_ENTRIES),
            );
        }
        out.push(item);
        Ok(())
    };
    if let Some(documents) = sumiya_files::documents(folder) {
        // Documents have no links, and nothing that hides them but their names.
        for entry in documents.list(folder).map_err(|e| unreachable(folder, e))? {
            if !is_junk_name(&entry.name) {
                add(Item {
                    path: folder.join(&entry.name),
                    name: entry.name,
                    meta: entry.meta,
                    link: false,
                })?;
            }
        }
        sort(&mut out);
        return Ok(out);
    }
    for entry in std::fs::read_dir(folder).map_err(|e| unreachable(folder, e))? {
        let entry = entry.map_err(|e| unreachable(folder, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_junk_name(&name) {
            continue;
        }
        // On Windows this comes with the listing and costs nothing.
        let Ok(mut meta) = entry.metadata() else {
            continue;
        };
        if is_marked(&meta) {
            continue;
        }
        let link = meta.is_symlink();
        if link {
            match std::fs::metadata(entry.path()) {
                Ok(target) if target.is_file() || links => meta = target,
                _ => continue,
            }
        }
        add(Item {
            path: entry.path(),
            name,
            meta: Meta::from(&meta),
            link,
        })?;
    }
    sort(&mut out);
    Ok(out)
}
fn sort(items: &mut [Item]) {
    items.sort_by_cached_key(|item| {
        (
            order_key(&item.name),
            item.path.file_name().unwrap_or_default().to_owned(),
        )
    });
}

/// A page or ComicInfo encountered while classifying folders.
pub(crate) struct File {
    path: PathBuf,
    meta: Meta,
}

pub(crate) struct Pages {
    pub(super) entries: Vec<FoundEntry>,
    pub stamp: Stamp,
    // Only names which cannot be represented by the text of the index.
    pub(super) original: Vec<PathBuf>,
}
impl Pages {
    pub fn from_listing(root: &Path, files: &[File]) -> Result<Self> {
        super::span::ensure_count(files.len())?;
        let mut entries = Vec::with_capacity(files.len());
        let mut original = Vec::new();
        let mut stamp = Stamp::default();
        for file in files {
            let path = file.path.strip_prefix(root).expect("a page of this folder");
            let mut name = path.to_string_lossy().into_owned();
            if cfg!(windows) {
                name = name.replace('\\', "/");
            }
            let place = if path.to_str().is_none() {
                let at = original.len();
                original.push(path.to_owned());
                Place::Entry(at as u32)
            } else {
                Place::File
            };
            stamp.size = stamp.size.saturating_add(file.meta.size);
            stamp.modified = stamp.modified.max(file.meta.modified);
            entries.push(FoundEntry {
                name,
                size: file.meta.size,
                place,
            });
        }
        // A rename changes where to read, even when every file keeps its size and time.
        let names = ContentHash::of_parts(entries.iter().map(|entry| match entry.place {
            Place::Entry(at) => original[at as usize].as_os_str().as_encoded_bytes(),
            _ => entry.name.as_bytes(),
        }));
        stamp.modified ^= i64::from_le_bytes(names.bytes().as_chunks::<8>().0[0]);
        Ok(Self {
            entries,
            stamp,
            original,
        })
    }
}

/// All pictures of a folder and of the folders inside it.
pub(super) fn pages(root: &Path, ctl: &Ctl) -> Result<Pages> {
    let mut visit = Visit::new(false, ctl);
    if let Node::Series(_) = visit.folder(root, 0, false)? {
        return Err(
            Error::new(ErrorKind::Invalid, "a folder of books, not a book")
                .key("error-book-series"),
        );
    }
    Pages::from_listing(root, &visit.files)
}

pub(crate) fn stamp(root: &Path, ctl: &Ctl) -> Result<Stamp> {
    pages(root, ctl).map(|pages| pages.stamp)
}
pub(super) fn is_info_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("ComicInfo.xml")
}

/// Pictures that illustrate a series without being pages of it.
pub(crate) fn is_cover_name(name: &str) -> bool {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let key = text::title_key(stem);
    let bare = key.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ');
    [
        "cover",
        "folder",
        "poster",
        "banner",
        "back",
        "front",
        "logo",
        "thumb",
        "thumbnail",
        "copertina",
        "fanart",
        "background",
        "表紙",
        "封面",
    ]
    .contains(&bare)
}

/// What a path is for whoever imports books.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Classified {
    /// [`crate::Book::open`] will show its pages.
    Book,
    /// A folder that holds books or folders of books, in natural order.
    Series(Vec<PathBuf>),
    Nothing,
}

/// Tell whether a path is a book, holds books, or is of no interest. Looks only at
/// names, so an archive counts as a book even when it turns out to be damaged.
///
/// A folder with pages of its own is a book, together with the pages in its folders.
/// A few loose pictures next to volumes are not pages.
pub fn classify(path: &Path) -> Result<Classified> {
    let meta = sumiya_files::meta(path).map_err(|e| unreachable(path, e))?;
    if meta.is_dir() {
        let ctl = Ctl::new(Priority::Visible);
        let mut visit = Visit::new(false, &ctl);
        visit.names_only = true;
        return Ok(match visit.folder(path, 0, false)? {
            Node::Book(_) => Classified::Book,
            Node::Series(children) => {
                Classified::Series(children.into_iter().map(|c| c.path).collect())
            }
            Node::Nothing => Classified::Nothing,
        });
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(if is_archive_name(&name) || is_page_name(&name) {
        Classified::Book
    } else {
        Classified::Nothing
    })
}

pub(crate) enum Contents {
    Archive,
    Folder(std::ops::Range<usize>),
    Unchanged,
}
pub(crate) enum Node {
    Book(Contents),
    Series(Vec<Child>),
    Nothing,
}
pub(crate) struct Child {
    pub path: PathBuf,
    pub node: Node,
    pub stamp: Stamp,
}

type Unchanged<'a> = dyn Fn(&Path, &[File]) -> bool + 'a;

/// One walk down a tree of folders.
pub(crate) struct Visit<'a> {
    /// Follow links to folders, each at most once.
    links: bool,
    seen: HashSet<PathBuf>,
    ctl: &'a Ctl,
    names_only: bool,
    pub unchanged: Option<&'a Unchanged<'a>>,
    pub files: Vec<File>,
    /// Folders that could not be read, whose content is therefore unknown.
    pub unreadable: Vec<(PathBuf, Error)>,
}
impl<'a> Visit<'a> {
    pub fn new(links: bool, ctl: &'a Ctl) -> Self {
        Self {
            links,
            seen: HashSet::new(),
            ctl,
            names_only: false,
            unchanged: None,
            files: Vec::new(),
            unreadable: Vec::new(),
        }
    }
    /// `root` marks the top of a library, which is a book only when it holds none.
    pub fn folder(&mut self, path: &Path, depth: usize, root: bool) -> Result<Node> {
        self.walk(path, depth, root, false)
    }
    fn walk(&mut self, path: &Path, depth: usize, root: bool, enclosed: bool) -> Result<Node> {
        self.ctl.check()?;
        let listing = list(path, self.links)?;
        // A book with a subfolder of extras needs every page of that subfolder.
        let keep = enclosed
            || (self.unchanged.is_some()
                && !root
                && listing
                    .iter()
                    .filter(|item| !item.is_folder() && is_page_name(&item.name))
                    .nth(4)
                    .is_some());
        let mut pages = 0;
        let mut covers = 0;
        let mut children = Vec::new();
        let start = self.files.len();
        let failures = self.unreadable.len();
        for item in listing {
            if item.is_folder() {
                if depth >= MAX_DEPTH || (item.link && !self.first_time(&item.path, depth + 1)) {
                    continue;
                }
                match self.walk(&item.path, depth + 1, false, keep) {
                    Ok(Node::Nothing) => {}
                    Ok(node) => children.push(Child {
                        path: item.path,
                        node,
                        stamp: Stamp::of(&item.meta),
                    }),
                    Err(e) if e.is_cancelled() => return Err(e),
                    // A folder that cannot be read says nothing about its neighbours.
                    Err(e) => self.unreadable.push((item.path, e)),
                }
            } else if is_archive_name(&item.name) {
                children.push(Child {
                    stamp: Stamp::of(&item.meta),
                    path: item.path,
                    node: Node::Book(Contents::Archive),
                });
            } else {
                let page = is_page_name(&item.name);
                if page {
                    if is_cover_name(&item.name) {
                        covers += 1;
                    } else {
                        pages += 1;
                    }
                }
                if !self.names_only && (page || is_info_name(&item.name)) {
                    self.files.push(File {
                        path: item.path,
                        meta: item.meta,
                    });
                }
            }
        }
        if children.is_empty() {
            if pages + covers == 0 {
                return Ok(Node::Nothing);
            }
        } else {
            // A chapter with a folder of extras, not volumes with a stray picture.
            let mostly_pages = pages >= 5 && pages > 2 * children.len();
            if !mostly_pages || root || children.iter().any(Child::has_archives) {
                return Ok(Node::Series(children));
            }
        }
        // An incomplete list of extras must not replace the full page table.
        if !self.names_only
            && let Some((_, error)) = self.unreadable.get(failures)
        {
            return Err(error.clone());
        }
        if !enclosed
            && self
                .unchanged
                .is_some_and(|same| same(path, &self.files[start..]))
        {
            self.files.truncate(start);
            return Ok(Node::Book(Contents::Unchanged));
        }
        Ok(Node::Book(Contents::Folder(start..self.files.len())))
    }
    fn first_time(&mut self, link: &Path, depth: usize) -> bool {
        std::fs::canonicalize(link).is_ok_and(|real| {
            // A link inside this tree is another way to a folder already visited.
            !link
                .ancestors()
                .nth(depth)
                .and_then(|root| root.canonicalize().ok())
                .is_some_and(|root| {
                    root.starts_with(&real)
                        || real.strip_prefix(&root).is_ok_and(|below| {
                            below.components().count() <= MAX_DEPTH
                                && !below
                                    .iter()
                                    .any(|name| is_junk_name(&name.to_string_lossy()))
                                && !hidden_ancestor(&root, below)
                        })
                })
                && self.seen.insert(real)
        })
    }
}
#[cfg(windows)]
fn hidden_ancestor(root: &Path, below: &Path) -> bool {
    let mut path = root.to_path_buf();
    below.iter().any(|part| {
        path.push(part);
        path.metadata().is_ok_and(|meta| is_marked(&meta))
    })
}
#[cfg(not(windows))]
fn hidden_ancestor(_: &Path, _: &Path) -> bool {
    false
}

impl Child {
    fn has_archives(&self) -> bool {
        matches!(&self.node, Node::Book(Contents::Archive))
            || matches!(&self.node, Node::Series(children) if children.iter().any(Self::has_archives))
    }
}
