//! Where saved chapters live: numbered files inside the profile, or a folder of
//! pictures or a CBZ in a place chosen by the reader.
mod remove;
pub use remove::Unavailable;

use crate::{
    Downloads, Inner,
    check::{self, MAX_PAGE_BYTES},
    fetch::{self, MAX_PAGES, PageData, settled},
    names::{self, NameParts},
    queue::Target,
};
use serde::Serialize;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use sumiya_core::{
    ChapterId, ContentKind, Context, Ctl, Error, ErrorKind, Event, MangaId, Paths, PreferenceScope,
    Preferences, Priority, Result, SourceId, Timestamp, ensure,
};
use sumiya_database::{Connection, OptionalExtension, Transaction, params, rusqlite};
use sumiya_reader::{Book, Bytes, ComicInfo, MangaFlag, is_page_name, write_cbz};

/// Chapters in the queue stop when less than this is left on the disk.
pub(crate) const RESERVE: u64 = 512 << 20;

/// Where the pages of a chapter are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    Profile(PathBuf),
    Folder(PathBuf),
    Archive(PathBuf),
}
impl Spot {
    fn location(&self) -> Option<&Path> {
        match self {
            Self::Profile(_) => None,
            Self::Folder(path) | Self::Archive(path) => Some(path),
        }
    }

    fn outside(path: &str) -> Self {
        let path = PathBuf::from(path);
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("cbz"))
        {
            Self::Archive(path)
        } else {
            Self::Folder(path)
        }
    }
}
pub(crate) struct Placed {
    pub manga: MangaId,
    pub source: SourceId,
    pub offline: bool,
    pub pages: Option<u32>,
    pub spot: Spot,
}
pub(crate) fn placed(db: &Connection, paths: &Paths, chapter: ChapterId) -> Result<Placed> {
    db.prepare_cached(
        "SELECT c.manga,m.source,c.offline,c.pages,c.location FROM chapter c JOIN manga m ON m.id=c.manga WHERE c.id=?",
    )?
    .query_row([chapter.0], |r| {
        let location: Option<String> = r.get(4)?;
        Ok(Placed {
            manga: MangaId(r.get(0)?),
            source: SourceId(r.get(1)?),
            offline: r.get(2)?,
            pages: r.get(3)?,
            spot: location.map_or_else(|| Spot::Profile(paths.chapter(chapter)), |l| Spot::outside(&l)),
        })
    })
    .optional()?
    .or_kind(ErrorKind::NotFound, "no such chapter")
}

pub(crate) fn page_file(dir: &Path, index: u32) -> PathBuf {
    dir.join(format!("{index}.img"))
}
fn profile_number(name: &str) -> Option<u32> {
    let digits = name.strip_suffix(".img")?;
    if !digits.as_bytes().first()?.is_ascii_digit() || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    digits.parse().ok().filter(|n| *n < MAX_PAGES)
}

/// Numbered pages inside a folder of the profile, with their sizes.
pub(crate) fn saved_pages(dir: &Path) -> Vec<(u32, u64)> {
    let mut out: Vec<(u32, u64)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let index = profile_number(e.file_name().to_str()?)?;
            let meta = e.metadata().ok()?;
            meta.is_file().then_some((index, meta.len()))
        })
        .collect();
    out.sort_unstable();
    out
}
/// Take away the numbered pages and the folder itself if nothing else is in it. Files
/// we did not write stay, and links are never followed.
pub(crate) fn remove_pages(dir: &Path) -> Result<()> {
    if dir.is_symlink() || dir.parent().is_some_and(Path::is_symlink) {
        return Ok(());
    }
    for item in entries(dir)?.into_iter().flatten() {
        let item = item?;
        if item.file_name().to_str().and_then(profile_number).is_some()
            && item.file_type()?.is_file()
        {
            gone(fs::remove_file(item.path()))?;
        }
    }
    let _ = fs::remove_dir(dir);
    Ok(())
}
fn entries(dir: &Path) -> Result<Option<fs::ReadDir>> {
    match fs::read_dir(dir) {
        Ok(entries) => Ok(Some(entries)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn gone(result: std::io::Result<()>) -> Result<()> {
    match result {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}
pub(crate) fn read_page(path: &Path) -> Result<Bytes> {
    let mut raw = Vec::new();
    fs::File::open(path)?
        .take(MAX_PAGE_BYTES + 1)
        .read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_PAGE_BYTES,
        Corrupt,
        "{} is too large for a page",
        path.display()
    );
    Ok(raw.into())
}

/// The four-digit names written by both the folder and CBZ writers.
fn page_number(name: &str) -> Option<u32> {
    let (digits, extension) = name.split_once('.')?;
    if digits.len() != 4
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || extension.contains('.')
        || !is_page_name(name)
    {
        return None;
    }
    digits.parse::<u32>().ok()?.checked_sub(1)
}

/// Index only our files. A hole must not shift later pages, even if the
/// reader has put other pictures in the same folder.
fn listed(folder: &Path, pages: u32) -> Result<Vec<Option<PathBuf>>> {
    let mut files = vec![None; pages as usize];
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(files),
        Err(e) => return Err(e.into()),
    };
    for (count, entry) in entries.enumerate() {
        ensure!(
            count < sumiya_reader::MAX_ENTRIES,
            Corrupt,
            "too many files in {}",
            folder.display()
        );
        let entry = entry?;
        let Some(n) = entry.file_name().to_str().and_then(page_number) else {
            continue;
        };
        let Some(slot) = files.get_mut(n as usize) else {
            continue;
        };
        ensure!(
            slot.is_none() && entry.file_type()?.is_file(),
            Conflict,
            "ambiguous page {n}"
        );
        *slot = Some(entry.path());
    }
    Ok(files)
}

/// A provider that can still see the tree may have lost just this book.
fn document_exists(path: &Path) -> Result<bool> {
    let Some(root) = sumiya_files::tree(path) else {
        return Ok(path.try_exists()?);
    };
    match sumiya_files::meta(path) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err(Error::new(ErrorKind::Conflict, "chapter changed type")),
        Err(e) if sumiya_files::is_dir(root) => {
            if e.kind() == std::io::ErrorKind::NotFound {
                Ok(false)
            } else {
                Err(e.into())
            }
        }
        Err(e) => Err(unreachable_place(root, &e.into())),
    }
}

/// A bad file or series folder is one job's error, not a hold for the queue.
fn writing_error(path: &Path, e: std::io::Error, ctl: &Ctl) -> Error {
    if let Err(cancelled) = ctl.check() {
        return cancelled;
    }
    if let Some(root) = sumiya_files::tree(path)
        && let Some(provider) = sumiya_files::documents(root)
        && provider.writable(root).is_err()
    {
        return ctl
            .check()
            .err()
            .unwrap_or_else(|| unreachable_place(root, &e.into()));
    }
    if e.kind() == std::io::ErrorKind::StorageFull {
        return Error::from(e).key("error-download-space");
    }
    e.into()
}

/// Relocation removes the old CBZ and repair replaces it. Do neither with
/// another book or with extra pictures the reader may have put there.
fn archive(path: &Path, pages: u32, ctl: &Ctl) -> Result<Option<Book>> {
    let book = match Book::open_with(path, ctl) {
        Ok(book) => book,
        Err(e) if e.is_cancelled() => return Err(e),
        Err(_) if !document_exists(path)? => return Ok(None),
        Err(e) if e.kind() == ErrorKind::Corrupt => return Ok(None),
        Err(e) => return Err(e),
    };
    ensure!(
        book.format() == sumiya_reader::BookFormat::Zip,
        Conflict,
        "not a saved CBZ"
    );
    let mut next = 0;
    for entry in book.pages() {
        let n =
            page_number(&entry.name).or_kind(ErrorKind::Conflict, "unexpected picture in CBZ")?;
        ensure!(
            (next..pages).contains(&n),
            Conflict,
            "unexpected page in CBZ"
        );
        next = n + 1;
    }
    Ok(Some(book))
}

fn book_page(book: &Book, index: u32, ctl: &Ctl) -> Result<Bytes> {
    let matches = |entry: &sumiya_reader::PageEntry| page_number(&entry.name) == Some(index);
    let at = if book.pages().get(index as usize).is_some_and(matches) {
        index
    } else {
        let at = if book.format() == sumiya_reader::BookFormat::Zip {
            book.pages()
                .binary_search_by_key(&Some(index), |e| page_number(&e.name))
                .ok()
        } else {
            // Other files may be mixed into a folder.
            book.pages().iter().position(matches)
        };
        at.or_kind(ErrorKind::NotFound, "missing numbered page")? as u32
    };
    book.page(at, ctl)
}
fn unreachable_place(path: &Path, e: &Error) -> Error {
    let path = sumiya_files::shown(path);
    Error::new(ErrorKind::Storage, format!("{}: {e}", path.display()))
        .key("error-download-place")
        .arg("path", path.display())
}
pub(crate) fn page_at(i: &Inner, spot: &Spot, index: u32, ctl: &Ctl) -> Result<PageData> {
    match spot {
        Spot::Profile(dir) => Ok(PageData::File(page_file(dir, index))),
        Spot::Folder(path) | Spot::Archive(path) => {
            let book = match i.shelf.open(path, ctl) {
                Ok(book) => book,
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) if sumiya_files::documents(path).is_some() => {
                    ctl.check()?;
                    if !document_exists(path)? {
                        return Err(e.with_kind(ErrorKind::NotFound).key("error-book-missing"));
                    }
                    return Err(e);
                }
                Err(e) => return Err(unreachable_place(path, &e)),
            };
            Ok(PageData::Bytes(book_page(&book, index, ctl)?))
        }
    }
}
/// Visit the pages of a chapter one at a time, so a whole chapter is never in memory.
fn each_page(
    spot: &Spot,
    pages: u32,
    ctl: &Ctl,
    mut visit: impl FnMut(u32, Result<Bytes>) -> Result<()>,
) -> Result<()> {
    let absent = |n: u32| Error::new(ErrorKind::NotFound, format!("page {n}"));
    match spot {
        Spot::Profile(dir) => {
            for n in 0..pages {
                ctl.check()?;
                visit(n, read_page(&page_file(dir, n)))?;
            }
        }
        Spot::Folder(dir) => {
            for (n, file) in listed(dir, pages)?.into_iter().enumerate() {
                ctl.check()?;
                let n = n as u32;
                visit(
                    n,
                    file.map_or_else(|| Err(absent(n)), |path| read_page(&path)),
                )?;
            }
        }
        Spot::Archive(path) => {
            let book = archive(path, pages, ctl)?;
            for n in 0..pages {
                ctl.check()?;
                visit(
                    n,
                    match &book {
                        Some(book) => book_page(book, n, ctl),
                        None => Err(absent(n)),
                    },
                )?;
            }
        }
    }
    Ok(())
}

