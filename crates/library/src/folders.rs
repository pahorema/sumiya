//! The reader's own books: folders that are watched, and files opened one at a time.
//!
//! A folder of archives is a title with one chapter per archive; an archive on its own
//! is a title with one chapter. Files are recognised by their fingerprint when they are
//! moved or renamed, so what was read stays with them. Nothing here ever writes to or
//! deletes a file of the reader.
use crate::{
    Library,
    chapters::load_chapter,
    edit::{self, FieldEdit},
    progress::recount,
    row,
    titles::{self, NewTitle},
    works,
};
use std::{
    cmp::Ordering,
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
};
use sumiya_core::{
    Chapter, ChapterId, ContentKind, Error, ErrorKind, Event, MangaId, PackageName, Result, RootId,
    SourceId, Timestamp, ensure, text,
};
use sumiya_database::{Connection, OptionalExtension, Transaction, params};

/// A reasonable number of books for one call of [`Library::import_books`]: the
/// database is free for others between two calls.
pub const SCAN_BATCH: usize = 200;

/// A book found on disk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalBook {
    /// Absolute.
    pub path: PathBuf,
    pub size: u64,
    /// As the scanner measures it; only compared with itself.
    pub modified: i64,
    /// Says that two files have the same content. Empty when it was not computed.
    pub fingerprint: String,
    /// Where the scanner found this file before, when it noticed a move itself.
    pub moved_from: Option<PathBuf>,
    /// What makes this book part of a series: its folder, or any other path that stays
    /// the same from one scan to the next. Nothing for a book on its own.
    pub series: Option<PathBuf>,
    pub series_title: Option<String>,
    pub title: String,
    pub number: Option<f64>,
    pub volume: Option<f64>,
    pub pages: Option<u32>,
    pub info: Option<LocalInfo>,
}
/// What the file says about itself, such as its ComicInfo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalInfo {
    pub series: Option<String>,
    /// The title of this volume or chapter.
    pub title: Option<String>,
    pub summary: Option<String>,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub genres: Vec<String>,
    pub publisher: Option<String>,
    /// BCP 47.
    pub language: Option<String>,
    pub year: Option<i32>,
    pub kind: ContentKind,
    /// The group that made this release.
    pub scanlator: Option<String>,
}
impl LocalBook {
    /// What can be told from the name and the size of a file or folder.
    pub fn from_path(path: &Path) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let meta = std::fs::metadata(&path).map_err(|e| {
            Error::from(e)
                .key("error-file-missing")
                .arg("path", path.display())
        })?;
        let name = if meta.is_dir() {
            path.file_name()
        } else {
            path.file_stem()
        };
        let title = name
            .map(|n| n.to_string_lossy().trim().to_owned())
            .filter(|n| !n.is_empty());
        let title = title.unwrap_or_else(|| path.display().to_string());
        Ok(Self {
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
            number: text::chapter_number(&title),
            volume: text::volume_number(&title),
            title,
            path,
            ..Self::default()
        })
    }
}

