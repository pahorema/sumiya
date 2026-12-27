//! Going through the reader's folders to find books, new, changed, moved or gone.
use crate::{
    book::{Book, BookFormat, Child, Contents, FolderFile, Node, Pages, Visit},
    info::ComicInfo,
    layout::guess_kind_with,
    naming::{NameGuess, guess, path_key, series_folder},
    shelf::Shelf,
    source::{Source, Stamp, drive_answers, lock, unreachable},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{MAIN_SEPARATOR, Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    },
};
use sumiya_core::{ContentHash, ContentKind, Ctl, Error, ErrorKind, Result, text};

/// Books analysed at the same time: enough to hide the latency of a network share, not
/// so many that a mechanical disk spends its time moving the head.
const WORKERS: usize = 4;
/// Bytes read at each end of a file to recognise it.
const ENDS: usize = 64 << 10;

/// A file of an earlier scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownFile {
    pub stamp: Stamp,
    pub fingerprint: ContentHash,
}
/// The files the library already has, by path as compared on this system.
#[derive(Clone, Debug, Default)]
pub struct KnownFiles {
    by_path: HashMap<String, (PathBuf, Option<KnownFile>)>,
}
impl KnownFiles {
    pub fn insert(&mut self, path: PathBuf, file: KnownFile) {
        self.by_path
            .insert(path_key(&path).into_owned(), (path, Some(file)));
    }
    /// A book that was missing or has no fingerprint. Report it whether it is
    /// still absent or has to be read again.
    pub fn recheck(&mut self, path: PathBuf) {
        self.by_path
            .insert(path_key(&path).into_owned(), (path, None));
    }
    pub fn len(&self) -> usize {
        self.by_path.len()
    }
    pub fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }
}
impl FromIterator<(PathBuf, KnownFile)> for KnownFiles {
    fn from_iter<T: IntoIterator<Item = (PathBuf, KnownFile)>>(items: T) -> Self {
        let mut known = Self::default();
        for (path, file) in items {
            known.insert(path, file);
        }
        known
    }
}

/// A book that is new, changed or moved.
#[derive(Clone, Debug)]
pub struct ScannedBook {
    pub path: PathBuf,
    pub stamp: Stamp,
    pub fingerprint: ContentHash,
    /// The actual time of the file or folder, before mixing in page names.
    pub file_time: i64,
    /// Where this same file was before.
    pub moved_from: Option<PathBuf>,
    pub format: BookFormat,
    pub pages: u32,
    pub cover_page: u32,
    pub solid: bool,
    pub kind: ContentKind,
    /// From the book itself when it says, otherwise from its name and its folders.
    pub series: Option<String>,
    pub volume: Option<f64>,
    pub number: Option<f64>,
    /// Never empty: at worst, the name of the file.
    pub title: String,
    pub language: Option<String>,
    pub year: Option<i32>,
    pub info: Option<ComicInfo>,
}

/// Books that belong together.
#[derive(Clone, Debug)]
pub struct ScannedSeries {
    /// Identifies the series from one scan to the next: its folder, or for books loose in
    /// the root a path made of the root and the title, which does not exist.
    pub path: PathBuf,
    pub title: String,
    /// In reading order.
    pub books: Vec<ScannedBook>,
}

#[derive(Clone, Debug, Default)]
pub struct ScanReport {
    pub series: Vec<ScannedSeries>,
    /// Books found just as they were.
    pub unchanged: u32,
    /// Known files under this root that are certainly not there any more.
    pub missing: Vec<PathBuf>,
    /// Books that could not be read. Known ones are not missing.
    pub failed: Vec<(PathBuf, Error)>,
    /// Folders that did not answer. Nothing is said about the files inside them.
    pub unreadable: Vec<(PathBuf, Error)>,
}
impl ScanReport {
    pub fn books(&self) -> impl Iterator<Item = &ScannedBook> {
        self.series.iter().flat_map(|s| &s.books)
    }
}

struct Candidate {
    path: PathBuf,
    files: Contents,
    stamp: Stamp,
}