/// What names and descriptions are made of.
#[derive(Clone, Debug, Default)]
pub(crate) struct Facts {
    pub manga: MangaId,
    pub source: SourceId,
    pub names: NameParts,
    author: Option<String>,
    artist: Option<String>,
    description: Option<String>,
    genres: Vec<String>,
    language: Option<String>,
    publisher: Option<String>,
    kind: ContentKind,
    url: String,
    uploaded: Option<i64>,
}
pub(crate) fn facts(db: &Connection, chapter: ChapterId) -> Result<Facts> {
    db.prepare_cached(
        "SELECT m.id,m.source,coalesce((SELECT name FROM source WHERE id=m.source),CAST(m.source AS TEXT)),m.title,
            c.volume,c.number,c.title,c.scanlator,m.author,m.artist,m.description,m.genres,
            coalesce(c.language,m.language,(SELECT language FROM source WHERE id=m.source)),m.publisher,m.kind,c.url,c.uploaded
         FROM chapter c JOIN manga m ON m.id=c.manga WHERE c.id=?",
    )?
    .query_row([chapter.0], |r| {
        Ok(Facts {
            manga: MangaId(r.get(0)?),
            source: SourceId(r.get(1)?),
            names: NameParts {
                source: r.get(2)?,
                title: r.get(3)?,
                volume: r.get(4)?,
                number: r.get(5)?,
                chapter: r.get(6)?,
                group: r.get(7)?,
            },
            author: r.get(8)?,
            artist: r.get(9)?,
            description: r.get(10)?,
            genres: serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_default(),
            language: r.get(12)?,
            publisher: r.get(13)?,
            kind: ContentKind::from_code(r.get(14)?),
            url: r.get(15)?,
            uploaded: r.get(16)?,
        })
    })
    .optional()?
    .or_kind(ErrorKind::NotFound, "no such chapter")
}
fn plain(n: f64) -> String {
    format!("{n}")
}
pub(crate) fn describe(facts: &Facts, prefs: &Preferences, pages: u32) -> ComicInfo {
    let date = facts.uploaded.map(|t| Timestamp(t).day(0).civil());
    ComicInfo {
        title: Some(facts.names.chapter.clone()).filter(|t| !t.is_empty()),
        series: Some(facts.names.title.clone()),
        number: facts.names.number.map(plain),
        volume: facts.names.volume.map(|v| v as i32),
        summary: facts.description.clone(),
        writer: facts.author.clone(),
        penciller: facts.artist.clone(),
        publisher: facts.publisher.clone(),
        genres: facts.genres.clone(),
        language: facts
            .language
            .clone()
            .filter(|l| !l.is_empty() && l != "all"),
        scan_information: facts.names.group.clone(),
        web: Some(facts.url.clone())
            .filter(|u| u.starts_with("https://") || u.starts_with("http://")),
        year: date.map(|d| d.0),
        month: date.map(|d| d.1 as i32),
        day: date.map(|d| d.2 as i32),
        page_count: i32::try_from(pages).ok(),
        manga: match (prefs.rtl, facts.kind) {
            (true, _) => MangaFlag::YesAndRightToLeft,
            (false, ContentKind::Manga) => MangaFlag::Yes,
            _ => MangaFlag::Unknown,
        },
        ..ComicInfo::default()
    }
}
pub(crate) fn reading_preferences(i: &Inner, facts: &Facts) -> Result<Preferences> {
    Ok(i.db
        .preferences(&[
            PreferenceScope::Global,
            PreferenceScope::Source(facts.source),
            PreferenceScope::Manga(facts.manga),
        ])?
        .0)
}

