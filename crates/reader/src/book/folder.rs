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
    items.sort_by_cached_key(|item| (order_key(&item.name), item.name.clone()));
}

/// All pictures of a folder and of the folders inside it.
pub(super) fn pages(root: &Path, ctl: &Ctl) -> Result<(Vec<FoundEntry>, Stamp)> {
    fn walk(
        folder: &Path,
        prefix: &str,
        depth: usize,
        ctl: &Ctl,
        out: &mut Vec<FoundEntry>,
        stamp: &mut Stamp,
    ) -> Result<()> {
        ctl.check()?;
        for item in list(folder, false)? {
            let name = format!("{prefix}{}", item.name);
            if item.is_folder() {
                if depth < MAX_DEPTH {
                    walk(&item.path, &format!("{name}/"), depth + 1, ctl, out, stamp)?;
                }
            } else if is_page_name(&item.name) || is_info_name(&item.name) {
                super::span::ensure_count(out.len() + 1)?;
                stamp.size += item.meta.size;
                stamp.modified = stamp.modified.max(item.meta.modified);
                out.push(FoundEntry {
                    name,
                    size: item.meta.size,
                    place: Place::File,
                });
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    let mut stamp = Stamp::default();
    walk(root, "", 0, ctl, &mut out, &mut stamp)?;
    // A rename changes where to read, even when every file keeps its size and time.
    let names = ContentHash::of_parts(out.iter().map(|entry| entry.name.as_bytes()));
    stamp.modified ^= i64::from_le_bytes(names.bytes().as_chunks::<8>().0[0]);
    Ok((out, stamp))
}
pub(crate) fn stamp(root: &Path, ctl: &Ctl) -> Result<Stamp> {
    pages(root, ctl).map(|(_, stamp)| stamp)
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
        return Ok(match visit.folder(path, 0, false)? {
            Node::Book => Classified::Book,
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

pub(crate) enum Node {
    Book,
    Series(Vec<Child>),
    Nothing,
}
pub(crate) struct Child {
    pub path: PathBuf,
    pub node: Node,
    /// Present for archives.
    pub stamp: Option<Stamp>,
}

/// One walk down a tree of folders.
pub(crate) struct Visit<'a> {
    /// Follow links to folders, each at most once.
    links: bool,
    seen: HashSet<PathBuf>,
    ctl: &'a Ctl,
    /// Folders that could not be read, whose content is therefore unknown.
    pub unreadable: Vec<(PathBuf, Error)>,
}
impl<'a> Visit<'a> {
    pub fn new(links: bool, ctl: &'a Ctl) -> Self {
        Self {
            links,
            seen: HashSet::new(),
            ctl,
            unreadable: Vec::new(),
        }
    }
    /// `root` marks the top of a library, which is a book only when it holds none.
    pub fn folder(&mut self, path: &Path, depth: usize, root: bool) -> Result<Node> {
        self.ctl.check()?;
        let mut pages = 0;
        let mut covers = 0;
        let mut children = Vec::new();
        for item in list(path, self.links)? {
            if item.is_folder() {
                if depth >= MAX_DEPTH || (item.link && !self.first_time(&item.path)) {
                    continue;
                }
                match self.folder(&item.path, depth + 1, false) {
                    Ok(Node::Nothing) => {}
                    Ok(node) => children.push(Child {
                        path: item.path,
                        node,
                        stamp: None,
                    }),
                    Err(e) if e.is_cancelled() => return Err(e),
                    // A folder that cannot be read says nothing about its neighbours.
                    Err(e) => self.unreadable.push((item.path, e)),
                }
            } else if is_archive_name(&item.name) {
                children.push(Child {
                    stamp: Some(Stamp::of(&item.meta)),
                    path: item.path,
                    node: Node::Book,
                });
            } else if is_page_name(&item.name) {
                if is_cover_name(&item.name) {
                    covers += 1;
                } else {
                    pages += 1;
                }
            }
        }
        if children.is_empty() {
            return Ok(if pages + covers > 0 {
                Node::Book
            } else {
                Node::Nothing
            });
        }
        // A chapter with a folder of extras, not volumes with a stray picture.
        let mostly_pages = pages >= 5 && pages > 2 * children.len();
        if mostly_pages && !root && !children.iter().any(Child::has_archives) {
            return Ok(Node::Book);
        }
        Ok(Node::Series(children))
    }
    fn first_time(&mut self, link: &Path) -> bool {
        std::fs::canonicalize(link).is_ok_and(|real| {
            // A link to a folder above would go round in circles.
            !link.ancestors().any(|above| {
                std::fs::canonicalize(above).is_ok_and(|above| above == real) && above != link
            }) && self.seen.insert(real)
        })
    }
}
impl Child {
    fn has_archives(&self) -> bool {
        self.stamp.is_some()
            || matches!(&self.node, Node::Series(children) if children.iter().any(Self::has_archives))
    }
}