/// A folder the library follows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub id: RootId,
    pub path: PathBuf,
    pub enabled: bool,
    pub scanned: Option<Timestamp>,
    pub books: u32,
    /// Books that were not there at the last look.
    pub missing: u32,
}
/// What the scanner may skip when size and time did not change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownFile {
    pub path: PathBuf,
    pub size: u64,
    pub modified: i64,
    pub fingerprint: String,
    pub missing: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Import {
    pub titles: Vec<MangaId>,
    pub added: u32,
    pub moved: u32,
    pub updated: u32,
    /// Books whose path is not valid text.
    pub skipped: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opened {
    pub manga: MangaId,
    pub chapter: ChapterId,
}

fn key(path: &Path) -> Option<&str> {
    path.to_str().filter(|p| !p.is_empty())
}
/// A path without a slash at its end, except for the root of a drive.
fn normal(path: &Path) -> Result<PathBuf> {
    Ok(std::path::absolute(path)?.components().collect())
}
/// The same for every way of writing a path. Only Windows takes two that differ in case for
/// one.
fn folded(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}
fn same_path(a: &str, b: &str) -> bool {
    a == b || cfg!(windows) && a.eq_ignore_ascii_case(b)
}
fn inside(path: &Path, folder: &Path) -> bool {
    let folded = |p: &Path| PathBuf::from(folded(&p.to_string_lossy()));
    folded(path).starts_with(folded(folder))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Same,
    Added,
    Moved,
    Updated,
}
struct Placed {
    manga: MangaId,
    chapter: ChapterId,
    outcome: Outcome,
}

fn local_title(db: &Connection, url: &str) -> Result<Option<MangaId>> {
    Ok(db
        .prepare_cached("SELECT id FROM manga WHERE package='local' AND source=0 AND url=?")?
        .query_row([url], |r| r.get(0).map(MangaId))
        .optional()?)
}
fn file_at(db: &Connection, path: &str) -> Result<Option<(ChapterId, String)>> {
    // Match the partial Windows index without folding Unix paths in a shared profile.
    let sql = if cfg!(windows) {
        "SELECT chapter,path FROM local_file WHERE path=? COLLATE NOCASE AND path NOT GLOB '/*'"
    } else {
        "SELECT chapter,path FROM local_file WHERE path=?"
    };
    Ok(db
        .prepare_cached(sql)?
        .query_row([path], |r| Ok((ChapterId(r.get(0)?), r.get(1)?)))
        .optional()?)
}
/// The chapter this file already is, and the path it was known by.
fn recognise(db: &Connection, book: &LocalBook, path: &str) -> Result<Option<(ChapterId, String)>> {
    if let Some(same) = file_at(db, path)? {
        return Ok(Some(same));
    }
    // Books from version 0.2, which kept no list of files.
    let plain = db
        .prepare_cached(
            "SELECT c.id FROM manga m JOIN chapter c ON c.manga=m.id
             WHERE m.package='local' AND m.source=0 AND m.url=?1 AND c.url=?1",
        )?
        .query_row([path], |r| r.get(0).map(ChapterId))
        .optional()?;
    if let Some(id) = plain {
        return Ok(Some((id, path.to_owned())));
    }
    if let Some(old) = book.moved_from.as_deref().and_then(key)
        && let Some(moved) = file_at(db, old)?
    {
        return Ok(Some(moved));
    }
    if book.fingerprint.is_empty() {
        return Ok(None);
    }
    let twins: Vec<(ChapterId, String)> = row::collect(
        db,
        "SELECT chapter,path FROM local_file WHERE fingerprint=? AND size=? ORDER BY missing DESC",
        params![book.fingerprint, i64::try_from(book.size)?],
        |r| Ok((ChapterId(r.get(0)?), r.get(1)?)),
    )?;
    // The same content somewhere else is a copy while the other one is still there.
    Ok(twins.into_iter().find(|(_, old)| !Path::new(old).exists()))
}

fn details(book: &LocalBook) -> Vec<FieldEdit> {
    let Some(info) = &book.info else {
        return Vec::new();
    };
    let kind = match info.kind {
        ContentKind::Unknown => titles::guess_kind(&info.genres, info.language.as_deref()),
        kind => kind,
    };
    vec![
        FieldEdit::Author(info.author.clone()),
        FieldEdit::Artist(info.artist.clone()),
        FieldEdit::Description(info.summary.clone()),
        FieldEdit::Genres(info.genres.clone()),
        FieldEdit::Kind(kind),
        FieldEdit::Language(info.language.clone()),
        FieldEdit::Year(info.year),
        FieldEdit::Publisher(info.publisher.clone()),
    ]
}
fn title_name(book: &LocalBook) -> String {
    let said = book.info.as_ref().and_then(|i| i.series.as_deref());
    let named = book
        .series_title
        .as_deref()
        .or(said)
        .and_then(|s| row::clip(s, edit::TITLE_CHARS));
    match (&book.series, named) {
        (_, Some(name)) => name,
        (Some(folder), None) => folder.file_name().map_or_else(
            || folder.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        ),
        (None, None) => book.title.clone(),
    }
}

/// Put one book in its place. `keep` decides whether a new title joins the library.
fn place(
    tx: &Transaction<'_>,
    root: Option<RootId>,
    book: &LocalBook,
    path: &str,
    keep: bool,
) -> Result<Placed> {
    let home = book.series.as_deref().and_then(key).unwrap_or(path);
    let known = recognise(tx, book, path)?;
    let mut outcome = Outcome::Added;
    let now = Timestamp::now();
    let mut manga = local_title(tx, home)?;
    if let Some((id, old)) = &known {
        let was = load_chapter(tx, *id)?;
        outcome = if same_path(old, path) {
            Outcome::Same
        } else {
            Outcome::Moved
        };
        if manga != Some(was.manga) {
            let title = row::load_manga(tx, was.manga)?;
            // When nothing is left where the others were, the whole series was renamed
            // and the title goes along with it.
            let others = row::load_chapters(tx, title.id)?;
            let alone = others
                .iter()
                .all(|c| c.id == *id || !Path::new(&c.url).exists());
            if manga.is_none() && alone {
                row::execute(
                    tx,
                    "UPDATE manga SET url=? WHERE id=?",
                    &[&home, &title.id.0],
                )?;
                edit::accept(tx, &title, vec![FieldEdit::Title(title_name(book))])?;
                manga = Some(title.id);
            }
        }
    }
    if keep && let (Some((id, _)), Some(manga)) = (&known, manga) {
        // A book that was only opened by hand now lies in a folder of the library.
        row::execute(
            tx,
            "UPDATE manga SET favorite=1,added=coalesce(added,?) WHERE id=? AND NOT favorite
             AND NOT EXISTS(SELECT 1 FROM local_file WHERE chapter=? AND root IS NOT NULL)",
            &[&now.0, &manga.0, &id.0],
        )?;
    }
    let created = manga.is_none();
    let manga = match manga {
        Some(id) => id,
        None => {
            let mut fields = details(book);
            fields.push(FieldEdit::Title(title_name(book)));
            let id = titles::insert(
                tx,
                &NewTitle {
                    package: PackageName::LOCAL,
                    source: SourceId::LOCAL,
                    url: home,
                    cover: None,
                    memo: None,
                },
                fields,
            )?;
            if keep {
                row::execute(
                    tx,
                    "UPDATE manga SET favorite=1,added=? WHERE id=?",
                    &[&now.0, &id.0],
                )?;
            }
            row::execute(
                tx,
                "UPDATE manga SET refreshed=? WHERE id=?",
                &[&now.0, &id.0],
            )?;
            id
        }
    };
    let title = book
        .info
        .as_ref()
        .and_then(|i| i.title.as_deref())
        .and_then(|t| row::clip(t, edit::TITLE_CHARS))
        .unwrap_or_else(|| book.title.clone());
    let scanlator = book
        .info
        .as_ref()
        .and_then(|i| i.scanlator.as_deref())
        .and_then(|s| row::clip(s, 300));
    let chapter = if let Some((id, _)) = known {
        let was = load_chapter(tx, id)?;
        if was.manga != manga {
            row::execute(
                tx,
                "UPDATE chapter SET manga=? WHERE id=?",
                &[&manga.0, &id.0],
            )?;
            recount(tx, manga)?;
            recount(tx, was.manga)?;
            if row::load_chapters(tx, was.manga)?.is_empty() {
                works::hand_over(tx, was.manga, manga)?;
                titles::delete(tx, was.manga)?;
            }
            if outcome == Outcome::Same {
                outcome = Outcome::Updated;
            }
        }
        let same = was.url == path
            && was.title == title
            && was.number == book.number
            && was.volume == book.volume
            && was.offline
            && (book.pages.is_none() || was.pages == book.pages)
            && was.scanlator == scanlator;
        if !same {
            row::execute(
                tx,
                "UPDATE chapter SET url=?,title=?,number=?,volume=?,scanlator=?,pages=coalesce(?,pages),bytes=?,offline=1
                 WHERE id=?",
                &[
                    &path,
                    &title,
                    &book.number,
                    &book.volume,
                    &scanlator,
                    &book.pages,
                    &i64::try_from(book.size)?,
                    &id.0,
                ],
            )?;
            if outcome == Outcome::Same {
                outcome = Outcome::Updated;
            }
        }
        id
    } else {
        tx
            .prepare_cached(
                "INSERT INTO chapter(manga,url,title,number,volume,scanlator,pages,bytes,offline,uploaded,fetched,position)
                 VALUES(?,?,?,?,?,?,?,?,1,?,?,-1) RETURNING id",
            )?
            .query_row(
                params![
                    manga.0,
                    path,
                    title,
                    book.number,
                    book.volume,
                    scanlator,
                    book.pages,
                    i64::try_from(book.size)?,
                    file_time(&book.path),
                    (!created).then_some(now.0)
                ],
                |r| r.get(0).map(ChapterId),
            )?
    };
    if outcome == Outcome::Moved {
        row::execute(tx, "DELETE FROM local_file WHERE chapter=?", &[&chapter.0])?;
    }
    row::execute(
        tx,
        "INSERT INTO local_file(path,chapter,root,size,modified,fingerprint) VALUES(?,?,?,?,?,?)
         ON CONFLICT DO UPDATE SET path=excluded.path,chapter=excluded.chapter,root=coalesce(excluded.root,root),size=excluded.size,
           modified=excluded.modified,missing=0,
           fingerprint=iif(excluded.fingerprint='' AND size=excluded.size AND modified=excluded.modified,fingerprint,
             excluded.fingerprint)",
        &[
            &path,
            &chapter.0,
            &root.map(|r| r.0),
            &i64::try_from(book.size)?,
            &book.modified,
            &book.fingerprint,
        ],
    )?;
    Ok(Placed {
        manga,
        chapter,
        outcome,
    })
}
fn file_time(path: &Path) -> Option<i64> {
    let time = std::fs::metadata(path).ok()?.modified().ok()?;
    i64::try_from(time.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs()).ok()
}

/// Put the chapters of a local title in order, and take its description from the first.
fn arrange(tx: &Transaction<'_>, id: MangaId, batch: &[(ChapterId, &LocalBook)]) -> Result<bool> {
    let mut list = row::load_chapters(tx, id)?;
    if list.is_empty() {
        return Ok(false);
    }
    // Volumes and chapters are two different counts: follow the one most books have.
    let by_volume = list.iter().filter(|c| c.volume.is_some()).count() * 2 >= list.len();
    if by_volume {
        list.sort_by(compare_with(|c| c.volume.or(c.number)));
    } else {
        list.sort_by(compare_with(|c| c.number.or(c.volume)));
    }
    let count = list.len() as i64;
    let mut changed = false;
    for (i, c) in list.iter().enumerate() {
        let position = count - 1 - i as i64;
        if c.position != position {
            changed = true;
            row::execute(
                tx,
                "UPDATE chapter SET position=? WHERE id=?",
                &[&position, &c.id.0],
            )?;
        }
    }
    let now = row::load_manga(tx, id)?;
    if let Some((_, book)) = batch.iter().find(|(c, _)| *c == list[0].id) {
        let mut fields = details(book);
        fields.push(FieldEdit::Title(title_name(book)));
        changed |= edit::accept(tx, &now, fields)?;
    } else if let Some((_, book)) = batch.iter().find(|(_, b)| b.info.is_some()) {
        // Any volume can fill what the first one does not say.
        let blank = |e: &FieldEdit| {
            let current = FieldEdit::current(&now, e.field());
            matches!(
                current,
                FieldEdit::Author(None)
                    | FieldEdit::Artist(None)
                    | FieldEdit::Description(None)
                    | FieldEdit::Language(None)
                    | FieldEdit::Publisher(None)
                    | FieldEdit::Kind(ContentKind::Unknown)
            ) || matches!(&current, FieldEdit::Genres(g) if g.is_empty())
        };
        changed |= edit::accept(tx, &now, details(book).into_iter().filter(blank).collect())?;
    }
    Ok(changed)
}
fn compare_with(main: impl Fn(&Chapter) -> Option<f64>) -> impl Fn(&Chapter, &Chapter) -> Ordering {
    move |a, b| match (main(a), main(b)) {
        (Some(x), Some(y)) => x.total_cmp(&y).then_with(|| {
            let second = |c: &Chapter| c.number.unwrap_or(f64::NEG_INFINITY);
            second(a)
                .total_cmp(&second(b))
                .then_with(|| text::natural_key(&a.url).cmp(&text::natural_key(&b.url)))
        }),
        // Extras without any number come after the numbered books.
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => text::natural_key(&a.url).cmp(&text::natural_key(&b.url)),
    }
}

impl Library {
    pub fn roots(&self) -> Result<Vec<Root>> {
        self.read(|db| {
            row::collect(
                db,
                "SELECT r.id,r.path,r.enabled,r.scanned,count(f.path),coalesce(sum(f.missing),0) FROM library_root r
                 LEFT JOIN local_file f ON f.root=r.id GROUP BY r.id ORDER BY r.path COLLATE NOCASE,r.path",
                [],
                |r| {
                    Ok(Root {
                        id: RootId(r.get(0)?),
                        path: PathBuf::from(r.get::<_, String>(1)?),
                        enabled: r.get(2)?,
                        scanned: row::time(r, 3)?,
                        books: r.get(4)?,
                        missing: r.get(5)?,
                    })
                },
            )
        })
    }
    /// Follow a folder. One inside a folder already followed is refused; one that
    /// contains others takes their place.
    pub fn add_root(&self, path: &Path) -> Result<RootId> {
        let path = normal(path)?;
        ensure!(
            path.is_dir(),
            NotFound,
            "{} is not a folder",
            path.display()
        );
        let name = key(&path)
            .ok_or_else(|| Error::new(ErrorKind::Invalid, "the path is not valid text"))?;
        let id = self.write(|tx| {
            let known = row::collect(tx, "SELECT id,path FROM library_root", [], |r| {
                Ok((RootId(r.get(0)?), PathBuf::from(r.get::<_, String>(1)?)))
            })?;
            if let Some((id, _)) = known
                .iter()
                .find(|(_, p)| inside(p, &path) && inside(&path, p))
            {
                row::execute(tx, "UPDATE library_root SET enabled=1 WHERE id=?", &[&id.0])?;
                return Ok(*id);
            }
            if let Some((_, outer)) = known.iter().find(|(_, p)| inside(&path, p)) {
                return Err(Error::new(
                    ErrorKind::Conflict,
                    "the folder is already inside another one",
                )
                .key("error-root-nested")
                .arg("path", outer.display()));
            }
            let id = tx
                .prepare_cached("INSERT INTO library_root(path) VALUES(?) RETURNING id")?
                .query_row([name], |r| r.get(0).map(RootId))?;
            for (inner, _) in known.iter().filter(|(_, p)| inside(p, &path)) {
                row::execute(
                    tx,
                    "UPDATE local_file SET root=? WHERE root=?",
                    &[&id.0, &inner.0],
                )?;
                row::execute(tx, "DELETE FROM library_root WHERE id=?", &[&inner.0])?;
            }
            Ok(id)
        })?;
        self.emit(Event::Library);
        Ok(id)
    }
    pub fn set_root_enabled(&self, id: RootId, enabled: bool) -> Result<()> {
        self.write(|tx| {
            row::execute(
                tx,
                "UPDATE library_root SET enabled=? WHERE id=?",
                &[&enabled, &id.0],
            )
        })?;
        self.emit(Event::Library);
        Ok(())
    }
    /// Stop following a folder. With `forget` its titles leave the library together with
    /// what was read of them; otherwise they stay as they are. The files are not touched.
    pub fn remove_root(&self, id: RootId, forget: bool) -> Result<()> {
        self.write(|tx| {
            if forget {
                forget_files(tx, "f.root=?1", id.0)?;
            }
            row::execute(tx, "DELETE FROM library_root WHERE id=?", &[&id.0])
        })?;
        self.emit(Event::Library);
        Ok(())
    }
    /// Remove books that are no longer on disk, with their history.
    pub fn forget_missing(&self) -> Result<u32> {
        let count = self.write(|tx| forget_files(tx, "f.missing=?1", 1))?;
        if count > 0 {
            self.emit(Event::Library);
        }
        Ok(count)
    }

    pub fn known_files(&self, root: RootId) -> Result<Vec<KnownFile>> {
        self.read(|db| {
            row::collect(
                db,
                "SELECT path,size,modified,fingerprint,missing FROM local_file WHERE root=?",
                [root.0],
                |r| {
                    Ok(KnownFile {
                        path: PathBuf::from(r.get::<_, String>(0)?),
                        size: r.get::<_, i64>(1)?.max(0) as u64,
                        modified: r.get(2)?,
                        fingerprint: r.get(3)?,
                        missing: r.get(4)?,
                    })
                },
            )
        })
    }
    /// Take in books that are new or changed. New titles join the library; a title the
    /// reader took out of it stays out.
    pub fn import_books(&self, root: RootId, books: &[LocalBook]) -> Result<Import> {
        let mut report = Import::default();
        let touched = self.write(|tx| {
            report = Import::default();
            let mut placed: Vec<(MangaId, ChapterId, &LocalBook)> = Vec::with_capacity(books.len());
            for book in books {
                let Some(path) = key(&book.path) else {
                    report.skipped += 1;
                    continue;
                };
                let p = place(tx, Some(root), book, path, true)?;
                match p.outcome {
                    Outcome::Same => {}
                    Outcome::Added => report.added += 1,
                    Outcome::Moved => report.moved += 1,
                    Outcome::Updated => report.updated += 1,
                }
                placed.push((p.manga, p.chapter, book));
            }
            placed.sort_by_key(|p| (p.0, p.1));
            let mut touched = Vec::new();
            for same in placed.chunk_by(|a, b| a.0 == b.0) {
                let batch: Vec<_> = same.iter().map(|p| (p.1, p.2)).collect();
                arrange(tx, same[0].0, &batch)?;
                touched.push(same[0].0);
            }
            Ok(touched)
        })?;
        if report.added + report.moved + report.updated > 0 {
            self.emit(Event::Library);
        }
        report.titles = touched;
        Ok(report)
    }
    /// The scan is over. `gone` are the files that are certainly not there any more;
    /// about `unknown` files, and those inside `unknown` folders, nothing could be said.
    /// Everything else is there. Returns how many are missing now.
    pub fn finish_scan(&self, root: RootId, gone: &[PathBuf], unknown: &[PathBuf]) -> Result<u32> {
        let gone: HashSet<String> = gone.iter().map(|p| folded(&p.to_string_lossy())).collect();
        let missing = self.write(|tx| {
            row::execute(
                tx,
                "UPDATE library_root SET scanned=unixepoch() WHERE id=?",
                &[&root.0],
            )?;
            set_missing(tx, root, |path, was| {
                if unknown.iter().any(|u| inside(Path::new(path), u)) {
                    was
                } else {
                    gone.contains(&folded(path))
                }
            })
        })?;
        self.emit(Event::Library);
        Ok(missing)
    }
    /// Look whether the folder itself can be reached. When its drive is not there all
    /// its books are marked missing, and nothing about them is lost.
    pub fn check_root(&self, root: RootId) -> Result<bool> {
        let path: String = self.read(|db| {
            Ok(db
                .prepare_cached("SELECT path FROM library_root WHERE id=?")?
                .query_row([root.0], |r| r.get(0))?)
        })?;
        let there = std::fs::read_dir(&path).is_ok();
        if !there {
            let before = self
                .roots()?
                .iter()
                .find(|r| r.id == root)
                .map_or(0, |r| r.books - r.missing);
            if before > 0 {
                self.write(|tx| set_missing(tx, root, |_, _| true))?;
                self.emit(Event::Library);
            }
        }
        Ok(there)
    }

    /// The title and chapter of a file or folder opened directly. It is remembered, not
    /// added to the library.
    pub fn open_path(&self, path: &Path) -> Result<Opened> {
        self.open_book(&LocalBook::from_path(path)?)
    }
    /// The same for a file already examined: with a fingerprint, one that was moved is
    /// recognised.
    pub fn open_book(&self, book: &LocalBook) -> Result<Opened> {
        let path = key(&book.path)
            .ok_or_else(|| Error::new(ErrorKind::Invalid, "the path is not valid text"))?;
        let (opened, outcome) = self.write(|tx| {
            if book.fingerprint.is_empty() || book.series.is_none() {
                // A book the library knows stays in its series; a new one next to it joins.
                let known = recognise(tx, book, path)?.filter(|(_, old)| same_path(old, path));
                if let Some((id, _)) = known {
                    let c = load_chapter(tx, id)?;
                    let back = row::execute(
                        tx,
                        "UPDATE local_file SET missing=0 WHERE chapter=? AND missing",
                        &[&id.0],
                    )? + row::execute(
                        tx,
                        "UPDATE chapter SET offline=1 WHERE id=? AND NOT offline",
                        &[&id.0],
                    )?;
                    let outcome = if back > 0 {
                        Outcome::Updated
                    } else {
                        Outcome::Same
                    };
                    return Ok((
                        Opened {
                            manga: c.manga,
                            chapter: id,
                        },
                        outcome,
                    ));
                }
            }
            let mut book = book.clone();
            if book.series.is_none()
                && let Some(folder) = book.path.parent()
                && let Some(url) = key(folder)
                && local_title(tx, url)?.is_some()
            {
                book.series = Some(folder.to_owned());
            }
            let p = place(tx, None, &book, path, false)?;
            if book.series.is_some() {
                arrange(tx, p.manga, &[])?;
            } else {
                row::execute(
                    tx,
                    "UPDATE chapter SET position=0 WHERE id=? AND position<0",
                    &[&p.chapter.0],
                )?;
            }
            Ok((
                Opened {
                    manga: p.manga,
                    chapter: p.chapter,
                },
                p.outcome,
            ))
        })?;
        if outcome != Outcome::Same {
            self.changed(vec![opened.manga]);
        }
        Ok(opened)
    }
}

fn set_missing(
    tx: &Transaction<'_>,
    root: RootId,
    gone: impl Fn(&str, bool) -> bool,
) -> Result<u32> {
    let files = row::collect(
        tx,
        "SELECT path,chapter,missing FROM local_file WHERE root=?",
        [root.0],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, bool>(2)?,
            ))
        },
    )?;
    let mut count = 0;
    for (path, chapter, was) in files {
        let now = gone(&path, was);
        count += u32::from(now);
        if now != was {
            row::execute(
                tx,
                "UPDATE local_file SET missing=? WHERE path=?",
                &[&now, &path],
            )?;
            row::execute(
                tx,
                "UPDATE chapter SET offline=? WHERE id=?",
                &[&!now, &chapter],
            )?;
        }
    }
    Ok(count)
}
fn forget_files(tx: &Transaction<'_>, filter: &str, value: i64) -> Result<u32> {
    let files = row::collect(
        tx,
        &format!(
            "SELECT c.id,c.manga FROM local_file f JOIN chapter c ON c.id=f.chapter WHERE {filter}"
        ),
        [value],
        |r| Ok((r.get::<_, i64>(0)?, MangaId(r.get(1)?))),
    )?;
    let mut titles = BTreeSet::new();
    for (chapter, manga) in &files {
        row::execute(tx, "DELETE FROM chapter WHERE id=?", &[chapter])?;
        titles.insert(*manga);
    }
    for id in titles {
        recount(tx, id)?;
        if row::load_chapters(tx, id)?.is_empty() {
            titles::delete(tx, id)?;
        }
    }
    Ok(files.len() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Progress, testing::*};
    use sumiya_core::LibraryQuery;

    struct Disk {
        t: Fixture,
        dir: tempfile::TempDir,
        root: RootId,
    }
    impl Disk {
        fn new() -> Self {
            let t = Fixture::new();
            let dir = tempfile::tempdir().unwrap();
            let root = t.lib.add_root(dir.path()).unwrap();
            Self { t, dir, root }
        }
        fn book(&self, name: &str) -> LocalBook {
            let path = normal(&self.dir.path().join(name)).unwrap();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            if !path.exists() {
                std::fs::write(&path, name).unwrap();
            }
            let mut book = LocalBook::from_path(&path).unwrap();
            book.fingerprint = std::fs::read_to_string(&path).unwrap();
            let folder = path.parent().unwrap();
            if folder != normal(self.dir.path()).unwrap() {
                book.series = Some(folder.to_owned());
            }
            book
        }
        fn scan(&self, names: &[&str]) -> Import {
            let books: Vec<_> = names.iter().map(|n| self.book(n)).collect();
            let report = self.t.lib.import_books(self.root, &books).unwrap();
            let seen: HashSet<_> = books.iter().map(|b| b.path.clone()).collect();
            let known = self.t.lib.known_files(self.root).unwrap();
            let gone: Vec<_> = known
                .into_iter()
                .map(|k| k.path)
                .filter(|p| !seen.contains(p))
                .collect();
            self.t.lib.finish_scan(self.root, &gone, &[]).unwrap();
            report
        }
        fn rename(&self, from: &str, to: &str) {
            let to = self.dir.path().join(to);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::rename(self.dir.path().join(from), to).unwrap();
        }
        fn library(&self) -> Vec<(String, u32)> {
            self.t
                .lib
                .summaries(&LibraryQuery::default())
                .unwrap()
                .iter()
                .map(|m| (m.title.clone(), m.counts.total))
                .collect()
        }
        fn read(&self, chapter: ChapterId, page: u32) {
            self.t.lib.progress(Progress {
                chapter,
                page,
                offset: 0.,
                pages: 20,
            });
            self.t.lib.flush_progress().unwrap();
        }
    }

    #[test]
    fn folders_are_series_and_single_files_are_titles() {
        let d = Disk::new();
        let report = d.scan(&[
            "Berserk/v10.cbz",
            "Berserk/v2.cbz",
            "Berserk/v1.cbz",
            "Berserk/extra.cbz",
            "Alone.cbz",
        ]);
        assert_eq!((report.added, report.titles.len()), (5, 2));
        assert_eq!(
            d.library(),
            [("Alone".to_owned(), 1), ("Berserk".to_owned(), 4)]
        );
        let id = d.t.lib.summaries(&LibraryQuery::default()).unwrap()[1].id;
        let c = d.t.lib.chapters(id).unwrap();
        assert_eq!(
            c.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(),
            ["extra", "v10", "v2", "v1"]
        );
        assert!(c.iter().all(|c| c.offline) && c[1].volume == Some(10.));
        // Nothing changed, nothing to say.
        d.t.events();
        let again =
            d.t.lib
                .import_books(d.root, &[d.book("Alone.cbz")])
                .unwrap();
        assert_eq!((again.added, again.moved, again.updated), (0, 0, 0));
        assert!(d.t.events().is_empty());
        assert_eq!(d.t.lib.roots().unwrap()[0].books, 5);
        assert_eq!(d.t.lib.known_files(d.root).unwrap().len(), 5);
        // Taken out of the library, it does not come back with the next scan.
        d.t.lib.set_favorite(&[id], false).unwrap();
        d.scan(&[
            "Berserk/v10.cbz",
            "Berserk/v2.cbz",
            "Berserk/v1.cbz",
            "Berserk/extra.cbz",
            "Alone.cbz",
            "Berserk/v3.cbz",
        ]);
        assert_eq!(d.library().len(), 1);
        assert_eq!(d.t.lib.chapters(id).unwrap()[2].title, "v3");
    }

    #[test]
    fn case_only_names_follow_the_file_system() {
        let d = Disk::new();
        let first = d.book("Read.cbz");
        let opened = d.t.lib.open_path(&first.path).unwrap();
        d.read(opened.chapter, 5);
        let other = d.dir.path().join("read.cbz");
        if !cfg!(windows) {
            // Even two identical copies have independent progress.
            std::fs::copy(&first.path, &other).unwrap();
        }
        let second = d.t.lib.open_path(&other).unwrap();
        if cfg!(windows) {
            assert_eq!(second, opened);
            d.scan(&["Read.cbz"]);
            let again = d.scan(&["read.cbz"]);
            assert_eq!((again.added, again.moved), (0, 0));
            assert_eq!(d.t.lib.known_files(d.root).unwrap().len(), 1);
        } else {
            assert_ne!(second.manga, opened.manga);
            assert_ne!(second.chapter, opened.chapter);
            d.read(second.chapter, 2);
            d.scan(&["Read.cbz", "read.cbz"]);
            d.rename("Read.cbz", "READ.cbz");
            let report = d.scan(&["READ.cbz", "read.cbz"]);
            assert_eq!((report.added, report.moved), (0, 1));
            assert_eq!(d.t.lib.known_files(d.root).unwrap().len(), 2);
            assert_eq!(d.t.lib.chapter(second.chapter).unwrap().progress, 3);

            // Opening a further rename by hand must also update the stored path.
            d.rename("READ.cbz", "ReAd.cbz");
            let moved = d.book("ReAd.cbz");
            assert_eq!(d.t.lib.open_book(&moved).unwrap(), opened);
            assert_eq!(
                d.t.lib.chapter(opened.chapter).unwrap().url,
                key(&moved.path).unwrap()
            );
        }
        assert_eq!(d.t.lib.chapter(opened.chapter).unwrap().progress, 6);
    }

    #[test]
    fn roots_differing_only_in_case() {
        let d = Disk::new();
        d.t.lib.remove_root(d.root, false).unwrap();
        let root = |name| {
            let path = d.dir.path().join(name);
            std::fs::create_dir_all(&path).unwrap();
            d.t.lib.add_root(&path).unwrap()
        };
        let first = root("Books");
        let second = root("books");
        assert_eq!(first == second, cfg!(windows));
        assert_eq!(
            d.t.lib.roots().unwrap().len(),
            if cfg!(windows) { 1 } else { 2 }
        );
    }

    #[test]
    fn moved_files_keep_what_was_read() {
        let d = Disk::new();
        d.scan(&["Old name/v1.cbz", "Old name/v2.cbz", "Solo.cbz"]);
        let list = d.t.lib.summaries(&LibraryQuery::default()).unwrap();
        let (series, solo) = (list[0].id, list[1].id);
        let c = d.t.lib.chapters(series).unwrap();
        d.read(c[1].id, 7);
        d.read(d.t.lib.chapters(solo).unwrap()[0].id, 3);
        d.t.lib.set_rating(&[solo], Some(80)).unwrap();
        // The folder is renamed, one of its files too.
        d.rename("Old name/v1.cbz", "New name/volume 1.cbz");
        d.rename("Old name/v2.cbz", "New name/v2.cbz");
        std::fs::remove_dir(d.dir.path().join("Old name")).unwrap();
        let report = d.scan(&["New name/volume 1.cbz", "New name/v2.cbz", "Solo.cbz"]);
        assert_eq!((report.moved, report.added), (2, 0));
        assert_eq!(
            d.library(),
            [("New name".to_owned(), 2), ("Solo".to_owned(), 1)]
        );
        let now = d.t.lib.chapters(series).unwrap();
        assert_eq!(
            (now[1].id, now[1].progress, now[1].title.as_str()),
            (c[1].id, 8, "volume 1")
        );
        // A single book moves into the series and brings its rating along.
        d.rename("Solo.cbz", "New name/v3.cbz");
        d.scan(&[
            "New name/volume 1.cbz",
            "New name/v2.cbz",
            "New name/v3.cbz",
        ]);
        assert_eq!(d.library(), [("New name".to_owned(), 3)]);
        assert_eq!(d.t.lib.chapters(series).unwrap()[0].progress, 4);
        assert_eq!(d.t.lib.manga(series).unwrap().rating, Some(80));
        // Books loose in the root form a series under a path that does not exist. One of
        // them is renamed out of it, and the other stays.
        let loose = |name: &str, series: &str| LocalBook {
            series: Some(normal(&d.dir.path().join(series)).unwrap()),
            series_title: Some(series.into()),
            ..d.book(name)
        };
        d.t.lib
            .import_books(
                d.root,
                &[loose("Foo 1.cbz", "Foo"), loose("Foo 2.cbz", "Foo")],
            )
            .unwrap();
        let from = d.book("Foo 2.cbz").path;
        d.rename("Foo 2.cbz", "Bar 2.cbz");
        let moved = LocalBook {
            moved_from: Some(from),
            ..loose("Bar 2.cbz", "Bar")
        };
        assert_eq!(d.t.lib.import_books(d.root, &[moved]).unwrap().moved, 1);
        assert_eq!(
            d.library()[..2],
            [("Bar".to_owned(), 1), ("Foo".to_owned(), 1)]
        );
        // A copy is another book.
        std::fs::copy(
            d.dir.path().join("New name/v3.cbz"),
            d.dir.path().join("Copy.cbz"),
        )
        .unwrap();
        let report = d.scan(&[
            "New name/volume 1.cbz",
            "New name/v2.cbz",
            "New name/v3.cbz",
            "Copy.cbz",
        ]);
        assert_eq!((report.added, report.moved), (1, 0));
        assert!(d.t.lib.database().check().unwrap().ok);
    }

    #[test]
    fn missing_books_wait() {
        let d = Disk::new();
        d.scan(&["S/v1.cbz", "S/v2.cbz"]);
        let id = d.t.lib.summaries(&LibraryQuery::default()).unwrap()[0].id;
        let first = d.t.lib.chapters(id).unwrap()[1].id;
        d.read(first, 5);
        d.scan(&["S/v2.cbz"]);
        assert!(!d.t.lib.chapter(first).unwrap().offline);
        assert_eq!(d.t.lib.roots().unwrap()[0].missing, 1);
        d.scan(&["S/v1.cbz", "S/v2.cbz"]);
        let back = d.t.lib.chapter(first).unwrap();
        assert!(back.offline && back.progress == 6);
        // The drive is unplugged.
        assert!(d.t.lib.check_root(d.root).unwrap());
        let away = d.dir.path().with_extension("away");
        std::fs::rename(d.dir.path(), &away).unwrap();
        assert!(!d.t.lib.check_root(d.root).unwrap());
        assert_eq!(d.t.lib.summary(id).unwrap().unwrap().counts.saved, 0);
        std::fs::rename(&away, d.dir.path()).unwrap();
        d.scan(&["S/v1.cbz", "S/v2.cbz"]);
        assert_eq!(d.t.lib.summary(id).unwrap().unwrap().counts.saved, 2);
        d.scan(&["S/v2.cbz"]);
        assert_eq!(d.t.lib.forget_missing().unwrap(), 1);
        assert_eq!(d.library(), [("S".to_owned(), 1)]);
        d.t.lib.remove_root(d.root, true).unwrap();
        assert!(d.library().is_empty() && d.t.lib.roots().unwrap().is_empty());
    }

    #[test]
    fn roots_do_not_overlap() {
        let d = Disk::new();
        let inner = d.dir.path().join("Inner");
        std::fs::create_dir(&inner).unwrap();
        let e = d.t.lib.add_root(&inner).unwrap_err();
        assert_eq!(
            (e.kind(), e.message_key()),
            (ErrorKind::Conflict, "error-root-nested")
        );
        assert_eq!(d.t.lib.add_root(d.dir.path()).unwrap(), d.root);
        d.t.lib.remove_root(d.root, false).unwrap();
        let small = d.t.lib.add_root(&inner).unwrap();
        d.t.lib.set_root_enabled(small, false).unwrap();
        let big = d.t.lib.add_root(d.dir.path()).unwrap();
        let roots = d.t.lib.roots().unwrap();
        assert_eq!((roots.len(), roots[0].id), (1, big));
        assert!(d.t.lib.add_root(&d.dir.path().join("nowhere")).is_err());
    }

    #[test]
    fn files_opened_directly() {
        let d = Disk::new();
        let book = d.book("Opened v3 ch 12.cbz");
        let first = d.t.lib.open_path(&book.path).unwrap();
        assert_eq!(d.t.lib.open_path(&book.path).unwrap(), first);
        assert!(d.library().is_empty());
        let c = d.t.lib.chapter(first.chapter).unwrap();
        assert_eq!((c.number, c.volume, c.position), (Some(12.), Some(3.), 0));
        d.read(first.chapter, 4);
        // The scan finds the same file and keeps its place, now in the library.
        d.scan(&["Opened v3 ch 12.cbz"]);
        assert_eq!(d.t.lib.chapter(first.chapter).unwrap().progress, 5);
        assert_eq!(d.library().len(), 1);
        // A file next to a series that is known joins it.
        d.scan(&["S/v1.cbz"]);
        let next = d.book("S/v2.cbz");
        let opened = d.t.lib.open_path(&next.path).unwrap();
        assert_eq!(d.t.lib.chapters(opened.manga).unwrap().len(), 2);
        let e =
            d.t.lib
                .open_path(&d.dir.path().join("gone.cbz"))
                .unwrap_err();
        assert_eq!(
            (e.kind(), e.message_key()),
            (ErrorKind::NotFound, "error-file-missing")
        );
    }

    #[test]
    fn books_of_version_0_2_are_recognised() {
        let d = Disk::new();
        let book = d.book("Old.cbz");
        d.t.lib
            .database()
            .write(|tx| {
                let path = key(&book.path).unwrap();
                row::execute(tx, "INSERT INTO manga(id,package,source,url,title,favorite) VALUES(77,'local',0,?,'Old.cbz',1)", &[&path])?;
                row::execute(tx, "INSERT INTO chapter(manga,url,title,position,pages,offline,progress) VALUES(77,?,'Old.cbz',0,9,1,4)", &[&path])
            })
            .unwrap();
        assert_eq!(d.t.lib.open_path(&book.path).unwrap().manga, MangaId(77));
        d.scan(&["Old.cbz"]);
        assert_eq!(d.library(), [("Old".to_owned(), 1)]);
        assert_eq!(d.t.lib.chapters(MangaId(77)).unwrap()[0].progress, 4);
    }

    #[test]
    fn what_the_files_say() {
        let d = Disk::new();
        let mut one = d.book("S/v1.cbz");
        let mut two = d.book("S/v2.cbz");
        let info = |year, summary: &str| LocalInfo {
            series: Some("The Series".into()),
            author: Some("Anna Uno".into()),
            genres: vec!["Drama".into()],
            summary: Some(summary.into()),
            year: Some(year),
            kind: ContentKind::Manga,
            ..LocalInfo::default()
        };
        two.info = Some(LocalInfo {
            title: Some("Second".into()),
            ..info(2002, "two")
        });
        d.t.lib.import_books(d.root, &[two.clone()]).unwrap();
        one.info = Some(info(2001, "one"));
        let id = d.t.lib.import_books(d.root, &[one]).unwrap().titles[0];
        let page = d.t.lib.get(id).unwrap();
        assert_eq!(
            (
                page.manga.title.as_str(),
                page.manga.year,
                page.manga.description.as_deref()
            ),
            ("The Series", Some(2001), Some("one"))
        );
        assert_eq!(
            (page.manga.kind, page.chapters[0].title.as_str()),
            (ContentKind::Manga, "Second")
        );
        // The second volume again does not change the description back.
        d.t.lib.import_books(d.root, &[two]).unwrap();
        assert_eq!(d.t.lib.manga(id).unwrap().year, Some(2001));
    }
}
