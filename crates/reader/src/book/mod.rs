//! Books: folders, archives and single pictures, seen as a list of pages.
mod epub;
mod folder;
mod index;
mod rar;
mod seven;
mod solid;
mod span;

pub(crate) use folder::{
    Child, Contents, File as FolderFile, Node, Pages, Visit, is_junk_path, stamp as folder_stamp,
};
pub use folder::{Classified, classify, is_archive_name};
pub(crate) use index::Place;
pub use index::{BookFormat, BookIndex, INDEX_VERSION, PageEntry, TocEntry};

use crate::{
    image::{ImageHead, is_page_name, probe},
    info::ComicInfo,
    layout::PageShape,
    limits::{MAX_PAGE_BYTES, MAX_PAGES, MAX_XML},
    naming::order_key,
    source::{Source, Stamp, lock, unreachable},
};
use bytes::Bytes;
use folder::{is_cover_name, is_info_name};
use rar::Rar;
use seven::Seven;
use span::Spans;
use std::{
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use sumiya_core::{Ctl, Error, ErrorKind, Priority, Result, ensure, text};
use sumiya_diagnostics::Metric;

/// Header budget for archive parsers. Payloads are read separately.
const MAX_HEADER_BYTES: u64 = 256 << 20;

fn headers_too_large() -> Error {
    Error::new(ErrorKind::Invalid, "archive metadata exceeds the limit")
        .key("error-archive-damaged")
}

/// Expanded names and ordering keys can be far larger than their source records.
fn charge_headers(left: &mut u64, bytes: usize) -> Result<()> {
    *left = left
        .checked_sub(bytes as u64)
        .ok_or_else(headers_too_large)?;
    Ok(())
}

fn encrypted() -> Error {
    Error::new(ErrorKind::Unsupported, "the archive asks for a password")
        .key("error-archive-encrypted")
}
fn no_pages() -> Error {
    Error::new(ErrorKind::Invalid, "no pictures inside").key("error-book-empty")
}

/// A file found in an archive, before anybody decides whether it is a page.
#[derive(Clone, Debug)]
struct FoundEntry {
    name: String,
    size: u64,
    place: Place,
}
impl FoundEntry {
    fn page(&self) -> PageEntry {
        PageEntry {
            name: self.name.clone(),
            size: self.size,
            dims: None,
            place: self.place,
        }
    }
}

#[derive(Debug)]
enum Store {
    Folder(Vec<PathBuf>),
    Image(Arc<Source>),
    Spans(Spans),
    Rar(Box<Rar>),
    Seven(Box<Seven>),
}

/// An open book. Cheap to read from several threads at once: they share its handles
/// and its index, and none of them ever lists or sorts anything again.
#[derive(Debug)]
pub struct Book {
    path: PathBuf,
    index: BookIndex,
    /// Sizes learned since the index was made: width and height in one number, zero
    /// while unknown.
    dims: Box<[AtomicU64]>,
    learned: AtomicBool,
    stale: AtomicBool,
    source: Option<Arc<Source>>,
    /// Opened with the first page, so a book known already costs nothing until then.
    store: OnceLock<Store>,
    opening: Mutex<()>,
}

/// The kind of a file, from its first bytes: names of archives are often wrong.
fn sniff(source: &Source, path: &Path) -> Result<BookFormat> {
    let head = source.bytes(0, 512)?;
    Ok(match head.as_slice() {
        [b'P', b'K', 3 | 5 | 7, 4 | 6 | 8, ..] => {
            let named = crate::image::extension(&path.to_string_lossy());
            // The first entry of an EPUB says what it is.
            let declared = head.windows(20).any(|w| w == b"application/epub+zip");
            if declared || named.as_deref() == Some("epub") {
                BookFormat::Epub
            } else {
                BookFormat::Zip
            }
        }
        [b'R', b'a', b'r', b'!', 0x1a, 0x07, ..] | [b'R', b'E', 0x7e, 0x5e, ..] => BookFormat::Rar,
        [b'7', b'z', 0xbc, 0xaf, 0x27, 0x1c, ..] => BookFormat::SevenZip,
        head if head.get(257..262) == Some(b"ustar") => BookFormat::Tar,
        head if crate::ImageFormat::sniff(head).is_some() => BookFormat::Image,
        _ => {
            // Archives behind something else: a ZIP is found from its end, a RAR from
            // the start of its own data.
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            match crate::image::extension(&name).as_deref() {
                Some("cbz" | "zip" | "epub") => BookFormat::Zip,
                Some("cbr" | "rar") => BookFormat::Rar,
                Some("cbt" | "tar") => BookFormat::Tar,
                Some("cb7" | "7z") => BookFormat::SevenZip,
                _ => {
                    return Err(Error::new(ErrorKind::Unsupported, "not a book")
                        .key("error-book-format")
                        .arg("name", name));
                }
            }
        }
    })
}

impl Book {
    /// Open and analyse a book.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, &Ctl::new(Priority::Visible))
    }
    pub fn open_with(path: &Path, ctl: &Ctl) -> Result<Self> {
        let timer = Metric::ArchiveIndex.timer();
        let opened = Self::analyse(path, ctl);
        if opened.is_err() {
            timer.discard();
        }
        opened.map_err(|e| clarify(path, None, e).context(format!("opening {}", path.display())))
    }

    /// Open an archive that comes as a stream. `name` only helps to recognise it.
    pub fn from_stream(
        name: &str,
        size: u64,
        stream: impl crate::ReadAt + 'static,
        ctl: &Ctl,
    ) -> Result<Self> {
        let name = Path::new(name);
        Self::analyse_file(name, Source::stream(name, size, stream), ctl)
    }

    /// Open a book whose index was saved. The file is looked at only to make sure that
    /// it did not change; if it did, it is analysed again.
    pub fn with_index(path: &Path, index: BookIndex, ctl: &Ctl) -> Result<Self> {
        // With neither size nor date there is no way to recognise a saved page table.
        if index.stamp == Stamp::default()
            || index.pages.is_empty()
            || index.pages.len() > MAX_PAGES
        {
            return Self::open_with(path, ctl);
        }
        let meta = sumiya_files::meta(path).map_err(|e| unreachable(path, e))?;
        if meta.is_dir() {
            let pages = folder::pages(path, ctl)?;
            if index.format != BookFormat::Folder || pages.stamp != index.stamp {
                return Self::from_folder(path, pages);
            }
            return Ok(Self::new(
                path,
                index,
                None,
                OnceLock::from(Store::Folder(pages.original)),
            ));
        }
        if index.format == BookFormat::Folder || Stamp::of(&meta) != index.stamp {
            return Self::open_with(path, ctl);
        }
        if !index.volumes_current(path) {
            let book = Self::open_with(path, ctl)?;
            book.learned.store(true, Ordering::Relaxed);
            return Ok(book);
        }
        let source = Source::known(path, index.stamp)?;
        Ok(Self::new(path, index, Some(source), OnceLock::new()))
    }

    fn new(
        path: &Path,
        index: BookIndex,
        source: Option<Arc<Source>>,
        store: OnceLock<Store>,
    ) -> Self {
        let dims = index
            .pages
            .iter()
            .map(|p| AtomicU64::new(p.dims.map_or(0, pack)))
            .collect();
        Self {
            path: path.to_path_buf(),
            index,
            dims,
            learned: AtomicBool::new(false),
            stale: AtomicBool::new(false),
            source,
            store,
            opening: Mutex::new(()),
        }
    }

    fn analyse(path: &Path, ctl: &Ctl) -> Result<Self> {
        let meta = sumiya_files::meta(path).map_err(|e| unreachable(path, e))?;
        if meta.is_dir() {
            return Self::from_folder(path, folder::pages(path, ctl)?);
        }

        Self::analyse_file(path, Source::open(path)?, ctl)
    }

    pub(crate) fn from_folder(path: &Path, pages: Pages) -> Result<Self> {
        let index = plain_index(
            BookFormat::Folder,
            pages.stamp,
            &pages.entries,
            false,
            |e| {
                let source =
                    Source::open(&path.join(folder_name(e.place, &e.name, &pages.original)?))?;
                source
                    .bytes(0, source.size().min(MAX_XML + 1) as usize)
                    .map(Bytes::from)
            },
        )?;
        Ok(Self::new(
            path,
            index,
            None,
            OnceLock::from(Store::Folder(pages.original)),
        ))
    }

    pub(crate) fn stale(&self) -> bool {
        self.stale.load(Ordering::Relaxed)
    }
    fn analyse_file(path: &Path, source: Arc<Source>, ctl: &Ctl) -> Result<Self> {
        ctl.check()?;
        let stamp = source.stamp();
        let format = sniff(&source, path)?;
        let (index, store) = match format {
            BookFormat::Folder | BookFormat::Image => {
                let entry = FoundEntry {
                    name: path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    size: source.size(),
                    place: Place::File,
                };
                let index = BookIndex {
                    format: BookFormat::Image,
                    stamp,
                    pages: vec![entry.page()],
                    ..BookIndex::default()
                };
                (index, Store::Image(source.clone()))
            }
            BookFormat::Zip | BookFormat::Epub | BookFormat::Tar => {
                let (entries, spans) = if format == BookFormat::Tar {
                    (span::list_tar(&source, ctl)?, Spans::new(source.clone()))
                } else {
                    Spans::open_zip(&source, ctl)?
                };
                let read = |e: &FoundEntry| spans.read(&e.page(), None, ctl);
                let epub = format != BookFormat::Tar
                    && entries.iter().any(|e| e.name == "META-INF/container.xml");
                let index = if epub {
                    let book = epub::read(&entries, &spans, ctl)?;
                    // A comic made into an EPUB sometimes keeps its own description.
                    let info = comic_info(&entries, read).unwrap_or(book.info);
                    BookIndex {
                        format: BookFormat::Epub,
                        stamp,
                        cover: book.cover.or(info.front_cover()),
                        info: Some(info),
                        pages: book.pages,
                        toc: book.toc,
                        solid: false,
                        volumes: Vec::new(),
                    }
                } else {
                    plain_index(format, stamp, &entries, false, read)?
                };
                (index, Store::Spans(spans))
            }
            BookFormat::Rar => {
                let mut rar = Rar::open(path, &source, ctl)?;
                let solid = rar.is_solid();
                let mut index = plain_index(format, stamp, &rar.list()?, solid, |e| {
                    entry_number(e).and_then(|n| rar.read(n, e.size, ctl))
                })?;
                index.volumes = std::mem::take(&mut rar.later);
                (index, Store::Rar(Box::new(rar)))
            }
            BookFormat::SevenZip => {
                let seven = Seven::open(&source)?;
                let solid = seven.is_solid();
                let index = plain_index(format, stamp, &seven.list()?, solid, |e| {
                    entry_number(e).and_then(|n| seven.read(n, ctl))
                })?;
                (index, Store::Seven(Box::new(seven)))
            }
        };
        ctl.check()?;
        ensure!(!index.pages.is_empty(), Internal, "a book without pages");
        Ok(Self::new(path, index, Some(source), OnceLock::from(store)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn format(&self) -> BookFormat {
        self.index.format
    }
    pub fn stamp(&self) -> Stamp {
        self.index.stamp
    }
    pub(crate) fn volumes_current(&self) -> bool {
        self.index.volumes_current(&self.path)
    }
    pub fn len(&self) -> u32 {
        self.index.pages.len() as u32
    }
    pub fn is_empty(&self) -> bool {
        self.index.pages.is_empty()
    }
    /// Pages as they were when the index was made; for sizes learned since then, see
    /// [`Book::dims`].
    pub fn pages(&self) -> &[PageEntry] {
        &self.index.pages
    }
    pub fn info(&self) -> Option<&ComicInfo> {
        self.index.info.as_ref()
    }
    pub fn toc(&self) -> &[TocEntry] {
        &self.index.toc
    }
    pub fn cover_page(&self) -> u32 {
        self.index.cover_page()
    }
    pub fn is_solid(&self) -> bool {
        self.index.solid
    }
    /// The size of a page as it is shown, once somebody has looked at it.
    pub fn dims(&self, page: u32) -> Option<(u32, u32)> {
        self.dims
            .get(page as usize)
            .and_then(|d| unpack(d.load(Ordering::Relaxed)))
    }
    /// The index with every size learned so far, ready to be saved.
    pub fn index(&self) -> BookIndex {
        let mut index = self.index.clone();
        for (page, dims) in index.pages.iter_mut().zip(&self.dims) {
            page.dims = unpack(dims.load(Ordering::Relaxed));
        }
        index
    }
    /// Whether [`Book::index`] knows more than when it was last asked about.
    pub(crate) fn take_learned(&self) -> bool {
        self.learned.swap(false, Ordering::Relaxed)
    }
    fn learn(&self, page: u32, size: (u32, u32)) {
        if let Some(slot) = self.dims.get(page as usize)
            && slot.swap(pack(size), Ordering::Relaxed) != pack(size)
        {
            self.learned.store(true, Ordering::Relaxed);
        }
    }

    fn entry(&self, page: u32) -> Result<&PageEntry> {
        let entry = self.index.pages.get(page as usize).ok_or_else(|| {
            Error::new(
                ErrorKind::NotFound,
                format!("page {page} of {}", self.index.pages.len()),
            )
            .key("error-page-missing")
            .arg("page", u64::from(page) + 1)
        })?;
        if entry.size > MAX_PAGE_BYTES {
            return Err(too_large(entry.size));
        }
        Ok(entry)
    }
    fn source(&self) -> Result<&Arc<Source>> {
        self.source
            .as_ref()
            .ok_or_else(|| Error::new(ErrorKind::Internal, "a folder has no single file"))
    }
    fn store(&self, ctl: &Ctl) -> Result<&Store> {
        if let Some(store) = self.store.get() {
            return Ok(store);
        }
        // Cold, concurrent reads of a saved index must not each parse a copy
        // of a large archive. A failed open can still be tried again.
        let _opening = lock(&self.opening);
        ctl.check()?;
        if let Some(store) = self.store.get() {
            return Ok(store);
        }
        let store = match self.index.format {
            BookFormat::Folder => unreachable!("a folder is opened with its listing"),
            BookFormat::Image => Store::Image(self.source()?.clone()),
            BookFormat::Zip | BookFormat::Epub | BookFormat::Tar => {
                Store::Spans(Spans::new(self.source()?.clone()))
            }
            BookFormat::Rar => Store::Rar(Box::new(Rar::open(&self.path, self.source()?, ctl)?)),
            BookFormat::SevenZip => Store::Seven(Box::new(Seven::open(self.source()?)?)),
        };
        Ok(self.store.get_or_init(|| store))
    }

    /// The bytes of a page, exactly as they are in the book.
    pub fn page(&self, page: u32, ctl: &Ctl) -> Result<Bytes> {
        ctl.check()?;
        let entry = self.entry(page)?;
        let timer = Metric::ArchiveRead.timer();
        let bytes = self.read(entry, None, ctl).inspect_err(|_| {
            tracing::debug!(page, book = %self.path.display(), "page not read");
        });
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(e) => {
                timer.discard();
                let e = match &self.source {
                    Some(source) if source.is_file() => clarify(&self.path, Some(self.stamp()), e),
                    _ => e,
                };
                return Err(e.context(format!("page {}", page + 1)));
            }
        };
        // ComicInfo may describe the unrotated pixels even when its byte count matches.
        if (self.dims(page).is_none() || self.info().is_some_and(|info| !info.pages.is_empty()))
            && let Ok(head) = probe(&bytes)
        {
            self.learn(page, head.size());
        }
        Ok(bytes)
    }

    fn read(&self, entry: &PageEntry, head: Option<usize>, ctl: &Ctl) -> Result<Bytes> {
        let want = |size: u64| head.map_or(size as usize, |h| h.min(size as usize));
        match self.store(ctl)? {
            Store::Folder(original) => {
                let path = self
                    .path
                    .join(folder_name(entry.place, &entry.name, original)?);
                let source = Source::open(&path).inspect_err(|e| {
                    if e.kind() == ErrorKind::NotFound {
                        self.stale.store(true, Ordering::Relaxed);
                    }
                })?;
                if source.size() > MAX_PAGE_BYTES {
                    return Err(too_large(source.size()));
                }
                source.bytes(0, want(source.size())).map(Bytes::from)
            }
            Store::Image(source) => source.exactly(0, want(entry.size)).map(Bytes::from),
            Store::Spans(spans) => spans.read(entry, head, ctl),
            Store::Rar(rar) => rar.read(place_number(entry.place)?, entry.size, ctl),
            Store::Seven(seven) => seven.read(place_number(entry.place)?, ctl),
        }
    }

    /// Facts about a page, reading as little of it as possible.
    pub fn head(&self, page: u32, ctl: &Ctl) -> Result<ImageHead> {
        ctl.check()?;
        let entry = self.entry(page)?;
        let partial = matches!(
            entry.place,
            Place::File | Place::Plain(_) | Place::ZipStored(_) | Place::ZipDeflated { .. }
        );
        if partial {
            // Enough for most files; a large colour profile or preview pushes the size
            // of the picture further in.
            for len in [4 << 10, 128 << 10] {
                let bytes = self.read(entry, Some(len), ctl)?;
                match probe(&bytes) {
                    Ok(head) => {
                        self.learn(page, head.size());
                        return Ok(head);
                    }
                    Err(e) if e.kind() != ErrorKind::Corrupt => return Err(e),
                    Err(_) if bytes.len() as u64 >= entry.size => break,
                    Err(_) => {}
                }
            }
        }
        let head = probe(&self.read(entry, None, ctl)?)?;
        self.learn(page, head.size());
        Ok(head)
    }

    /// Learn the size of every page, so that a strip is laid out once and for all.
    /// Pages that cannot be read stay unknown. Returns how many are known. Books
    /// compressed as one piece are left alone: it would mean reading them whole.
    pub fn measure(&self, ctl: &Ctl) -> Result<u32> {
        if !self.index.solid {
            for page in 0..self.len() {
                ctl.check()?;
                if self.dims(page).is_none() {
                    match self.head(page, ctl) {
                        Ok(_) => {}
                        Err(e) if e.is_cancelled() => return Err(e),
                        // The drive went away: every other page would fail the same way.
                        Err(e) if matches!(e.kind(), ErrorKind::Storage | ErrorKind::Conflict) => {
                            return Err(e);
                        }
                        Err(e) => tracing::debug!(page, error = %e, "page without a size"),
                    }
                }
            }
        }
        Ok((0..self.len()).filter(|p| self.dims(*p).is_some()).count() as u32)
    }

    /// What the layout wants to know about each page: its size so far, and whether the
    /// book says that it is drawn across two.
    pub fn shapes(&self) -> Vec<PageShape> {
        let mut shapes: Vec<PageShape> = (0..self.len())
            .map(|page| PageShape {
                size: self.dims(page),
                double: false,
            })
            .collect();
        for page in self.info().iter().flat_map(|i| &i.pages) {
            if let Some(shape) = shapes.get_mut(page.image as usize) {
                shape.double = page.double;
            }
        }
        shapes
    }
}

fn folder_name<'a>(place: Place, name: &'a str, original: &'a [PathBuf]) -> Result<&'a Path> {
    let path = match place {
        Place::Entry(at) => original
            .get(at as usize)
            .ok_or_else(|| Error::new(ErrorKind::Corrupt, "unknown page name"))?
            .as_path(),
        _ => Path::new(name),
    };
    ensure!(
        path.components().all(|c| matches!(c, Component::Normal(_))),
        Invalid,
        "a page outside its folder"
    );
    Ok(path)
}

fn pack((w, h): (u32, u32)) -> u64 {
    u64::from(w) << 32 | u64::from(h)
}
fn unpack(v: u64) -> Option<(u32, u32)> {
    let (w, h) = ((v >> 32) as u32, v as u32);
    (w > 0 && h > 0).then_some((w, h))
}
fn place_number(place: Place) -> Result<u32> {
    match place {
        Place::Entry(n) => Ok(n),
        _ => Err(Error::new(ErrorKind::Internal, "not a numbered entry")),
    }
}
fn entry_number(entry: &FoundEntry) -> Result<u32> {
    place_number(entry.place)
}
/// Parsers report a lost drive, or a file replaced under them, as a plain input error:
/// look at the path once more to say what really happened.
fn clarify(path: &Path, known: Option<Stamp>, e: Error) -> Error {
    let vague = matches!(
        e.kind(),
        ErrorKind::Storage | ErrorKind::NotFound | ErrorKind::Timeout
    ) && e.message_key() == e.kind().message_key();
    if !vague {
        return e;
    }
    match sumiya_files::meta(path) {
        Err(io) => unreachable(path, io),
        Ok(meta) if known.is_some_and(|known| Stamp::of(&meta) != known) => {
            e.with_kind(ErrorKind::Conflict).key("error-book-changed")
        }
        Ok(_) => e,
    }
}
pub(crate) fn too_large(bytes: u64) -> Error {
    Error::new(ErrorKind::Invalid, format!("a page of {bytes} bytes"))
        .key("error-page-too-large")
        .arg("mib", bytes >> 20)
}

fn comic_info(
    entries: &[FoundEntry],
    read: impl Fn(&FoundEntry) -> Result<Bytes>,
) -> Option<ComicInfo> {
    // The one nearest to the top describes the whole book.
    let entry = entries
        .iter()
        .filter(|e| {
            let name = e.name.rsplit(['/', '\\']).next().unwrap_or_default();
            is_info_name(name) && !is_junk_path(&e.name) && e.size <= MAX_XML
        })
        .min_by_key(|e| e.name.matches(['/', '\\']).count())?;
    read(entry)
        .and_then(|raw| ComicInfo::parse(&raw))
        .inspect_err(|e| tracing::debug!(error = %e, "ComicInfo.xml not readable"))
        .ok()
}

fn ensure_pages(n: usize) -> Result<()> {
    if n > MAX_PAGES {
        return Err(Error::new(ErrorKind::Invalid, format!("{n} pages"))
            .key("error-book-too-many")
            .arg("count", n));
    }
    Ok(())
}

/// The index of anything that is a set of pictures sorted by name.
fn plain_index(
    format: BookFormat,
    stamp: Stamp,
    entries: &[FoundEntry],
    solid: bool,
    read: impl Fn(&FoundEntry) -> Result<Bytes>,
) -> Result<BookIndex> {
    let mut order = Vec::new();
    let mut left = MAX_HEADER_BYTES;
    for entry in entries {
        if !is_page_name(&entry.name) || is_junk_path(&entry.name) {
            continue;
        }
        ensure_pages(order.len() + 1)?;
        let name = if format == BookFormat::Folder {
            entry.name.clone()
        } else {
            entry.name.replace('\\', "/")
        };
        let key = order_key(&name);
        charge_headers(&mut left, name.capacity() + key.capacity())?;
        order.push((key, name, entry));
    }
    if order.is_empty() {
        return Err(no_pages());
    }
    order.sort_by(|(ka, a, _), (kb, b, _)| (ka, a).cmp(&(kb, b)));
    let mut pages: Vec<_> = order
        .into_iter()
        .map(|(_, name, entry)| PageEntry {
            name,
            size: entry.size,
            dims: None,
            place: entry.place,
        })
        .collect();

    let info = comic_info(entries, read);
    let named = |p: &PageEntry| {
        is_cover_name(p.name.rsplit('/').next().unwrap_or_default())
            && !text::title_key(&p.name).contains("back")
    };
    let cover = info
        .as_ref()
        .and_then(ComicInfo::front_cover)
        .or_else(|| pages.iter().position(named).map(|i| i as u32))
        .filter(|c| (*c as usize) < pages.len());
    let toc = contents(&pages, info.as_ref());
    // Sizes written by whoever made the archive, believed when the bytes match too.
    for known in info.iter().flat_map(|i| &i.pages) {
        if let Some(page) = pages.get_mut(known.image as usize)
            && known.bytes == Some(page.size)
        {
            page.dims = known.size;
        }
    }
    Ok(BookIndex {
        format,
        stamp,
        pages,
        info,
        cover,
        toc,
        solid,
        volumes: Vec::new(),
    })
}

/// Bookmarks of ComicInfo.xml, or the folders of a volume that keeps its chapters apart.
fn contents(pages: &[PageEntry], info: Option<&ComicInfo>) -> Vec<TocEntry> {
    let marks: Vec<TocEntry> = info
        .iter()
        .flat_map(|i| &i.pages)
        .filter(|p| !p.bookmark.is_empty() && (p.image as usize) < pages.len())
        .map(|p| TocEntry {
            title: p.bookmark.clone(),
            page: p.image,
        })
        .collect();
    if !marks.is_empty() {
        return marks;
    }
    let mut out: Vec<TocEntry> = Vec::new();
    let mut last = None;
    for (i, page) in pages.iter().enumerate() {
        let folder = page.name.rsplit_once('/').map(|(folder, _)| folder);
        if folder != last || i == 0 {
            last = folder;
            if let Some(folder) = folder {
                out.push(TocEntry {
                    title: folder.rsplit('/').next().unwrap_or(folder).to_owned(),
                    page: i as u32,
                });
            }
        }
    }
    // One folder around everything is packaging, not a chapter.
    if out.len() < 2 { Vec::new() } else { out }
}