/// Walk `root` and report what differs from `known`. Indexes of the books read go to the
/// `shelf`, so opening them later is immediate. `progress` receives books done and books
/// in all, from several threads.
///
/// A root that does not answer is an error, never a library that lost all its books.
pub fn scan(
    root: &Path,
    known: &KnownFiles,
    shelf: Option<&Shelf>,
    ctl: &Ctl,
    progress: &(dyn Fn(u32, u32) + Sync),
) -> Result<ScanReport> {
    let lost = |e: Error| {
        if e.is_cancelled() {
            e
        } else {
            e.key("error-library-unreachable")
                .arg("path", sumiya_files::shown(root).display())
        }
    };
    let mut visit = Visit::new(true, ctl);
    // Release the listing of an unchanged book before entering the next one.
    let same = |path: &Path, files: &[FolderFile]| {
        known
            .by_path
            .get(path_key(path).as_ref())
            .and_then(|(_, file)| file.as_ref())
            .is_some_and(|file| {
                file.stamp != Stamp::default()
                    && Pages::from_listing(path, files).is_ok_and(|pages| pages.stamp == file.stamp)
            })
    };
    if !known.is_empty() {
        visit.unchanged = Some(&same);
    }
    let top = visit.folder(root, 0, true).map_err(lost)?;
    let mut candidates = Vec::new();
    match top {
        Node::Nothing => {}
        Node::Book(files) => candidates.push(Candidate {
            path: root.to_path_buf(),
            files,
            stamp: Stamp::of(&sumiya_files::meta(root).map_err(|e| lost(unreachable(root, e)))?),
        }),
        Node::Series(children) => flatten(children, &mut candidates),
    }
    let mut report = ScanReport {
        unreadable: visit.unreadable,
        ..ScanReport::default()
    };

    let present: HashSet<_> = candidates.iter().map(|c| path_key(&c.path)).collect();

    let total = candidates.len() as u32;
    let next = AtomicUsize::new(0);
    let done = AtomicU32::new(0);
    let unchanged = AtomicU32::new(0);
    let found = Mutex::new((Vec::new(), Vec::new()));
    progress(0, total);
    let work = || {
        while let Some(candidate) = candidates.get(next.fetch_add(1, Ordering::Relaxed)) {
            if ctl.check().is_err() {
                return;
            }
            match look(candidate, root, known, &visit.files, shelf, ctl) {
                Ok(Some(book)) => lock(&found).0.push(book),
                Ok(None) => {
                    unchanged.fetch_add(1, Ordering::Relaxed);
                }
                Err(e) => lock(&found).1.push((candidate.path.clone(), e)),
            }
            progress(done.fetch_add(1, Ordering::Relaxed) + 1, total);
        }
    };
    std::thread::scope(|s| {
        for _ in 1..WORKERS.min(candidates.len()) {
            s.spawn(|| Ctl::in_job(ctl.cancel.clone(), work));
        }
        work();
    });
    ctl.check()?;
    let (mut books, failed) = found
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    report.unchanged = unchanged.into_inner();
    report.failed = failed;
    report.failed.sort_by(|a, b| a.0.cmp(&b.0));

    // The drive may have gone while we were reading it.
    sumiya_files::meta(root).map_err(|e| lost(unreachable(root, e)))?;
    books.sort_by(|a, b| a.path.cmp(&b.path));
    recognise_moves(&mut books, known, &present, &report.unreadable);
    let moved: HashSet<&Path> = books
        .iter()
        .filter_map(|b| b.moved_from.as_deref())
        .collect();
    let under = |path: &str, folder: &Path| {
        path.strip_prefix(path_key(folder).as_ref())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(MAIN_SEPARATOR))
    };
    report.missing = known
        .by_path
        .iter()
        .filter(|(key, (path, _))| {
            // Rows absorbed from an inner Android grant have a different prefix.
            !present.contains(key.as_str())
                && !moved.contains(path.as_path())
                && !report.unreadable.iter().any(|(f, _)| under(key, f))
        })
        .map(|(_, (path, _))| path.clone())
        .collect();
    report.missing.sort();
    report.series = group(books, root);
    Ok(report)
}