/// On a phone publish one complete archive, not a series of independently visible
/// pictures. It also lets the reader seek all the pages through a single descriptor.
fn save_cbz(
    path: &Path,
    pages: impl Iterator<Item = Result<Bytes>>,
    info: &ComicInfo,
    repair: Option<(&Inner, ChapterId)>,
    ctl: &Ctl,
) -> Result<(PathBuf, u64)> {
    let Some(provider) = sumiya_files::documents(path) else {
        let book = write_cbz(path, pages, Some(info), repair.is_some(), ctl)?;
        return Ok((book.path, book.bytes));
    };
    let scratch = tempfile::tempdir_in(provider.scratch()?)?;
    let book = write_cbz(
        &scratch.path().join("chapter.cbz"),
        pages,
        Some(info),
        false,
        ctl,
    )?;
    let free = provider
        .writable(
            path.parent()
                .or_kind(ErrorKind::Invalid, "missing archive folder")?,
        )
        .map_err(|e| writing_error(path, e, ctl))?;
    ctl.check()?;
    if free.is_some_and(|available| available.saturating_sub(book.bytes) < RESERVE) {
        return Err(
            Error::new(ErrorKind::Storage, "not enough room for the archive")
                .key("error-download-space"),
        );
    }
    let staged =
        sumiya_files::Pending::copy(path, &book.path).map_err(|e| writing_error(path, e, ctl))?;
    ctl.check()?;
    if let Some((i, chapter)) = repair
        && document_exists(path)?
    {
        let key = format!("downloads/repair/{chapter}");
        let record = serde_json::to_string(path)?;
        i.db.write_durable(|tx| {
            tx.execute(
                "INSERT INTO setting(key,value) VALUES(?,?)",
                params![key, record],
            )?;
            Ok(())
        })?;
        sumiya_files::finish(|| {
            if let Err(e) = staged.replace() {
                if let Err(restore) = recover_repair(i, chapter, path) {
                    tracing::warn!(
                        chapter = chapter.0,
                        "restoring interrupted repair: {restore:#}"
                    );
                }
                return Err(writing_error(path, e, ctl));
            }
            i.db.forget(&key)
        })?;
    } else if let Err(e) = staged.create() {
        if e.kind() == std::io::ErrorKind::AlreadyExists && sumiya_files::exists(path)? {
            return Err(Error::from_cause(ErrorKind::Conflict, e));
        }
        return Err(writing_error(path, e, ctl));
    }
    Ok((path.to_owned(), book.bytes))
}

fn recover_repair(i: &Inner, chapter: ChapterId, path: &Path) -> Result<()> {
    let key = format!("downloads/repair/{chapter}");
    if i.db.get::<PathBuf>(&key)?.as_deref() == Some(path) {
        sumiya_files::recover(path)?;
        i.db.forget(&key)?;
    }
    Ok(())
}

fn recover_chapter(i: &Inner, chapter: ChapterId, spot: &Spot) -> Result<()> {
    if let Some(path) = spot
        .location()
        .filter(|p| sumiya_files::documents(p).is_some())
    {
        sumiya_files::finish(|| {
            remove::recover_chapter(i, chapter)?;
            recover_repair(i, chapter, path)
        })
        .map_err(|e| {
            if let Some(root) = sumiya_files::tree(path)
                && !sumiya_files::is_dir(root)
            {
                return unreachable_place(root, &e);
            }
            e
        })?;
    }
    Ok(())
}

/// Write a chapter into the reader's folder and return where it went and its size.
/// Nothing is visible under its final name until it is complete.
fn write_outside(
    i: &Inner,
    chapter: ChapterId,
    from: &Spot,
    pages: u32,
    folder: &Path,
    verify: bool,
    ctl: &Ctl,
) -> Result<(PathBuf, u64)> {
    let settings = (i.settings)();
    let facts = i.db.read(|db| facts(db, chapter))?;
    let info = describe(&facts, &reading_preferences(i, &facts)?, pages);
    let documents = sumiya_files::documents(folder);
    let as_cbz = settings.downloads.as_cbz || documents.is_some();
    let parts = names::expand(&settings.downloads.name_pattern, &facts.names);
    let wanted = names::fit(folder, &parts)
        .iter()
        .fold(folder.to_owned(), |p, part| p.join(part));
    let parent = wanted
        .parent()
        .or_kind(ErrorKind::Invalid, "a chapter needs a folder")?;
    let parent = if documents.is_some() {
        sumiya_files::create_folders(folder, parent).map_err(|e| writing_error(parent, e, ctl))?
    } else {
        fs::create_dir_all(parent)?;
        parent.canonicalize()?
    };
    let name = wanted
        .file_name()
        .or_kind(ErrorKind::Invalid, "a chapter needs a name")?
        .to_string_lossy()
        .into_owned();
    let place = |n: u32| {
        let counter = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        parent.join(format!(
            "{name}{counter}{}",
            if as_cbz { ".cbz" } else { "" }
        ))
    };
    if as_cbz {
        let checked = |raw: Bytes, n| -> Result<Bytes> {
            if verify {
                check::complete(&raw, n)?;
            }
            Ok(raw)
        };
        for n in 1..1000 {
            let path = place(n);
            if sumiya_files::exists(&path).map_err(|e| writing_error(folder, e, ctl))? {
                continue;
            }
            let written = match from {
                Spot::Profile(dir) => save_cbz(
                    &path,
                    (0..pages).map(|n| checked(read_page(&page_file(dir, n))?, n)),
                    &info,
                    None,
                    ctl,
                ),
                Spot::Folder(old) => save_cbz(
                    &path,
                    listed(old, pages)?
                        .into_iter()
                        .enumerate()
                        .map(|(n, path)| {
                            let path =
                                path.or_kind(ErrorKind::NotFound, "missing numbered page")?;
                            checked(read_page(&path)?, n as u32)
                        }),
                    &info,
                    None,
                    ctl,
                ),
                Spot::Archive(old) => {
                    let book =
                        archive(old, pages, ctl)?.or_kind(ErrorKind::Corrupt, "missing CBZ")?;
                    save_cbz(
                        &path,
                        (0..pages).map(|n| checked(book_page(&book, n, ctl)?, n)),
                        &info,
                        None,
                        ctl,
                    )
                }
            };
            match written {
                Ok(book) => return Ok(book),
                // Someone took the name while we were writing.
                Err(e) if e.kind() == ErrorKind::Conflict => {}
                Err(e) => return Err(e),
            }
        }
    } else {
        let temp = tempfile::Builder::new()
            .prefix(".sumiya-")
            .suffix(".part")
            .tempdir_in(&parent)?;
        let mut bytes = 0;
        each_page(from, pages, ctl, |n, raw| {
            let raw = raw?;
            let kind = if verify {
                check::complete(&raw, n)?
            } else {
                check::check(&raw)?.format
            }
            .extension();
            bytes += raw.len() as u64;
            fs::write(temp.path().join(format!("{:04}.{kind}", n + 1)), &raw)?;
            Ok(())
        })?;
        fs::write(temp.path().join("ComicInfo.xml"), info.to_xml())?;
        for n in 1..1000 {
            let path = place(n);
            // The extension also tells the database whether to reopen a folder or a CBZ.
            if path.try_exists()?
                || path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("cbz"))
            {
                continue;
            }
            fs::rename(temp.path(), &path)?;
            // The folder has a new name; there is nothing left to clean up.
            let _ = temp.keep();
            return Ok((path, bytes));
        }
    }
    Err(Error::new(
        ErrorKind::Conflict,
        format!("no free name for {name}"),
    ))
}

