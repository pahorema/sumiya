//! Where saved chapters live: numbered files inside the profile, or a folder of
//! pictures or a CBZ in a place chosen by the reader.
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
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};
use sumiya_core::{
    ChapterId, ContentKind, Context, Ctl, Error, ErrorKind, Event, MangaId, Paths, PreferenceScope,
    Preferences, Priority, Result, SourceId, Timestamp, ensure, text,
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
/// Numbered pages inside a folder of the profile, with their sizes.
pub(crate) fn saved_pages(dir: &Path) -> Vec<(u32, u64)> {
    let mut out: Vec<(u32, u64)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let index = name.to_str()?.strip_suffix(".img")?.parse().ok()?;
            let meta = e.metadata().ok()?;
            (meta.is_file() && index < MAX_PAGES).then_some((index, meta.len()))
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
    for (index, _) in saved_pages(dir) {
        gone(fs::remove_file(page_file(dir, index)))?;
    }
    let _ = fs::remove_dir(dir);
    Ok(())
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

/// The pictures of a chapter kept outside the profile, in reading order.
fn listed(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for item in fs::read_dir(folder)? {
        let path = item?.path();
        if is_page_name(&path.to_string_lossy()) && path.is_file() {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            files.push((text::natural_key(&name), path));
            ensure!(
                files.len() <= MAX_PAGES as usize,
                Corrupt,
                "too many pages in {}",
                folder.display()
            );
        }
    }
    files.sort_unstable();
    Ok(files.into_iter().map(|f| f.1).collect())
}
fn unreachable_place(path: &Path, e: &Error) -> Error {
    Error::new(ErrorKind::Storage, format!("{}: {e}", path.display()))
        .key("error-download-place")
        .arg("path", path.display())
}
pub(crate) fn page_at(i: &Inner, spot: &Spot, index: u32, ctl: &Ctl) -> Result<PageData> {
    match spot {
        Spot::Profile(dir) => Ok(PageData::File(page_file(dir, index))),
        Spot::Folder(path) | Spot::Archive(path) => {
            let book = i
                .shelf
                .open(path, ctl)
                .map_err(|e| unreachable_place(path, &e))?;
            ensure!(index < book.len(), NotFound, "page {index}");
            Ok(PageData::Bytes(book.page(index, ctl)?))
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
            // Our own names carry the page number, so a page taken away leaves a hole
            // instead of moving the ones after it.
            let files = listed(dir).unwrap_or_default();
            let numbered: Vec<Option<u32>> = files
                .iter()
                .map(|f| f.file_stem()?.to_str()?.parse::<u32>().ok()?.checked_sub(1))
                .collect();
            let ours = numbered.iter().all(Option::is_some);
            for n in 0..pages {
                ctl.check()?;
                let at = if ours {
                    numbered.iter().position(|k| *k == Some(n))
                } else {
                    Some(n as usize).filter(|n| *n < files.len())
                };
                visit(
                    n,
                    at.map_or_else(|| Err(absent(n)), |at| read_page(&files[at])),
                )?;
            }
        }
        Spot::Archive(path) => {
            let book = Book::open_with(path, ctl).ok();
            for n in 0..pages {
                ctl.check()?;
                visit(
                    n,
                    match &book {
                        Some(book) if n < book.len() => book.page(n, ctl),
                        _ => Err(absent(n)),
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

/// Write a chapter into the reader's folder and return where it went and its size.
/// Nothing is visible under its final name until it is complete.
fn write_outside(
    i: &Inner,
    chapter: ChapterId,
    from: &Spot,
    pages: u32,
    folder: &Path,
    exact: Option<&Path>,
    ctl: &Ctl,
) -> Result<(PathBuf, u64)> {
    let settings = (i.settings)();
    let facts = i.db.read(|db| facts(db, chapter))?;
    let info = describe(&facts, &reading_preferences(i, &facts)?, pages);
    let as_cbz = exact.map_or(settings.downloads.as_cbz, |p| {
        matches!(Spot::outside(&p.to_string_lossy()), Spot::Archive(_))
    });
    let wanted = match exact {
        Some(path) => path.to_owned(),
        None => {
            let parts = names::expand(&settings.downloads.name_pattern, &facts.names);
            names::fit(folder, &parts)
                .iter()
                .fold(folder.to_owned(), |p, part| p.join(part))
        }
    };
    let parent = wanted
        .parent()
        .or_kind(ErrorKind::Invalid, "a chapter needs a folder")?;
    fs::create_dir_all(parent).map_err(|e| unreachable_place(parent, &e.into()))?;
    let parent = parent.canonicalize()?;
    let name = wanted
        .file_name()
        .or_kind(ErrorKind::Invalid, "a chapter needs a name")?
        .to_string_lossy()
        .into_owned();
    let place = |n: u32| {
        if exact.is_some() {
            return parent.join(&name);
        }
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
        for n in 1..1000 {
            let path = place(n);
            if exact.is_none() && path.exists() {
                continue;
            }
            let written = match from {
                Spot::Profile(dir) => write_cbz(
                    &path,
                    (0..pages).map(|n| read_page(&page_file(dir, n))),
                    Some(&info),
                    exact.is_some(),
                    ctl,
                ),
                Spot::Folder(old) | Spot::Archive(old) => {
                    let book = Book::open_with(old, ctl)?;
                    whole(&book, pages)?;
                    write_cbz(
                        &path,
                        (0..pages).map(|n| book.page(n, ctl)),
                        Some(&info),
                        exact.is_some(),
                        ctl,
                    )
                }
            };
            match written {
                Ok(book) => return Ok((book.path, book.bytes)),
                // Someone took the name while we were writing.
                Err(e) if e.kind() == ErrorKind::Conflict && exact.is_none() => {}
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
            let kind = check::check(&raw)?.format.extension();
            bytes += raw.len() as u64;
            fs::write(temp.path().join(format!("{:04}.{kind}", n + 1)), &raw)?;
            Ok(())
        })?;
        fs::write(temp.path().join("ComicInfo.xml"), info.to_xml())?;
        if let Some(path) = exact {
            remove_outside(&Spot::Folder(path.to_owned()), None)?;
        }
        for n in 1..1000 {
            let path = place(n);
            if path.exists() {
                ensure!(
                    exact.is_none(),
                    Conflict,
                    "{} holds other files",
                    path.display()
                );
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

fn whole(book: &Book, pages: u32) -> Result<()> {
    ensure!(
        book.len() == pages,
        Corrupt,
        "{} pages where {pages} were saved",
        book.len()
    );
    Ok(())
}

/// Delete a chapter kept outside the profile, and the folders it leaves empty below
/// `root`. Only files with names we give are touched.
fn remove_outside(spot: &Spot, root: Option<&Path>) -> Result<()> {
    let path = match spot {
        Spot::Profile(dir) => return remove_pages(dir),
        Spot::Archive(path) => {
            gone(fs::remove_file(path))?;
            path
        }
        Spot::Folder(dir) => {
            if dir.is_symlink() {
                return Ok(());
            }
            for item in fs::read_dir(dir).into_iter().flatten().flatten() {
                let name = item.file_name().to_string_lossy().into_owned();
                let ours = name == "ComicInfo.xml"
                    || is_page_name(&name)
                        && name
                            .split('.')
                            .next()
                            .is_some_and(|s| s.len() >= 4 && s.bytes().all(|b| b.is_ascii_digit()));
                if ours && item.file_type().is_ok_and(|t| t.is_file()) {
                    gone(fs::remove_file(item.path()))?;
                }
            }
            let _ = fs::remove_dir(dir);
            dir
        }
    };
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
    Ok(())
}
/// The verbatim prefix of long paths confuses other programs and people.
fn shown(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}");
    }
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

/// Turn the pages a finished job collected into a saved chapter.
pub(crate) fn publish(i: &Inner, chapter: ChapterId, owner: &str, ctl: &Ctl) -> Result<(u32, u64)> {
    let row = i.db.read(|db| placed(db, &i.paths, chapter))?;
    let pages = row
        .pages
        .or_kind(ErrorKind::Internal, "a finished chapter has a length")?;
    let dir = i.paths.chapter(chapter);
    let mut bytes = 0;
    for n in 0..pages {
        bytes += page_file(&dir, n).metadata()?.len();
    }
    let folder = (i.settings)().downloads.folder.clone();
    let outside = match &folder {
        Some(folder) => Some(write_outside(
            i,
            chapter,
            &Spot::Profile(dir.clone()),
            pages,
            folder,
            None,
            ctl,
        )?),
        None => None,
    };
    let (location, bytes) = match &outside {
        Some((path, size)) => (Some(shown(path)), *size),
        None => (None, bytes),
    };
    let kept = i.db.write(|tx| {
        let changed = tx.execute(
            "UPDATE chapter SET offline=1,bytes=?2,location=?3 WHERE id=?1
             AND EXISTS(SELECT 1 FROM download WHERE chapter=?1 AND owner=?4 AND state='active')",
            params![chapter.0, bytes as i64, location, owner],
        )?;
        ensure!(changed == 1, Cancelled, "the download was taken away");
        forget_cache(tx, chapter)
    });
    if let Err(e) = kept {
        if let Some((path, _)) = &outside {
            remove_outside(&Spot::outside(&shown(path)), folder.as_deref())?;
        }
        return Err(e);
    }
    if outside.is_some() {
        remove_pages(&dir)?;
    }
    Ok((pages, bytes))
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
fn examine(i: &Inner, chapter: ChapterId, ctl: &Ctl) -> Result<(ChapterHealth, Placed)> {
    let row = i.db.read(|db| placed(db, &i.paths, chapter))?;
    ensure!(
        !row.source.is_local(),
        Unsupported,
        "a local chapter was not downloaded"
    );
    ensure!(row.offline, NotFound, "chapter {chapter} is not saved");
    let mut health = ChapterHealth {
        pages: row.pages.unwrap_or(0),
        ..ChapterHealth::default()
    };
    each_page(&row.spot, health.pages, ctl, |n, raw| {
        match raw {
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
pub(crate) fn free_space(i: &Inner) -> Option<u64> {
    let mut places = vec![i.paths.root().to_owned()];
    places.extend((i.settings)().downloads.folder.clone());
    places
        .iter()
        .filter_map(|p| {
            let existing = p.ancestors().find(|a| a.is_dir())?;
            fs4::available_space(existing).ok()
        })
        .min()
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

impl Downloads {
    /// Look at every page of a saved chapter.
    pub async fn verify(&self, chapter: ChapterId, ctl: &Ctl) -> Result<ChapterHealth> {
        let inner = ctl.clone();
        self.disk(ctl, move |i| Ok(examine(i, chapter, &inner)?.0))
            .await
    }

    /// Fetch again only what is missing or damaged. Returns the state found before.
    pub async fn repair(&self, chapter: ChapterId, ctl: &Ctl) -> Result<ChapterHealth> {
        let (inner, bad) = (ctl.clone(), ctl.clone());
        let (health, row) = self.disk(ctl, move |i| examine(i, chapter, &inner)).await?;
        if health.is_sound() {
            return Ok(health);
        }
        ensure!(
            health.pages > 0,
            Corrupt,
            "the length of the chapter is unknown"
        );
        let _guard = self.guard(chapter);
        let pages = health.pages;
        let found = health.clone();
        let spot = row.spot.clone();
        self.disk(ctl, move |i| {
            // Gather what is good inside the profile, where new pages arrive.
            let dir = i.paths.chapter(chapter);
            fs::create_dir_all(&dir)?;
            if let Spot::Profile(dir) = &spot {
                for n in &found.damaged {
                    gone(fs::remove_file(page_file(dir, *n)))?;
                }
                return Ok(());
            }
            each_page(&spot, pages, &bad, |n, raw| {
                if !found.missing.contains(&n) && !found.damaged.contains(&n) {
                    fs::write(page_file(&dir, n), &*raw?)?;
                }
                Ok(())
            })
        })
        .await?;
        let mut wanted: Vec<u32> = [health.missing.as_slice(), &health.damaged].concat();
        wanted.sort_unstable();
        for run in wanted.chunk_by(|a, b| b - a == 1) {
            for part in run.chunks(8) {
                self.obtain(chapter, part[0], part.len() as u32, ctl)
                    .await?;
            }
        }
        let inner = ctl.clone();
        self.disk(ctl, move |i| {
            let dir = i.paths.chapter(chapter);
            let bytes = match &row.spot {
                Spot::Profile(dir) => saved_pages(dir).iter().map(|p| p.1).sum(),
                Spot::Folder(path) | Spot::Archive(path) => {
                    let (_, bytes) = write_outside(
                        i,
                        chapter,
                        &Spot::Profile(dir.clone()),
                        pages,
                        path.parent().unwrap_or(path),
                        Some(path),
                        &inner,
                    )?;
                    remove_pages(&dir)?;
                    bytes
                }
            };
            i.db.write(|tx| {
                tx.execute(
                    "UPDATE chapter SET bytes=? WHERE id=?",
                    params![bytes as i64, chapter.0],
                )?;
                Ok(())
            })
        })
        .await?;
        self.0.exec.emit(Event::Chapters(row.manga, vec![chapter]));
        Ok(health)
    }

    /// Forget saved chapters and take their files away. Reading progress stays.
    pub async fn delete(&self, chapters: &[ChapterId]) -> Result<u64> {
        self.stop_jobs(chapters);
        let chapters = chapters.to_vec();
        let (freed, touched) = self
            .disk(&settled(), move |i| {
                let root = (i.settings)().downloads.folder.clone();
                let mut freed = 0;
                let mut touched: Vec<(MangaId, ChapterId)> = Vec::new();
                for chapter in chapters {
                    let row = match i.db.read(|db| placed(db, &i.paths, chapter)) {
                        Ok(row) if !row.source.is_local() => row,
                        Ok(_) => continue,
                        Err(e) if e.kind() == ErrorKind::NotFound => continue,
                        Err(e) => return Err(e),
                    };
                    freed += i.db.write(|tx| {
                        let bytes: i64 = tx.query_row(
                            "SELECT bytes FROM chapter WHERE id=?",
                            [chapter.0],
                            |r| r.get(0),
                        )?;
                        tx.execute(
                            "UPDATE chapter SET offline=0,bytes=0,location=NULL WHERE id=?",
                            [chapter.0],
                        )?;
                        tx.execute("DELETE FROM download WHERE chapter=?", [chapter.0])?;
                        forget_cache(tx, chapter)?;
                        Ok(bytes as u64)
                    })?;
                    remove_outside(&row.spot, root.as_deref())?;
                    remove_pages(&i.paths.chapter(chapter))?;
                    touched.push((row.manga, chapter));
                }
                Ok((freed, touched))
            })
            .await?;
        self.changed(&touched);
        self.0.exec.emit(Event::Queue);
        Ok(freed)
    }

    /// Bring saved chapters to the place the settings name now: inside the profile, or
    /// the reader's folder. A chapter leaves its old place only once the copy is whole.
    pub async fn relocate(
        &self,
        target: &Target,
        ctl: &Ctl,
        step: Option<Step>,
    ) -> Result<MoveReport> {
        let chosen = target.clone();
        let chapters = self
            .disk(ctl, move |i| i.db.read(|db| saved(db, &chosen)))
            .await?;
        let total = chapters.len() as u32;
        let mut report = MoveReport::default();
        for (n, chapter) in chapters.into_iter().enumerate() {
            ctl.check()?;
            let _guard = self.guard(chapter);
            let inner = ctl.clone();
            match self.disk(ctl, move |i| move_one(i, chapter, &inner)).await {
                Ok(true) => report.moved += 1,
                Ok(false) => report.skipped += 1,
                Err(e) if e.is_cancelled() => return Err(e),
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
            usage.free = free_space(i);
            Ok(usage)
        })
        .await
    }

    /// Bring the accounts in line with the disk: sizes nobody noted, pages left by
    /// version 0.2 or by a crash, folders of chapters that no longer exist.
    pub async fn reconcile(&self) -> Result<()> {
        self.disk(&Ctl::new(Priority::Background), |i| {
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
            // Requests interrupted by a crash leave their working folders behind.
            for item in fs::read_dir(i.paths.temp()).into_iter().flatten().flatten() {
                let old = item
                    .metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 86_400));
                if old && item.file_name().to_string_lossy().starts_with("pages-") {
                    let _ = fs::remove_dir_all(item.path());
                }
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
        let (removed, touched) = self
            .disk(&Ctl::new(Priority::Background), move |i| {
                const OLD: &str = "c.finished AND c.offline AND NOT c.bookmark AND c.visited<=?1
                    AND NOT EXISTS(SELECT 1 FROM page_mark p WHERE p.chapter=c.id)
                    AND NOT EXISTS(SELECT 1 FROM download d WHERE d.chapter=c.id AND d.state!='done')
                    AND EXISTS(SELECT 1 FROM manga m JOIN install n ON n.package=m.package WHERE m.id=c.manga)";
                let rows: Vec<i64> = i.db.read(|db| {
                    Ok(db
                        .prepare(&format!("SELECT c.id FROM chapter c WHERE {OLD}"))?
                        .query_map([before], |r| r.get(0))?
                        .collect::<rusqlite::Result<_>>()?)
                })?;
                let root = (i.settings)().downloads.folder.clone();
                let mut touched = Vec::new();
                for id in rows {
                    let chapter = ChapterId(id);
                    if me.is_open(chapter) {
                        continue;
                    }
                    let row = i.db.read(|db| placed(db, &i.paths, chapter))?;
                    // Everything is checked again in the same breath as the change.
                    let taken = i.db.write(|tx| {
                        let n = tx.execute(
                            &format!("UPDATE chapter AS c SET offline=0,bytes=0,location=NULL WHERE c.id=?2 AND {OLD}"),
                            params![before, id],
                        )?;
                        if n == 1 {
                            tx.execute("DELETE FROM download WHERE chapter=? AND state='done'", [id])?;
                        }
                        Ok(n == 1)
                    })?;
                    if taken {
                        remove_outside(&row.spot, root.as_deref())?;
                        touched.push((row.manga, chapter));
                    }
                }
                Ok((touched.len() as u32, touched))
            })
            .await?;
        if removed > 0 {
            self.changed(&touched);
            self.0.exec.emit(Event::Queue);
        }
        Ok(removed)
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

fn move_one(i: &Inner, chapter: ChapterId, ctl: &Ctl) -> Result<bool> {
    let row = i.db.read(|db| placed(db, &i.paths, chapter))?;
    let settings = (i.settings)();
    let pages = row
        .pages
        .or_kind(ErrorKind::Corrupt, "the length of the chapter is unknown")?;
    let dir = i.paths.chapter(chapter);
    let (location, bytes, copy) = match &settings.downloads.folder {
        None => {
            if matches!(row.spot, Spot::Profile(_)) {
                return Ok(false);
            }
            fs::create_dir_all(&dir)?;
            let mut bytes = 0;
            each_page(&row.spot, pages, ctl, |n, raw| {
                let raw = raw?;
                ensure!(check::check(&raw)?.whole, Corrupt, "page {n} is damaged");
                bytes += raw.len() as u64;
                fs::write(page_file(&dir, n), &*raw)?;
                Ok(())
            })?;
            (None, bytes, Spot::Profile(dir))
        }
        Some(folder) => {
            let inside = |path: &Path| {
                path.canonicalize()
                    .ok()
                    .zip(folder.canonicalize().ok())
                    .is_some_and(|(p, f)| p.starts_with(f))
            };
            match &row.spot {
                Spot::Archive(path) if settings.downloads.as_cbz && inside(path) => {
                    return Ok(false);
                }
                Spot::Folder(path) if !settings.downloads.as_cbz && inside(path) => {
                    return Ok(false);
                }
                _ => {}
            }
            let (path, bytes) = write_outside(i, chapter, &row.spot, pages, folder, None, ctl)?;
            let location = shown(&path);
            (Some(location.clone()), bytes, Spot::outside(&location))
        }
    };
    let old = row.spot;
    let changed = i.db.write(|tx| {
        Ok(tx.execute(
            "UPDATE chapter SET location=?2,bytes=?3 WHERE id=?1 AND offline",
            params![chapter.0, location, bytes as i64],
        )?)
    });
    match changed {
        Ok(1) => remove_outside(&old, None)?,
        other => {
            remove_outside(&copy, None)?;
            ensure!(other? == 1, Conflict, "the chapter was deleted meanwhile");
        }
    }
    Ok(true)
}