fn recognise_moves(
    books: &mut [ScannedBook],
    known: &KnownFiles,
    present: &HashSet<std::borrow::Cow<'_, str>>,
    unreadable: &[(PathBuf, Error)],
) {
    if books.is_empty() || known.is_empty() {
        return;
    }
    // Match only after seeing every new digest: a path can be occupied by
    // another book, even when two books have simply exchanged their names.
    // Of two equal books, the one whose name is free has moved before the one
    // whose name now holds something else.
    let mut moved: HashMap<ContentHash, Vec<(bool, &Path)>> = HashMap::new();
    for (key, (path, file)) in &known.by_path {
        if let Some(file) = file
            && !present.contains(key.as_str())
            && !unreadable
                .iter()
                .any(|(folder, _)| path.starts_with(folder))
        {
            moved
                .entry(file.fingerprint)
                .or_default()
                .push((false, path));
        }
    }
    for book in books.iter() {
        if let Some((path, Some(old))) = known.by_path.get(path_key(&book.path).as_ref())
            && old.fingerprint != book.fingerprint
        {
            moved.entry(old.fingerprint).or_default().push((true, path));
        }
    }
    for paths in moved.values_mut() {
        paths.sort_unstable_by(|a, b| b.cmp(a));
    }
    let mut destinations = HashMap::new();
    for (i, book) in books.iter_mut().enumerate() {
        if let Some(paths) = moved.get_mut(&book.fingerprint)
            && !known
                .by_path
                .get(path_key(&book.path).as_ref())
                .and_then(|(_, file)| file.as_ref())
                .is_some_and(|old| old.fingerprint == book.fingerprint)
            && let Some((_, path)) = paths.pop().filter(|(_, path)| drive_answers(path))
        {
            destinations.insert(path_key(path), i);
            book.moved_from = Some(path.to_owned());
        }
    }
    // A replacement normally keeps progress at its path. An exception is a
    // run of renumbered volumes making room for a book in the same folder. The
    // last of them may take the name of a deleted volume; a single one does so
    // only if an earlier scan had already missed it.
    let mut chain = Vec::new();
    for i in 0..books.len() {
        if books[i].moved_from.is_some() {
            continue;
        }
        chain.clear();
        let mut current = i;
        let mut numbered = true;
        while let Some(next) = destinations.remove(path_key(&books[current].path).as_ref()) {
            numbered &= renumbered(&books[current], &books[next]);
            chain.push(next);
            current = next;
        }
        let taken = || {
            known
                .by_path
                .get(path_key(&books[current].path).as_ref())
                .is_some_and(|(_, file)| {
                    file.as_ref()
                        .is_none_or(|file| file.stamp != Stamp::default())
                })
        };
        if !chain.is_empty() && (!numbered || (chain.len() == 1 && taken())) {
            for &next in &chain {
                books[next].moved_from = None;
            }
        }
    }
}

fn renumbered(old: &ScannedBook, new: &ScannedBook) -> bool {
    if old.path.parent() != new.path.parent() {
        return false;
    }
    // A ComicInfo can still carry the old number. Compare the names themselves.
    let name = |b: &ScannedBook| guess(&b.path, b.format == BookFormat::Folder, b.path.parent());
    let (a, b) = (name(old), name(new));
    a.series == b.series
        && (a.volume.zip(b.volume).is_some_and(|(x, y)| x != y)
            || a.number.zip(b.number).is_some_and(|(x, y)| x != y))
}

fn flatten(children: Vec<Child>, out: &mut Vec<Candidate>) {
    for child in children {
        match child.node {
            Node::Series(children) => flatten(children, out),
            Node::Book(files) => out.push(Candidate {
                path: child.path,
                files,
                stamp: child.stamp,
            }),
            Node::Nothing => {}
        }
    }
}

/// Look at one candidate; nothing to say when it did not change.
fn look(
    candidate: &Candidate,
    root: &Path,
    known: &KnownFiles,
    files: &[FolderFile],
    shelf: Option<&Shelf>,
    ctl: &Ctl,
) -> Result<Option<ScannedBook>> {
    let path = &candidate.path;
    let pages = match &candidate.files {
        Contents::Unchanged => return Ok(None),
        Contents::Folder(range) => Some(Pages::from_listing(path, &files[range.clone()])?),
        Contents::Archive => None,
    };
    let folder = pages.is_some();
    let stamp = pages.as_ref().map_or(candidate.stamp, |p| p.stamp);
    let before = known.by_path.get(path_key(path).as_ref());
    if let Some((_, Some(file))) = before
        && stamp != Stamp::default()
        && file.stamp == stamp
    {
        return Ok(None);
    }
    let book = match pages {
        Some(pages) => Book::from_folder(path, pages)?,
        None => Book::open_with(path, ctl)?,
    };
    let fingerprint = if folder {
        folder_fingerprint(&book)
    } else {
        fingerprint(path)?
    };
    let sizes = sample(&book, ctl)?;
    if let Some(shelf) = shelf {
        shelf.close(path);
        shelf.save(&book);
    }
    let name = guess(path, folder, Some(root));
    let info = book.info().cloned();
    Ok(Some(ScannedBook {
        stamp: book.stamp(),
        fingerprint,
        file_time: candidate.stamp.modified,
        format: book.format(),
        pages: book.len(),
        cover_page: book.cover_page(),
        solid: book.is_solid(),
        kind: guess_kind_with(&sizes, info.as_ref()),
        ..describe(path, folder, name, info)
    }))
}