/// Delete a chapter kept outside the profile, and the folders it leaves empty below
/// `root`. Only files with names we give are touched.
fn remove_outside(spot: &Spot, root: Option<&Path>, pages: u32) -> Result<()> {
    let path = match spot {
        Spot::Profile(dir) => return remove_pages(dir),
        Spot::Archive(path) => {
            gone(sumiya_files::finish(|| sumiya_files::remove_file(path)))?;
            path
        }
        Spot::Folder(dir) => {
            ensure!(!dir.is_symlink(), Conflict, "chapter folder is a link");
            for item in entries(dir)?.into_iter().flatten() {
                let item = item?;
                let name = item.file_name();
                let ours = name == "ComicInfo.xml"
                    || name
                        .to_str()
                        .and_then(page_number)
                        .is_some_and(|n| n < pages);
                if ours && item.file_type()?.is_file() {
                    gone(fs::remove_file(item.path()))?;
                }
            }
            let _ = fs::remove_dir(dir);
            dir
        }
    };
    tidy_parents(path, root);
    Ok(())
}

fn tidy_parents(path: &Path, root: Option<&Path>) {
    // SAF deletion of a directory also deletes anything put there after we listed it.
    if sumiya_files::documents(path).is_some() {
        return;
    }
    let root = root.and_then(|r| r.canonicalize().ok());
    let mut above = path.parent();
    while let (Some(dir), Some(root)) = (above, &root) {
        // Fails, as it should, as soon as something else is inside.
        let inside = dir
            .canonicalize()
            .is_ok_and(|d| d.starts_with(root) && d != *root);
        if !inside || fs::remove_dir(dir).is_err() {
            break;
        }
        above = dir.parent();
    }
}
/// The verbatim prefix of long paths confuses other programs and people.
fn shown(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}");
    }
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

/// Publish the chapter and finish its job in one transaction. Neither the queue nor
/// the library may advertise success if the claim was revoked while copying files.
pub(crate) fn publish(
    i: &Inner,
    claim: &crate::queue::Claim,
    owner: &str,
    pages: u32,
    ctl: &Ctl,
) -> Result<(u32, u64)> {
    use crate::queue::{Outcome, settle};

    let chapter = claim.chapter;
    ctl.check()?;
    let dir = i.paths.chapter(chapter);
    let mut bytes = 0;
    for n in 0..pages {
        ctl.check()?;
        bytes += page_file(&dir, n).metadata()?.len();
    }
    let folder = (i.settings)().downloads.folder.clone();
    let _grant = folder.as_deref().and_then(sumiya_files::hold);
    let outside = match &folder {
        Some(folder) => Some(
            Ctl::in_job(ctl.cancel.clone(), || {
                write_outside(
                    i,
                    chapter,
                    &Spot::Profile(dir.clone()),
                    pages,
                    folder,
                    false,
                    ctl,
                )
            })
            .inspect_err(|e| {
                // The chosen folder may have changed during the upload. Back off
                // only the provider that failed, never the new destination.
                if e.message_key() == "error-download-place" && !ctl.cancel.is_cancelled() {
                    *crate::lock(&i.blocked) = Some((folder.clone(), std::time::Instant::now()));
                }
            })?,
        ),
        None => None,
    };
    let (location, bytes) = match &outside {
        Some((path, size)) => (Some(shown(path)), *size),
        None => {
            // When all pages came from the cache the folder can predate the save.
            if let Err(e) = date_saved(&dir) {
                tracing::warn!(chapter = chapter.0, "dating the saved chapter: {e}");
            }
            (None, bytes)
        }
    };
    let commit = |tx: &Transaction<'_>| {
        if outside.is_none() {
            ctl.check()?;
        }
        let done = settle(
            tx,
            claim,
            owner,
            Outcome::Done,
            (pages, bytes),
            Timestamp::now(),
        )?;
        ensure!(done.is_some(), Cancelled, "the download was taken away");
        let changed = tx.execute(
            "UPDATE chapter SET offline=1,bytes=?2,location=?3 WHERE id=?1 AND pages=?4 AND NOT offline",
            params![chapter.0, bytes as i64, location, pages],
        )?;
        ensure!(
            changed == 1,
            Conflict,
            "chapter {chapter} changed while saving"
        );
        forget_cache(tx, chapter)
    };
    let kept = if outside.is_some() {
        i.db.write_durable(commit)
    } else {
        i.db.write(commit)
    };
    if let Err(e) = kept {
        if let Some((path, _)) = &outside
            && let Err(cleanup) =
                remove_outside(&Spot::outside(&shown(path)), folder.as_deref(), pages)
        {
            tracing::warn!(
                chapter = chapter.0,
                "discarding the unfinished copy: {cleanup:#}"
            );
        }
        return Err(e);
    }
    if outside.is_some()
        && let Err(e) = remove_pages(&dir)
    {
        // The committed book belongs to the reader now. Retrying would duplicate it.
        tracing::warn!(chapter = chapter.0, "removing the working copy: {e:#}");
    }
    Ok((pages, bytes))
}
fn date_saved(dir: &Path) -> std::io::Result<()> {
    let mut open = fs::File::options();
    open.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_WRITE_ATTRIBUTES and FILE_FLAG_BACKUP_SEMANTICS for a directory.
        open.access_mode(0x100).custom_flags(0x0200_0000);
    }
    open.open(dir)?.set_modified(std::time::SystemTime::now())
}

fn forget_cache(tx: &Transaction<'_>, chapter: ChapterId) -> Result<()> {
    tx.execute(
        "DELETE FROM cache_entry WHERE kind='online' AND key=?",
        [chapter.to_string()],
    )?;
    Ok(())
}

/// What a check of a saved chapter found. Pages count from zero.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ChapterHealth {
    pub pages: u32,
    pub missing: Vec<u32>,
    pub damaged: Vec<u32>,
}
impl ChapterHealth {
    pub fn is_sound(&self) -> bool {
        self.pages > 0 && self.missing.is_empty() && self.damaged.is_empty()
    }
}
/// Where a saved chapter is, once whatever was interrupted there is over.
pub(crate) fn saved_place(i: &Inner, chapter: ChapterId) -> Result<Placed> {
    let row = i.db.read(|db| placed(db, &i.paths, chapter))?;
    ensure!(
        !row.source.is_local(),
        Unsupported,
        "a local chapter was not downloaded"
    );
    ensure!(row.offline, NotFound, "chapter {chapter} is not saved");
    recover_chapter(i, chapter, &row.spot)?;
    Ok(row)
}
fn examine(i: &Inner, chapter: ChapterId, ctl: &Ctl) -> Result<(ChapterHealth, Placed)> {
    let row = saved_place(i, chapter)?;
    let mut health = ChapterHealth {
        pages: row.pages.unwrap_or(0),
        ..ChapterHealth::default()
    };
    ensure!(health.pages <= MAX_PAGES, Corrupt, "too many saved pages");
    let document = row
        .spot
        .location()
        .filter(|path| sumiya_files::documents(path).is_some());
    each_page(&row.spot, health.pages, ctl, |n, raw| {
        match raw {
            Err(e) if e.is_cancelled() => return Err(e),
            Err(e)
                if let Some(path) = document
                    && matches!(
                        e.kind(),
                        ErrorKind::Storage | ErrorKind::Permission | ErrorKind::Timeout
                    ) =>
            {
                if let Some(root) = sumiya_files::tree(path)
                    && !sumiya_files::is_dir(root)
                {
                    return Err(unreachable_place(root, &e));
                }
                return Err(e);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => health.missing.push(n),
            Err(_) => health.damaged.push(n),
            Ok(raw) => {
                if !check::check(&raw).is_ok_and(|c| c.whole) {
                    health.damaged.push(n);
                }
            }
        }
        Ok(())
    })?;
    Ok((health, row))
}

/// Prepare replacements on the destination disk. Only numbered files that need
/// repair change: never remove the old directory or the reader's additions.
fn mend_folder(
    folder: &Path,
    pages: u32,
    wanted: &[u32],
    stage: &Path,
    info: &ComicInfo,
    ctl: &Ctl,
) -> Result<u64> {
    ensure!(!folder.is_symlink(), Conflict, "chapter folder is a link");
    fs::create_dir_all(folder)?;
    let temp = tempfile::Builder::new()
        .prefix(".sumiya-")
        .suffix(".part")
        .tempdir_in(folder)?;
    let mut changes = Vec::with_capacity(wanted.len());
    let mut bytes = 0;
    for (n, old) in listed(folder, pages)?.into_iter().enumerate() {
        ctl.check()?;
        let n = n as u32;
        if wanted.binary_search(&n).is_err() {
            bytes += old
                .or_kind(ErrorKind::Conflict, "a page disappeared")?
                .metadata()?
                .len();
            continue;
        }
        let raw = read_page(&page_file(stage, n))?;
        let ext = check::complete(&raw, n)?.extension();
        let file = page_file(temp.path(), n);
        let mut copy = fs::File::create(&file)?;
        copy.write_all(&raw)?;
        copy.sync_all()?;
        bytes += raw.len() as u64;
        let target = match &old {
            Some(path)
                if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case(ext)) =>
            {
                path.clone()
            }
            _ => folder.join(format!("{:04}.{ext}", n + 1)),
        };
        changes.push((file, target, old));
    }
    let xml = folder.join("ComicInfo.xml");
    if !xml.try_exists()? {
        let file = temp.path().join("ComicInfo.xml");
        fs::write(&file, info.to_xml())?;
        changes.push((file, xml, None));
    }
    ctl.check()?;
    for (file, target, old) in changes {
        fs::rename(file, &target)?;
        // A source can change the encoding as well as fix the picture.
        if let Some(old) = old
            && old != target
        {
            gone(fs::remove_file(old))?;
        }
    }
    Ok(bytes)
}

fn mend(
    i: &Inner,
    chapter: ChapterId,
    spot: &Spot,
    pages: u32,
    wanted: &[u32],
    stage: &Path,
    ctl: &Ctl,
) -> Result<u64> {
    let current = i.db.read(|db| placed(db, &i.paths, chapter))?;
    ensure!(
        current.offline && current.pages == Some(pages) && current.spot == *spot,
        Conflict,
        "chapter {chapter} changed during repair"
    );
    let Some(path) = spot.location() else {
        let dir = i.paths.chapter(chapter);
        ensure!(
            !dir.is_symlink() && !i.paths.chapters().is_symlink(),
            Conflict,
            "chapter folder is a link"
        );
        fs::create_dir_all(&dir)?;
        let mut bytes = 0;
        for n in 0..pages {
            let from = if wanted.binary_search(&n).is_ok() {
                stage
            } else {
                &dir
            };
            bytes += page_file(from, n).metadata()?.len();
        }
        ctl.check()?;
        for &n in wanted {
            fs::rename(page_file(stage, n), page_file(&dir, n))?;
        }
        return Ok(bytes);
    };

    let facts = i.db.read(|db| facts(db, chapter))?;
    let info = describe(&facts, &reading_preferences(i, &facts)?, pages);
    i.shelf.close(path);
    if matches!(spot, Spot::Folder(_)) {
        return mend_folder(path, pages, wanted, stage, &info, ctl);
    }
    // A replacement CBZ can be streamed straight from the healthy pages and
    // the staged ones. No second working copy of the chapter is needed.
    if let Some(parent) = path.parent() {
        if let Some(root) = sumiya_files::tree(path) {
            sumiya_files::create_folders(root, parent).map_err(|e| writing_error(root, e, ctl))?;
        } else {
            fs::create_dir_all(parent)?;
        }
    }
    let old = archive(path, pages, ctl)?;
    ensure!(
        old.is_some() || wanted.len() == pages as usize,
        Conflict,
        "archive disappeared during repair"
    );
    let copies = (0..pages).map(|n| {
        let raw = match &old {
            Some(book) if wanted.binary_search(&n).is_err() => book_page(book, n, ctl)?,
            _ => read_page(&page_file(stage, n))?,
        };
        check::complete(&raw, n)?;
        Ok(raw)
    });
    let info = old.as_ref().and_then(Book::info).unwrap_or(&info);
    if sumiya_files::documents(path).is_none() {
        return Ok(write_cbz(path, copies, Some(info), true, ctl)?.bytes);
    }
    Ok(save_cbz(path, copies, info, Some((i, chapter)), ctl)?.1)
}

/// Space taken by saved chapters.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SpaceUsage {
    pub bytes: u64,
    pub chapters: u32,
    /// Largest first.
    pub titles: Vec<TitleSpace>,
    pub sources: Vec<SourceSpace>,
    /// Free space on the disk downloads go to.
    pub free: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TitleSpace {
    pub manga: MangaId,
    pub title: String,
    pub bytes: u64,
    pub chapters: u32,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SourceSpace {
    pub source: SourceId,
    pub name: String,
    pub bytes: u64,
    pub chapters: u32,
}

/// Free bytes on the disk new pages go to: always the profile, and the reader's folder
/// too when there is one.
pub(crate) fn free_space(i: &Inner) -> Result<Option<u64>> {
    let profile = fs4::available_space(i.paths.root()).ok();
    let settings = (i.settings)();
    let Some(folder) = &settings.downloads.folder else {
        return Ok(profile);
    };
    let other = if let Some(provider) = sumiya_files::documents(folder) {
        provider
            .writable(folder)
            .map_err(|e| unreachable_place(folder, &e.into()))?
    } else {
        folder
            .ancestors()
            .find(|path| path.is_dir())
            .and_then(|path| fs4::available_space(path).ok())
    };
    Ok(profile.into_iter().chain(other).min())
}

/// Progress of work on many chapters: chapters done and chapters in all.
pub type Step = Arc<dyn Fn(u32, u32) + Send + Sync>;
/// What became of a move or an export.
#[derive(Clone, Debug, Default)]
pub struct MoveReport {
    pub moved: u32,
    /// Already where they should be.
    pub skipped: u32,
    pub failed: Vec<(ChapterId, Error)>,
}

/// Only the six-character names our staging writers generate. Never descend
/// through a link or remove a reader's other files in a working directory.
fn stale_copies(folder: &Path, known: Option<&std::collections::HashSet<PathBuf>>) {
    if sumiya_files::documents(folder).is_some() {
        return;
    }
    let profile = known.is_none();
    if folder.is_symlink() || folder.parent().is_some_and(Path::is_symlink) {
        return;
    }
    for item in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = item.file_name();
        let Some(token) = name.to_str().and_then(|s| s.strip_prefix(".sumiya-")) else {
            continue;
        };
        let token = if profile {
            Some(token)
        } else {
            token.strip_suffix(".part")
        };
        if !token.is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            || !old(&item)
        {
            continue;
        }
        let path = item.path();
        // A chapter name chosen by the reader can look like a working folder.
        if known.is_some_and(|folders| folders.contains(&path)) {
            continue;
        }
        if item.file_type().is_ok_and(|t| t.is_file()) && !profile {
            let _ = fs::remove_file(path);
        } else if item.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = remove_pages(&path);
            if !profile {
                let _ = remove_outside(&Spot::Folder(path), None, MAX_PAGES);
            }
        }
    }
}