/// Put together what the book says and what its name says.
fn describe(path: &Path, folder: bool, name: NameGuess, info: Option<ComicInfo>) -> ScannedBook {
    let of = |get: fn(&ComicInfo) -> Option<String>| {
        info.as_ref().and_then(get).filter(|s| !s.trim().is_empty())
    };
    let stem = if folder {
        path.file_name()
    } else {
        path.file_stem()
    }
    .unwrap_or(path.as_os_str())
    .to_string_lossy()
    .into_owned();
    let number = of(|i| i.number.clone()).and_then(|n| n.trim().parse::<f64>().ok());
    ScannedBook {
        path: path.to_path_buf(),
        stamp: Stamp::default(),
        file_time: 0,
        fingerprint: ContentHash::from([0; 32]),
        moved_from: None,
        format: BookFormat::default(),
        pages: 0,
        cover_page: 0,
        solid: false,
        kind: ContentKind::Unknown,
        series: of(|i| i.series.clone()).or(name.series),
        volume: info
            .as_ref()
            .and_then(|i| i.volume)
            // Some tools write the year of the first issue here.
            .filter(|v| *v < 1900)
            .map(f64::from)
            .or(name.volume),
        number: number.filter(|n| n.is_finite()).or(name.number),
        title: of(|i| i.title.clone()).or(name.title).unwrap_or(stem),
        language: of(|i| i.language.clone()).or(name.language),
        year: info.as_ref().and_then(|i| i.year).or(name.year),
        info,
    }
}

/// The sizes of a few pages spread over the book, to tell strips from pages.
fn sample(book: &Book, ctl: &Ctl) -> Result<Vec<(u32, u32)>> {
    if book.is_solid() {
        return Ok(Vec::new());
    }
    let count = book.len();
    let step = (count / 6).max(1);
    let mut sizes = Vec::new();
    for page in (0..count).step_by(step as usize) {
        match book.head(page, ctl) {
            Ok(head) => sizes.push(head.size()),
            Err(e) if e.is_cancelled() || e.kind() == ErrorKind::Storage => return Err(e),
            Err(_) => {}
        }
    }
    Ok(sizes)
}

/// Recognises a file whatever its name: its size and both its ends.
pub fn fingerprint(path: &Path) -> Result<ContentHash> {
    let source = Source::open(path)?;
    let size = source.size();
    let head = source.bytes(0, ENDS)?;
    let tail = source.bytes(size.saturating_sub(ENDS as u64), ENDS)?;
    Ok(ContentHash::of_parts([
        size.to_le_bytes().as_slice(),
        &head,
        &tail,
    ]))
}
/// A folder is known by the names and the sizes of its pages.
fn folder_fingerprint(book: &Book) -> ContentHash {
    let list: String = book
        .pages()
        .iter()
        .map(|p| format!("{}\0{}\n", p.name, p.size))
        .collect();
    ContentHash::of_parts([b"folder".as_slice(), list.as_bytes()])
}

fn group(books: Vec<ScannedBook>, root: &Path) -> Vec<ScannedSeries> {
    let mut series: BTreeMap<String, ScannedSeries> = BTreeMap::new();
    for book in books {
        let (path, title) = match series_folder(&book.path, Some(root)) {
            Some((folder, name)) => (
                folder.to_path_buf(),
                name.series.unwrap_or_else(|| {
                    folder
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                }),
            ),
            None => {
                let title = book.series.clone().unwrap_or_else(|| book.title.clone());
                if book.volume.is_none() && book.number.is_none() {
                    // A book on its own is its own series.
                    (book.path.clone(), title)
                } else {
                    (root.join(text::title_key(&title)), title)
                }
            }
        };
        series
            .entry(path_key(&path).into_owned())
            .or_insert_with(|| ScannedSeries {
                path,
                title,
                books: Vec::new(),
            })
            .books
            .push(book);
    }
    let mut out: Vec<ScannedSeries> = series.into_values().collect();
    // In the order people expect, also where two cases make two paths.
    out.sort_by_cached_key(|series| series.path.to_string_lossy().to_lowercase());
    for series in &mut out {
        series.books.sort_by(|a, b| {
            let place =
                |b: &ScannedBook| (b.volume.unwrap_or(f64::MAX), b.number.unwrap_or(f64::MAX));
            let ((va, na), (vb, nb)) = (place(a), place(b));
            va.total_cmp(&vb).then(na.total_cmp(&nb)).then_with(|| {
                crate::order_key(&a.path.to_string_lossy())
                    .cmp(&crate::order_key(&b.path.to_string_lossy()))
            })
        });
        // The books know the title better than the folder, when they agree.
        let mut said = series.books.iter().map(|b| {
            b.info
                .as_ref()
                .and_then(|i| i.series.as_deref())
                .filter(|s| !s.trim().is_empty())
        });
        if let Some(Some(first)) = said.next()
            && said.all(|s| s.is_some_and(|s| text::title_key(s) == text::title_key(first)))
        {
            series.title = first.to_owned();
        }
    }
    out
}