fn old(item: &fs::DirEntry) -> bool {
    item.metadata()
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 86_400))
}

const OLD: &str = "c.finished AND c.offline AND NOT c.bookmark
    AND coalesce(c.visited,nullif(c.modified,0)/1000)<=?1
    AND NOT EXISTS(SELECT 1 FROM page_mark p WHERE p.chapter=c.id)
    AND NOT EXISTS(SELECT 1 FROM download d WHERE d.chapter=c.id AND (d.state!='done' OR d.finished>?1))
    AND EXISTS(SELECT 1 FROM manga m JOIN install n ON n.package=m.package WHERE m.id=c.manga)";

impl Downloads {
    /// Local books keep their original path. Downloads can live outside the profile.
    pub async fn chapter_place(&self, chapter: ChapterId) -> Result<PathBuf> {
        self.disk(&Ctl::new(Priority::Visible), move |i| {
            let path: Option<String> = i.db.read(|db| {
                db.prepare_cached(
                    "SELECT CASE WHEN m.source=0 THEN c.url ELSE c.location END
                     FROM chapter c JOIN manga m ON m.id=c.manga WHERE c.id=?",
                )?
                .query_row([chapter.0], |r| r.get(0))
                .optional()?
                .or_kind(ErrorKind::NotFound, "no such chapter")
            })?;
            Ok(path.map_or_else(|| i.paths.chapter(chapter), PathBuf::from))
        })
        .await
    }

    /// Sizes in a saved book, indexed by page number even with gaps or extra pictures.
    /// The reader probes the profile's loose pages itself.
    pub async fn measure_saved(
        &self,
        chapter: ChapterId,
        pages: u32,
        ctl: &Ctl,
    ) -> Result<Option<Vec<sumiya_reader::layout::PageShape>>> {
        let inner = ctl.clone();
        self.disk(ctl, move |i| {
            let row = i.db.read(|db| placed(db, &i.paths, chapter))?;
            let Some(path) = row.spot.location() else {
                return Ok(None);
            };
            let book = i.shelf.open(path, &inner)?;
            book.measure(&inner)?;
            let mut shapes = vec![sumiya_reader::layout::PageShape::default(); pages as usize];
            for (entry, shape) in book.pages().iter().zip(book.shapes()) {
                if let Some(n) = page_number(&entry.name)
                    && let Some(slot) = shapes.get_mut(n as usize)
                {
                    *slot = shape;
                }
            }
            Ok(Some(shapes))
        })
        .await
    }

    /// Look at every page of a saved chapter.
    pub async fn verify(&self, chapter: ChapterId, ctl: &Ctl) -> Result<ChapterHealth> {
        let inner = ctl.clone();
        self.disk(ctl, move |i| Ok(examine(i, chapter, &inner)?.0))
            .await
    }

    /// Fetch again only what is missing or damaged. Returns the state found before.
    pub async fn repair(&self, chapter: ChapterId, ctl: &Ctl) -> Result<ChapterHealth> {
        let _guard = self.guard(chapter);
        let inner = ctl.clone();
        let (health, row) = self.disk(ctl, move |i| examine(i, chapter, &inner)).await?;
        if health.is_sound() {
            return Ok(health);
        }
        ensure!(
            health.pages > 0,
            Corrupt,
            "the length of the chapter is unknown"
        );
        let pages = health.pages;
        let mut wanted = [health.missing.as_slice(), &health.damaged].concat();
        wanted.sort_unstable();
        // Keep even damaged originals until all replacements are here. A failed
        // request or an old working copy must never change what will be read.
        let stage = self.stage(ctl).await?;
        let fetched: Result<()> = async {
            for run in wanted.chunk_by(|a, b| b - a == 1) {
                for part in run.chunks(8) {
                    self.obtain_repair(
                        chapter,
                        part[0],
                        part.len() as u32,
                        pages,
                        stage.path(),
                        ctl,
                    )
                    .await?;
                }
            }
            Ok(())
        }
        .await;
        self.replace_pages(chapter, row, pages, wanted, stage, fetched, ctl)
            .await?;
        Ok(health)
    }

    /// A folder for the pages that will replace those of a saved chapter.
    pub(crate) async fn stage(&self, ctl: &Ctl) -> Result<tempfile::TempDir> {
        self.disk(ctl, |i| {
            fs::create_dir_all(i.paths.temp())?;
            Ok(tempfile::Builder::new()
                .prefix("pages-")
                .tempdir_in(i.paths.temp().canonicalize()?)?)
        })
        .await
    }

    /// Put the `wanted` pages waiting in `stage` where the saved chapter is, unless something
    /// went wrong while they were prepared.
    pub(crate) async fn replace_pages(
        &self,
        chapter: ChapterId,
        row: Placed,
        pages: u32,
        wanted: Vec<u32>,
        stage: tempfile::TempDir,
        ready: Result<()>,
        ctl: &Ctl,
    ) -> Result<()> {
        let (manga, inner) = (row.manga, ctl.clone());
        // Clean up the temporary files on a disk worker even on failure.
        self.disk(&settled(), move |i| {
            ready?;
            inner.check()?;
            let _grant = row.spot.location().and_then(sumiya_files::hold);
            let bytes = Ctl::in_job(inner.cancel.clone(), || {
                mend(i, chapter, &row.spot, pages, &wanted, stage.path(), &inner)
            })?;
            if let Some(path) = row.spot.location() {
                i.shelf.close(path);
            }
            i.db.write(|tx| {
                let changed = tx.execute(
                    "UPDATE chapter SET bytes=?2 WHERE id=?1 AND offline AND pages=?3 AND location IS ?4",
                    params![chapter.0, bytes as i64, pages, row.spot.location().and_then(Path::to_str)],
                )?;
                ensure!(changed == 1, Conflict, "chapter {chapter} changed during repair");
                Ok(())
            })
        })
        .await?;
        self.0.exec.emit(Event::Chapters(manga, vec![chapter]));
        Ok(())
    }

    /// Forget saved chapters and take their files away. Reading progress stays.
    pub async fn delete(&self, chapters: &[ChapterId]) -> Result<u64> {
        self.stop_jobs(chapters);
        let chapters = chapters.to_vec();
        let me = self.clone();
        self.0
            .exec
            .disk(&settled(), move || {
                me.remove_chapters(chapters, None, None).map(|r| r.0)
            })
            .await
    }

    /// Count just the copies still to move, without waiting for any external drive.
    pub async fn remaining_move(&self) -> Result<(u32, u64)> {
        self.disk(&Ctl::new(Priority::Visible), |i| {
            let settings = (i.settings)();
            let folder = settings.downloads.folder.as_deref();
            let prefix = folder
                .filter(|p| sumiya_files::documents(p).is_some())
                .and_then(Path::parent)
                .map(|tree| format!("{}/", tree.display()));
            i.db.read(|db| {
                Ok(db.query_row(
                    "SELECT count(*), coalesce(sum(c.bytes),0)
                     FROM chapter c JOIN manga m ON m.id=c.manga WHERE c.offline AND m.source!=0
                     AND CASE WHEN ?1 THEN c.location IS NOT NULL
                              WHEN ?2 IS NOT NULL THEN c.location IS NULL OR instr(c.location,?2)!=1
                              ELSE 1 END",
                    params![folder.is_none(), prefix],
                    |row| Ok((row.get(0)?, row.get::<_, i64>(1)?.max(0) as u64)),
                )?)
            })
        })
        .await
    }

    /// Bring saved chapters to the place the settings name now: inside the profile, or
    /// the reader's folder. A chapter leaves its old place only once the copy is whole.
    pub async fn relocate(
        &self,
        target: &Target,
        previous: Option<PathBuf>,
        ctl: &Ctl,
        step: Option<Step>,
    ) -> Result<MoveReport> {
        let chosen = target.clone();
        let chapters = self
            .disk(ctl, move |i| i.db.read(|db| saved(db, &chosen)))
            .await?;
        let total = chapters.len() as u32;
        let mut report = MoveReport::default();
        let previous = previous.map(Arc::<Path>::from);
        for (n, chapter) in chapters.into_iter().enumerate() {
            ctl.check()?;
            let _guard = self.guard(chapter);
            let inner = ctl.clone();
            let root = previous.clone();
            match self
                .disk(&settled(), move |i| {
                    let result = Ctl::in_job(inner.cancel.clone(), || {
                        move_one(i, chapter, root.as_deref(), &inner)
                    });
                    if let Err(e) = &result {
                        inner.check()?;
                        if e.message_key() == "error-download-place" {
                            let settings = (i.settings)();
                            let away = settings.downloads.folder.as_deref().is_some_and(|path| {
                                sumiya_files::documents(path)
                                    .is_some_and(|provider| provider.writable(path).is_err())
                            });
                            if !away {
                                return Err(e.clone().key("error-download-source"));
                            }
                        }
                    }
                    result
                })
                .await
            {
                Ok(true) => report.moved += 1,
                Ok(false) => report.skipped += 1,
                Err(e)
                    if e.is_cancelled()
                        || matches!(
                            e.message_key(),
                            "error-download-place" | "error-download-space"
                        ) =>
                {
                    return Err(e);
                }
                Err(e) => report.failed.push((chapter, e)),
            }
            if let Some(step) = &step {
                step(n as u32 + 1, total);
            }
        }
        Ok(report)
    }

    pub async fn usage(&self) -> Result<SpaceUsage> {
        self.disk(&Ctl::new(Priority::Thumbnail), |i| {
            let mut usage = i.db.read(|db| {
                let titles = db
                    .prepare_cached(
                        "SELECT m.id,m.title,sum(c.bytes),count(*) FROM chapter c JOIN manga m ON m.id=c.manga
                         WHERE c.offline AND m.source!=0 GROUP BY m.id ORDER BY 3 DESC,m.sort_key",
                    )?
                    .query_map([], |r| {
                        Ok(TitleSpace {
                            manga: MangaId(r.get(0)?),
                            title: r.get(1)?,
                            bytes: r.get::<_, i64>(2)? as u64,
                            chapters: r.get(3)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let sources = db
                    .prepare_cached(
                        "SELECT m.source,coalesce((SELECT name FROM source WHERE id=m.source),CAST(m.source AS TEXT)),
                            sum(c.bytes),count(*) FROM chapter c JOIN manga m ON m.id=c.manga
                         WHERE c.offline AND m.source!=0 GROUP BY m.source ORDER BY 3 DESC",
                    )?
                    .query_map([], |r| {
                        Ok(SourceSpace {
                            source: SourceId(r.get(0)?),
                            name: r.get(1)?,
                            bytes: r.get::<_, i64>(2)? as u64,
                            chapters: r.get(3)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(SpaceUsage {
                    bytes: titles.iter().map(|t| t.bytes).sum(),
                    chapters: titles.iter().map(|t| t.chapters).sum(),
                    titles,
                    sources,
                    free: None,
                })
            })?;
            usage.free = free_space(i).ok().flatten();
            Ok(usage)
        })
        .await
    }

    /// Bring the accounts in line with the disk: sizes nobody noted, pages left by
    /// version 0.2 or by a crash, folders of chapters that no longer exist.
    pub async fn reconcile(&self) -> Result<()> {
        self.reconcile_profile().await?;
        self.tidy_external().await
    }

    pub(crate) async fn reconcile_profile(&self) -> Result<()> {
        self.disk(&Ctl::new(Priority::Background), |i| {
            remove::recover(i, false)?;
            let unsized_rows: Vec<i64> = i.db.read(|db| {
                Ok(db
                    .prepare(
                        "SELECT id FROM chapter c WHERE offline AND bytes=0 AND location IS NULL
                         AND EXISTS(SELECT 1 FROM manga m WHERE m.id=c.manga AND m.source!=0)",
                    )?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })?;
            for id in unsized_rows {
                let bytes: u64 = saved_pages(&i.paths.chapter(ChapterId(id)))
                    .iter()
                    .map(|p| p.1)
                    .sum();
                i.db.write(|tx| {
                    tx.execute(
                        "UPDATE chapter SET bytes=? WHERE id=? AND offline",
                        params![bytes as i64, id],
                    )?;
                    Ok(())
                })?;
            }
            for item in fs::read_dir(i.paths.chapters()).into_iter().flatten().flatten() {
                let Some(id) = item.file_name().to_str().and_then(|n| n.parse::<i64>().ok()) else {
                    continue;
                };
                stale_copies(&item.path(), None);
                let row: Option<(bool, bool)> = i.db.read(|db| {
                    Ok(db
                        .prepare_cached(
                            "SELECT offline,EXISTS(SELECT 1 FROM cache_entry WHERE kind='online' AND key=CAST(chapter.id AS TEXT))
                             FROM chapter WHERE id=?",
                        )?
                        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                        .optional()?)
                })?;
                match row {
                    None => remove_pages(&item.path())?,
                    Some((false, false)) => fetch::account(i, ChapterId(id))?,
                    Some(_) => {}
                }
            }
            let tmp = i.paths.temp();
            if !tmp.is_symlink() {
                for item in fs::read_dir(tmp).into_iter().flatten().flatten().filter(old) {
                    if item.file_type()?.is_dir() {
                        let _ = fs::remove_dir_all(item.path());
                    } else if item.file_type()?.is_file()
                        && let Ok(file) = fs::File::options().read(true).write(true).open(item.path())
                        && file.try_lock().is_ok()
                    {
                        let _ = fs::remove_file(item.path());
                    }
                }
            }
            Ok(())
        })
        .await
    }

    pub(crate) async fn tidy_external(&self) -> Result<()> {
        self.disk(&Ctl::new(Priority::Background), |i| {
            remove::recover(i, true)?;
            if let Err(e) = sumiya_files::clear_transfers() {
                tracing::warn!("clearing interrupted document transfers: {e}");
            }
            let repairs = i.db.read(|db| {
                Ok(db.prepare(
                    "SELECT c.id, c.location FROM setting s JOIN chapter c
                     ON s.key='downloads/repair/'||c.id
                     WHERE s.key GLOB 'downloads/repair/*' AND c.location=json_extract(s.value,'$')"
                )?.query_map([], |r| Ok((ChapterId(r.get(0)?), r.get::<_, String>(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })?;
            for (chapter, path) in repairs {
                if crate::lock(&i.traffic).contains_key(&chapter) {
                    continue;
                }
                if let Err(e) = recover_repair(i, chapter, Path::new(&path)) {
                    tracing::warn!(chapter = chapter.0, "restoring an interrupted repair: {e}");
                }
            }
            let folders = i.db.read(|db| {
                let mut folders = std::collections::HashSet::new();
                let mut stmt = db.prepare(
                    "SELECT location FROM chapter WHERE offline AND location IS NOT NULL",
                )?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let location = Spot::outside(&row.get::<_, String>(0)?);
                    if let Some(parent) = location.location().and_then(Path::parent) {
                        folders.insert(parent.to_owned());
                    }
                    if let Spot::Folder(path) = location {
                        folders.insert(path);
                    }
                }
                Ok(folders)
            })?;
            for folder in &folders {
                if i.exec.stopping().is_cancelled() {
                    break;
                }
                stale_copies(folder, Some(&folders));
            }
            Ok(())
        })
        .await
    }

    /// Remove chapters read more than `days` ago. Bookmarked chapters, chapters with
    /// marked pages, and chapters that could not be fetched again always stay.
    pub async fn expire(&self, days: u16) -> Result<u32> {
        let me = self.clone();
        let before = Timestamp::now().0 - i64::from(days) * 86_400;
        self.0
            .exec
            .disk(&Ctl::new(Priority::Background), move || {
                let chapters = me.0.db.read(|db| {
                    Ok(db
                        .prepare(&format!("SELECT c.id FROM chapter c WHERE {OLD}"))?
                        .query_map([before], |r| Ok(ChapterId(r.get(0)?)))?
                        .collect::<rusqlite::Result<_>>()?)
                })?;
                me.remove_chapters(chapters, Some(before), None)
                    .map(|r| r.1)
            })
            .await
    }
}

/// Saved chapters of a target, in reading order.
pub(crate) fn saved(db: &Connection, target: &Target) -> Result<Vec<ChapterId>> {
    let collect = |sql: &str, id: i64| -> Result<Vec<ChapterId>> {
        Ok(db
            .prepare(sql)?
            .query_map([id], |r| Ok(ChapterId(r.get(0)?)))?
            .collect::<rusqlite::Result<_>>()?)
    };
    const FROM: &str = "SELECT c.id FROM chapter c JOIN manga m ON m.id=c.manga WHERE c.offline AND m.source!=0 AND ";
    const ORDER: &str = " ORDER BY m.sort_key,m.id,c.position DESC,c.id";
    match target {
        Target::Chapters(ids) => {
            let mut out = Vec::new();
            for id in ids {
                out.extend(collect(&format!("{FROM} c.id=?{ORDER}"), id.0)?);
            }
            Ok(out)
        }
        Target::Title(id) => collect(&format!("{FROM} m.id=?{ORDER}"), id.0),
        Target::Source(id) => collect(&format!("{FROM} m.source=?{ORDER}"), id.0),
        Target::All => collect(&format!("{FROM} ?=1{ORDER}"), 1),
    }
}

fn move_one(i: &Inner, chapter: ChapterId, previous: Option<&Path>, ctl: &Ctl) -> Result<bool> {
    let row = i.db.read(|db| placed(db, &i.paths, chapter))?;
    let settings = (i.settings)();
    let pages = row
        .pages
        .or_kind(ErrorKind::Corrupt, "the length of the chapter is unknown")?;
    ensure!(row.offline, NotFound, "chapter {chapter} is not saved");
    ensure!(
        (1..=MAX_PAGES).contains(&pages),
        Corrupt,
        "a chapter of {pages} pages"
    );
    let _old_grant = row.spot.location().and_then(sumiya_files::hold);
    let _new_grant = settings
        .downloads
        .folder
        .as_deref()
        .and_then(sumiya_files::hold);
    recover_chapter(i, chapter, &row.spot)?;
    let dir = i.paths.chapter(chapter);
    let (location, bytes, copy) = match &settings.downloads.folder {
        None => {
            if matches!(row.spot, Spot::Profile(_)) {
                return Ok(false);
            }
            ensure!(
                !dir.is_symlink() && !i.paths.chapters().is_symlink(),
                Conflict,
                "chapter folder is a link"
            );
            fs::create_dir_all(&dir)?;
            let stage = tempfile::Builder::new()
                .prefix(".sumiya-")
                .tempdir_in(&dir)?;
            let mut bytes = 0;
            each_page(&row.spot, pages, ctl, |n, raw| {
                let raw = raw?;
                check::complete(&raw, n)?;
                bytes += raw.len() as u64;
                let mut file = fs::File::create(page_file(stage.path(), n))?;
                file.write_all(&raw)?;
                file.sync_all()?;
                Ok(())
            })?;
            ctl.check()?;
            for n in 0..pages {
                fs::rename(page_file(stage.path(), n), page_file(&dir, n))?;
            }
            #[cfg(unix)]
            {
                fs::File::open(&dir)?.sync_all()?;
                fs::File::open(i.paths.chapters())?.sync_all()?;
            }
            (None, bytes, Spot::Profile(dir))
        }
        Some(folder) => {
            let document = sumiya_files::documents(folder).is_some();
            let inside = |path: &Path| {
                if document {
                    // The picker can return a new display name for the same grant.
                    return folder.parent().is_some_and(|tree| path.starts_with(tree));
                }
                if sumiya_files::documents(path).is_some() {
                    return false;
                }
                path.canonicalize()
                    .ok()
                    .zip(folder.canonicalize().ok())
                    .is_some_and(|(p, f)| p.starts_with(f))
            };
            match &row.spot {
                Spot::Archive(path) if (settings.downloads.as_cbz || document) && inside(path) => {
                    return Ok(false);
                }
                Spot::Folder(path) if !settings.downloads.as_cbz && inside(path) => {
                    return Ok(false);
                }
                _ => {}
            }
            let (path, bytes) = write_outside(i, chapter, &row.spot, pages, folder, true, ctl)?;
            let location = shown(&path);
            (Some(location.clone()), bytes, Spot::outside(&location))
        }
    };
    let old = row.spot;
    let changed = sumiya_files::finish(|| {
        i.db.write_durable(|tx| {
        Ok(tx.execute(
            "UPDATE chapter SET location=?2,bytes=?3 WHERE id=?1 AND offline AND location IS ?4 AND pages=?5
             AND NOT EXISTS(SELECT 1 FROM setting WHERE key='downloads/removing/'||?1)",
            params![chapter.0, location, bytes as i64, old.location().and_then(Path::to_str), pages],
        )?)
    })
    });
    match changed {
        Ok(1) => {
            if let Some(path) = old.location() {
                i.shelf.close(path);
            }
            if let Err(e) = remove_outside(&old, previous, pages) {
                tracing::warn!(chapter = chapter.0, "removing the previous copy: {e:#}");
            }
        }
        other => {
            // Another move may have made the shared profile folder current.
            if copy.location().is_some() {
                remove_outside(&copy, settings.downloads.folder.as_deref(), pages)?;
            }
            ensure!(other? == 1, Conflict, "the chapter changed meanwhile");
        }
    }
    Ok(true)
}
