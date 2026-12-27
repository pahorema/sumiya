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
    collections::{BTreeSet, HashMap, HashSet},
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
    /// Last change of the file or folder in milliseconds, not a folder stamp.
    pub file_time: i64,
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
        let meta = sumiya_files::meta(&path).map_err(|e| {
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
            size: if meta.is_dir() { 0 } else { meta.size },
            modified: meta.modified.max(0),
            file_time: meta.modified,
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
    let sql = if cfg!(windows) {
        "SELECT id FROM manga WHERE package='local' AND source=0 AND url=? COLLATE NOCASE"
    } else {
        "SELECT id FROM manga WHERE package='local' AND source=0 AND url=?"
    };
    Ok(db
        .prepare_cached(sql)?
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
fn home<'a>(book: &'a LocalBook, path: &'a str) -> &'a str {
    book.series.as_deref().and_then(key).unwrap_or(path)
}

/// An unavailable provider tells us nothing about the presence of its books.
fn gone(path: &str) -> bool {
    path.contains('\0')
        || sumiya_files::meta(Path::new(path)).is_err_and(|e| {
            matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
            )
        })
}

/// Moves are resolved before taking the writer: a document provider can take seconds.
#[derive(Default)]
struct Moves {
    from: HashMap<String, String>,
    gone: HashSet<String>,
    destinations: HashSet<MangaId>,
}
impl Moves {
    fn find(library: &Library, books: &[LocalBook]) -> Result<Self> {
        let mut moves = Self::default();
        let mut claimed = HashSet::new();
        let mut candidates = Vec::new();
        library.read(|db| {
            for book in books {
                let Some(path) = key(&book.path) else { continue };
                if let Some(old) = book.moved_from.as_deref().and_then(key) {
                    if claimed.insert(folded(old)) {
                        moves.from.insert(folded(path), old.to_owned());
                    }
                    continue;
                }
                if book.fingerprint.is_empty() {
                    continue;
                }
                let twins = row::collect(db,
                    "SELECT path FROM local_file WHERE fingerprint=? AND size=? ORDER BY missing DESC,path",
                    params![book.fingerprint, i64::try_from(book.size)?],
                    |r| r.get::<_, String>(0))?;
                if !twins.iter().any(|old| same_path(old, path)) {
                    candidates.extend(twins.into_iter().map(|old| (book, path, old)));
                }
            }
            Ok(())
        })?;
        // Also recognise books restored from a backup or moved from another root.
        let mut occupied = HashMap::new();
        for (book, path, old) in candidates {
            if moves.from.contains_key(&folded(path)) || claimed.contains(&folded(&old)) {
                continue;
            }
            let left = match books
                .iter()
                .find(|b| key(&b.path).is_some_and(|p| same_path(p, &old)))
            {
                Some(other) if other.fingerprint != book.fingerprint => {
                    occupied.insert(folded(&old), folded(path));
                    true
                }
                Some(_) => false,
                None => gone(&old),
            };
            if left {
                claimed.insert(folded(&old));
                moves.from.insert(folded(path), old);
            }
        }
        // An occupied name is free only if another move accounts for it.
        // Otherwise keep the chapter at its path, even if an old copy turned up.
        for old in occupied.keys() {
            if moves.from.contains_key(old) {
                continue;
            }
            let mut source = old;
            while let Some(next) = occupied.get(source) {
                if moves.from.remove(next).is_none() {
                    break;
                }
                claimed.remove(source);
                source = next;
            }
        }
        if !moves.from.is_empty() {
            let mut siblings = HashMap::new();
            library.read(|db| {
                for book in books {
                    let Some(path) = key(&book.path) else {
                        continue;
                    };
                    let Some(old) = moves.from.get(&folded(path)) else {
                        continue;
                    };
                    if let Some((id, _)) = file_at(db, old)? {
                        let manga = load_chapter(db, id)?.manga;
                        if let Some(target) = local_title(db, home(book, path))?
                            && target != manga
                        {
                            moves.destinations.insert(target);
                        }
                        if let std::collections::hash_map::Entry::Vacant(slot) =
                            siblings.entry(manga)
                        {
                            slot.insert(row::collect(
                                db,
                                "SELECT url FROM chapter WHERE manga=?",
                                [manga.0],
                                |r| r.get::<_, String>(0),
                            )?);
                        }
                    }
                }
                Ok(())
            })?;
            for series in siblings.into_values() {
                for path in series {
                    let name = folded(&path);
                    if claimed.contains(&name) {
                        continue;
                    }
                    // A sibling that did not move is gone too when a volume of
                    // the other series has taken its name.
                    if moves.from.contains_key(&name) || gone(&path) {
                        moves.gone.insert(path);
                    } else {
                        // One book left behind is enough: not a whole-series move.
                        break;
                    }
                }
            }
        }
        Ok(moves)
    }

    /// Vacate all old names before using any of them. A zero byte cannot
    /// occur in a path and these temporary keys never leave the transaction.
    fn reserve(
        &self,
        tx: &Transaction<'_>,
        covers: &mut Covers,
    ) -> Result<HashMap<String, (ChapterId, String)>> {
        let mut reserved = HashMap::new();
        for (new, old) in &self.from {
            let Some((id, path)) = file_at(tx, old)? else {
                continue;
            };
            let chapter = load_chapter(tx, id)?;
            covers.remember(tx, chapter.manga)?;
            row::execute(
                tx,
                "UPDATE chapter SET url=char(0)||id WHERE id=?",
                &[&id.0],
            )?;
            row::execute(
                tx,
                "UPDATE local_file SET path=chapter||char(0) WHERE chapter=?",
                &[&id.0],
            )?;
            reserved.insert(new.clone(), (id, path));
        }
        // Whole series can also exchange names. Vacate all their addresses
        // before any chapter looks for its destination.
        let mut displaced = Vec::new();
        for manga in covers.0.keys().filter(|id| self.destinations.contains(id)) {
            let remaining = row::collect(
                tx,
                "SELECT url FROM chapter WHERE manga=? AND url!=char(0)||id",
                [manga.0],
                |r| r.get::<_, String>(0),
            )?;
            if remaining.iter().all(|url| self.gone.contains(url)) {
                row::execute(
                    tx,
                    "UPDATE manga SET url=char(0)||id WHERE id=?",
                    &[&manga.0],
                )?;
                // Even an unused name now belongs to the incoming series.
                displaced.extend(remaining.into_iter().filter(|p| !p.contains('\0')));
            }
        }
        // Keep displaced history as missing, not at a real path where an
        // unrelated book could inherit it. Only a digest can recover it.
        for new in reserved.keys().chain(&displaced) {
            let Some((id, path)) = file_at(tx, new)? else {
                continue;
            };
            let end = format!("{path}.{}\0", id.0);
            let chapter = load_chapter(tx, id)?;
            covers.remember(tx, chapter.manga)?;
            row::execute(
                tx,
                "UPDATE local_file SET path=?,missing=1 WHERE chapter=?",
                &[&end, &id.0],
            )?;
            row::execute(
                tx,
                "UPDATE chapter SET url=?,offline=0 WHERE id=?",
                &[&end, &id.0],
            )?;
            row::execute(
                tx,
                "UPDATE manga SET url=? WHERE id=? AND url=?",
                &[&end, &chapter.manga.0, &path],
            )?;
        }
        Ok(reserved)
    }
}

/// Older backups and version 0.2 kept chapters but no list of files.
fn recognise(db: &Connection, book: &LocalBook, path: &str) -> Result<Option<(ChapterId, String)>> {
    if let Some(same) = file_at(db, path)? {
        return Ok(Some(same));
    }
    // A scan knows the series too and can use the (manga,url) index. For a
    // file opened by hand we only have the path of the chapter.
    let plain = if book.series.is_some() {
        db.prepare_cached(
            "SELECT c.id FROM manga m JOIN chapter c ON c.manga=m.id
             WHERE m.package='local' AND m.source=0 AND m.url IN (?1,?2) AND c.url=?1",
        )?
        .query_row(params![path, home(book, path)], |r| r.get(0).map(ChapterId))
        .optional()?
    } else {
        db.prepare_cached(
            "SELECT c.id FROM manga m JOIN chapter c ON c.manga=m.id
             WHERE m.package='local' AND m.source=0 AND c.url=?",
        )?
        .query_row([path], |r| r.get(0).map(ChapterId))
        .optional()?
    };
    Ok(plain.map(|id| (id, path.to_owned())))
}

fn personal(db: &Connection, id: MangaId) -> Result<bool> {
    Ok(db
        .prepare_cached(
            "SELECT custom_cover OR EXISTS(SELECT 1 FROM manga_override WHERE manga=?1)
           OR EXISTS(SELECT 1 FROM manga_alias WHERE manga=?1)
           OR EXISTS(SELECT 1 FROM excluded_scanlator WHERE manga=?1)
         FROM manga WHERE id=?1",
        )?
        .query_row([id.0], |r| r.get(0))?)
}

#[derive(Default)]
struct Covers(HashMap<MangaId, Option<(i64, String, i64)>>);
impl Covers {
    fn first(db: &Connection, id: MangaId) -> Result<Option<(i64, String, i64)>> {
        Ok(db
            .prepare_cached(
                "SELECT c.id,coalesce(f.fingerprint,''),coalesce(f.modified,0)
             FROM chapter c LEFT JOIN local_file f ON f.chapter=c.id
             WHERE c.manga=?1 AND (c.offline OR NOT EXISTS(
                 SELECT 1 FROM chapter WHERE manga=?1 AND offline))
             ORDER BY c.position DESC LIMIT 1",
            )?
            .query_row([id.0], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?)
    }
    fn remember(&mut self, db: &Connection, id: MangaId) -> Result<()> {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.0.entry(id) {
            slot.insert(Self::first(db, id)?);
        }
        Ok(())
    }
    fn refresh(self, db: &Connection) -> Result<bool> {
        let mut changed = false;
        for (id, before) in self.0 {
            let now = Self::first(db, id)?;
            // A drive going away and coming back does not change its covers.
            if before.is_some() && now.is_some() && now != before {
                changed |= row::execute(
                    db,
                    "UPDATE manga SET cover_revision=cover_revision+1,tint=NULL WHERE id=? AND NOT custom_cover",
                    &[&id.0],
                )? > 0;
            }
        }
        Ok(changed)
    }
}

struct Batch<'a> {
    moves: &'a Moves,
    reserved: HashMap<String, (ChapterId, String)>,
    covers: Covers,
    merged: HashMap<MangaId, MangaId>,
}
impl<'a> Batch<'a> {
    fn new(tx: &Transaction<'_>, moves: &'a Moves) -> Result<Self> {
        let mut covers = Covers::default();
        let reserved = moves.reserve(tx, &mut covers)?;
        Ok(Self {
            moves,
            reserved,
            covers,
            merged: HashMap::new(),
        })
    }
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
    batch: &mut Batch<'_>,
) -> Result<Placed> {
    let home = home(book, path);
    let known = match batch.reserved.remove(&folded(path)) {
        Some(moved) => Some(moved),
        None => recognise(tx, book, path)?,
    };
    let mut outcome = Outcome::Added;
    let now = Timestamp::now();
    let mut manga = local_title(tx, home)?;
    if let Some(id) = manga {
        batch.covers.remember(tx, id)?;
    }
    if let Some((id, old)) = &known {
        let was = load_chapter(tx, *id)?;
        batch.covers.remember(tx, was.manga)?;
        outcome = if same_path(old, path) {
            Outcome::Same
        } else {
            Outcome::Moved
        };
        if manga != Some(was.manga) {
            let title = row::load_manga(tx, was.manga)?;
            let others = row::load_chapters(tx, title.id)?;
            // When a move spanned several scans, keep the title with the
            // reader's own edits instead of deleting it with its last book.
            if let Some(target) = manga
                && others.len() == 1
                && personal(tx, title.id)?
                && !personal(tx, target)?
            {
                row::execute(
                    tx,
                    "UPDATE chapter SET manga=?1,hidden=EXISTS(
                       SELECT 1 FROM excluded_scanlator WHERE manga=?1 AND name=chapter.scanlator)
                     WHERE manga=?2",
                    &[&title.id.0, &target.0],
                )?;
                works::hand_over(tx, target, title.id)?;
                titles::delete(tx, target)?;
                recount(tx, title.id)?;
                batch.merged.insert(target, title.id);
                manga = None;
            }
            let alone = others
                .iter()
                .all(|c| c.id == *id || c.url.contains('\0') || batch.moves.gone.contains(&c.url));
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
                "UPDATE chapter SET manga=?1,hidden=EXISTS(
                   SELECT 1 FROM excluded_scanlator WHERE manga=?1 AND name=chapter.scanlator)
                 WHERE id=?2",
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
                "INSERT INTO chapter(id,manga,url,title,number,volume,scanlator,pages,bytes,offline,uploaded,fetched,position)
                 VALUES(?,?,?,?,?,?,?,?,?,1,?,?,-1) RETURNING id",
            )?
            .query_row(
                params![
                    sumiya_database::next_chapter_id(tx)?,
                    manga.0,
                    path,
                    title,
                    book.number,
                    book.volume,
                    scanlator,
                    book.pages,
                    i64::try_from(book.size)?,
                    (book.file_time > 0).then_some(book.file_time / 1000),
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

// A missing file is safe to forget only after a complete look at its folder.
const REMOVABLE: &str = "f.missing AND r.scanned IS NOT NULL";

impl Library {
    pub fn roots(&self) -> Result<Vec<Root>> {
        self.read(|db| {
            row::collect(
                db,
                &format!("SELECT r.id,r.path,r.enabled,r.scanned,count(f.path),count(*) FILTER (WHERE {REMOVABLE})
                 FROM library_root r LEFT JOIN local_file f ON f.root=r.id GROUP BY r.id ORDER BY r.path COLLATE NOCASE,r.path"),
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
            sumiya_files::is_dir(&path),
            NotFound,
            "{} is not a folder",
            path.display()
        );
        let name = key(&path)
            .ok_or_else(|| Error::new(ErrorKind::Invalid, "the path is not valid text"))?;
        // Comparing two grants can ask Android for its list of permissions.
        let mut parents = HashSet::new();
        let mut children = HashSet::new();
        if sumiya_files::documents(&path).is_some() {
            for root in self.roots()? {
                if sumiya_files::contains_tree(&root.path, &path) {
                    parents.insert(root.path);
                } else if sumiya_files::contains_tree(&path, &root.path) {
                    children.insert(root.path);
                }
            }
        }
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
            if let Some((_, outer)) = known
                .iter()
                .find(|(_, p)| inside(&path, p) || parents.contains(p))
            {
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
            for (inner, _) in known
                .iter()
                .filter(|(_, p)| inside(p, &path) || children.contains(p))
            {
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
                forget_files(tx, Some(id))?;
            }
            row::execute(tx, "DELETE FROM library_root WHERE id=?", &[&id.0])
        })?;
        self.emit(Event::Library);
        Ok(())
    }
    /// Remove books that are no longer on disk, with their history.
    pub fn forget_missing(&self) -> Result<u32> {
        let count = self.write(|tx| forget_files(tx, None))?;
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
        let moves = Moves::find(self, books)?;
        let mut report = Import::default();
        let (touched, changed) = self.write(|tx| {
            report = Import::default();
            let mut batch = Batch::new(tx, &moves)?;
            let mut placed: Vec<(MangaId, ChapterId, &LocalBook)> = Vec::with_capacity(books.len());
            // A new volume must not claim a renamed series' address first.
            let moved = |book: &&LocalBook| {
                !moves.from.is_empty()
                    && key(&book.path).is_some_and(|p| moves.from.contains_key(&folded(p)))
            };
            for book in books
                .iter()
                .filter(moved)
                .chain(books.iter().filter(|b| !moved(b)))
            {
                let Some(path) = key(&book.path) else {
                    report.skipped += 1;
                    continue;
                };
                let p = place(tx, Some(root), book, path, true, &mut batch)?;
                match p.outcome {
                    Outcome::Same => {}
                    Outcome::Added => report.added += 1,
                    Outcome::Moved => report.moved += 1,
                    Outcome::Updated => report.updated += 1,
                }
                placed.push((p.manga, p.chapter, book));
            }
            for (manga, _, _) in &mut placed {
                if let Some(id) = batch.merged.get(manga) {
                    *manga = *id;
                }
            }
            placed.sort_by_key(|p| (p.0, p.1));
            let mut touched = Vec::new();
            for same in placed.chunk_by(|a, b| a.0 == b.0) {
                let batch: Vec<_> = same.iter().map(|p| (p.1, p.2)).collect();
                arrange(tx, same[0].0, &batch)?;
                touched.push(same[0].0);
            }
            Ok((touched, batch.covers.refresh(tx)?))
        })?;
        if changed || report.added + report.moved + report.updated > 0 {
            self.emit(Event::Library);
        }
        report.titles = touched;
        Ok(report)
    }
    /// The scan is over. `gone` are the files that were not found; about `unknown` files,
    /// and those inside `unknown` folders, nothing could be said. Missing books can be
    /// forgotten only after a `certain` look, which leaves no other explanation. Returning
    /// books have already been imported. Returns how many are missing now.
    pub fn finish_scan(
        &self,
        root: RootId,
        gone: &[PathBuf],
        unknown: &[PathBuf],
        certain: bool,
    ) -> Result<u32> {
        let gone: HashSet<String> = gone.iter().map(|p| folded(&p.to_string_lossy())).collect();
        let (missing, changed) = self.write(|tx| {
            row::execute(
                tx,
                "UPDATE library_root SET scanned=CASE WHEN ?2 THEN unixepoch() END WHERE id=?1",
                &[&root.0, &certain],
            )?;
            set_missing(tx, root, |path, was| {
                // A failed read is not proof of absence, even if an earlier
                // scan had lost the book or its whole drive.
                (was || gone.contains(&folded(path)))
                    && !unknown.iter().any(|u| inside(Path::new(path), u))
            })
        })?;
        if changed {
            self.emit(Event::Library);
        }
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
        match sumiya_files::list(Path::new(&path)) {
            Ok(_) => return Ok(true),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                ) => {}
            Err(e) => return Err(e.into()),
        }
        let changed = self.write(|tx| {
            let stale = tx.execute(
                "UPDATE library_root SET scanned=NULL WHERE id=? AND scanned IS NOT NULL",
                [root.0],
            )?;
            let (_, changed) = set_missing(tx, root, |_, _| true)?;
            Ok(changed || stale != 0)
        })?;
        if changed {
            self.emit(Event::Library);
        }
        Ok(false)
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
        let moves = Moves::find(self, std::slice::from_ref(book))?;
        let (opened, outcome) = self.write(|tx| {
            let mut batch = Batch::new(tx, &moves)?;
            if batch.reserved.is_empty() && (book.fingerprint.is_empty() || book.series.is_none()) {
                // A book the library knows stays in its series; a new one next to it joins.
                let known = recognise(tx, book, path)?.filter(|(_, old)| same_path(old, path));
                if let Some((id, _)) = known {
                    let c = load_chapter(tx, id)?;
                    if !c.offline {
                        batch.covers.remember(tx, c.manga)?;
                    }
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
                        batch.covers.refresh(tx)?;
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
            let p = place(tx, None, &book, path, false, &mut batch)?;
            if book.series.is_some() {
                arrange(tx, p.manga, &[])?;
            } else {
                row::execute(
                    tx,
                    "UPDATE chapter SET position=0 WHERE id=? AND position<0",
                    &[&p.chapter.0],
                )?;
            }
            batch.covers.refresh(tx)?;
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
) -> Result<(u32, bool)> {
    let files = row::collect(
        tx,
        "SELECT f.path,f.chapter,f.missing,c.manga FROM local_file f JOIN chapter c ON c.id=f.chapter WHERE f.root=?",
        [root.0],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, bool>(2)?,
                MangaId(r.get(3)?),
            ))
        },
    )?;
    let mut count = 0;
    let mut covers = Covers::default();
    for (path, chapter, was, manga) in files {
        let now = gone(&path, was);
        count += u32::from(now);
        if now != was {
            covers.remember(tx, manga)?;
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
    let changed = !covers.0.is_empty();
    covers.refresh(tx)?;
    Ok((count, changed))
}
fn forget_files(tx: &Transaction<'_>, root: Option<RootId>) -> Result<u32> {
    let files = row::collect(
        tx,
        &format!(
            "SELECT c.id,c.manga FROM local_file f JOIN chapter c ON c.id=f.chapter
             JOIN library_root r ON r.id=f.root WHERE r.id=?1 OR (?1 IS NULL AND {REMOVABLE})"
        ),
        [root.map(|r| r.0)],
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
            self.t.lib.finish_scan(self.root, &gone, &[], true).unwrap();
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
        d.t.lib.finish_scan(d.root, &[], &[], true).unwrap();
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
    fn progress_follows_a_shift_a_swap_and_a_rename_over_a_deleted_book() {
        let d = Disk::new();
        let id = d.scan(&["S/v1.cbz", "S/v2.cbz", "S/v3.cbz"]).titles[0];
        let books = d.t.lib.chapters(id).unwrap();
        let (three, two, one) = (books[0].id, books[1].id, books[2].id);
        d.read(two, 4);
        d.read(three, 7);
        d.rename("S/v3.cbz", "S/v4.cbz");
        d.rename("S/v2.cbz", "S/v3.cbz");
        let shift = d.scan(&["S/v1.cbz", "S/v3.cbz", "S/v4.cbz"]);
        assert_eq!((shift.moved, shift.added), (2, 0));
        let at = |chapter| d.t.lib.chapter(chapter).unwrap();
        assert_eq!((at(two).title, at(two).progress), ("v3".to_owned(), 5));
        assert_eq!((at(three).title, at(three).progress), ("v4".to_owned(), 8));
        d.rename("S/v4.cbz", "temp");
        d.rename("S/v3.cbz", "S/v4.cbz");
        d.rename("temp", "S/v3.cbz");
        assert_eq!(d.scan(&["S/v1.cbz", "S/v3.cbz", "S/v4.cbz"]).moved, 2);
        assert_eq!(
            (at(two).title, at(three).title),
            ("v4".to_owned(), "v3".to_owned())
        );
        std::fs::remove_file(d.dir.path().join("S/v1.cbz")).unwrap();
        d.rename("S/v4.cbz", "S/v1.cbz");
        assert_eq!(d.scan(&["S/v1.cbz", "S/v3.cbz"]).moved, 1);
        assert_eq!((at(two).title, at(two).progress), ("v1".to_owned(), 5));
        assert!(!at(one).offline);
        assert_eq!(d.t.lib.forget_missing().unwrap(), 1);
        assert_eq!(at(two).progress, 5);
    }

    #[test]
    fn moving_a_series_in_stages_keeps_its_edits_and_chosen_cover() {
        let d = Disk::new();
        let id = d.scan(&["Before/v1.cbz", "Before/v2.cbz"]).titles[0];
        d.t.lib
            .edit(
                id,
                vec![
                    FieldEdit::Title("Mine".into()),
                    FieldEdit::Author(Some("Ada".into())),
                ],
            )
            .unwrap();
        let revision = d.t.lib.set_custom_cover(id, true).unwrap();
        d.t.lib.hide_group(id, "B", true).unwrap();
        d.rename("Before/v1.cbz", "After/v1.cbz");
        d.scan(&["After/v1.cbz", "Before/v2.cbz"]);
        assert_eq!(d.library().len(), 2);
        d.rename("Before/v2.cbz", "After/v2.cbz");
        d.scan(&["After/v1.cbz", "After/v2.cbz"]);
        assert_eq!(d.library(), [("Mine".into(), 2)]);
        let title = d.t.lib.manga(id).unwrap();
        assert_eq!(title.author.as_deref(), Some("Ada"));
        assert_eq!(title.cover_revision, revision);
        assert_eq!(d.t.lib.hidden_groups(id).unwrap(), ["B"]);
        assert_eq!(title.url, key(&d.dir.path().join("After")).unwrap());
    }

    #[test]
    fn only_a_change_to_the_first_available_book_replaces_the_cover() {
        let d = Disk::new();
        let id = d.scan(&["S/v5.cbz"]).titles[0];
        let cover = || d.t.lib.manga(id).unwrap().cover_revision;
        let old = cover();
        d.scan(&["S/v5.cbz", "S/v6.cbz"]);
        assert_eq!(cover(), old);
        d.scan(&["S/v1.cbz", "S/v5.cbz", "S/v6.cbz"]);
        assert_eq!(cover(), old + 1);
        std::fs::write(d.dir.path().join("S/v1.cbz"), "a better scan").unwrap();
        d.scan(&["S/v1.cbz", "S/v5.cbz", "S/v6.cbz"]);
        assert_eq!(cover(), old + 2);
        d.scan(&["S/v5.cbz", "S/v6.cbz"]);
        assert_eq!(cover(), old + 3);
    }

    #[test]
    fn an_old_backup_of_a_series_recovers_its_chapters_by_path() {
        let d = Disk::new();
        let id = d.scan(&["S/v1.cbz", "S/v2.cbz"]).titles[0];
        let chapter = d.t.lib.chapters(id).unwrap()[0].id;
        d.read(chapter, 3);
        d.t.lib
            .database()
            .write(|tx| row::execute(tx, "DELETE FROM local_file", &[]))
            .unwrap();
        let direct = d.t.lib.open_path(&d.dir.path().join("S/v2.cbz")).unwrap();
        assert_eq!((direct.manga, direct.chapter), (id, chapter));
        let scan = d.scan(&["S/v1.cbz", "S/v2.cbz"]);
        assert_eq!((scan.added, scan.titles), (0, vec![id]));
        assert_eq!(d.t.lib.chapter(chapter).unwrap().progress, 4);
        assert_eq!(d.t.lib.known_files(d.root).unwrap().len(), 2);
    }

    #[test]
    fn importing_uses_the_time_in_the_listing_and_never_reuses_a_forgotten_book_number() {
        let d = Disk::new();
        let mut book = d.book("One.cbz");
        book.file_time = 1_000_123;
        let import = || {
            let id =
                d.t.lib
                    .import_books(d.root, std::slice::from_ref(&book))
                    .unwrap()
                    .titles[0];
            d.t.lib.chapters(id).unwrap().remove(0)
        };
        let first = import();
        assert_eq!(first.uploaded, Some(Timestamp(1000)));
        d.t.lib
            .finish_scan(d.root, std::slice::from_ref(&book.path), &[], true)
            .unwrap();
        d.t.lib.forget_missing().unwrap();
        let next = import();
        assert_ne!(first.id, next.id);
        assert_ne!(first.manga, next.manga);
    }

    #[cfg(unix)]
    #[test]
    fn separate_grants_for_nested_folders_are_one_tree() {
        use std::{fs::File, io};
        use sumiya_files::{Documents, Entry, Kind, Meta};
        struct Trees;
        impl Documents for Trees {
            fn meta(&self, path: &Path) -> io::Result<Meta> {
                if path.ends_with("slow.cbz") {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Ok(Meta {
                    kind: Kind::Folder,
                    ..Default::default()
                })
            }
            fn list(&self, _: &Path) -> io::Result<Vec<Entry>> {
                unreachable!()
            }
            fn open(&self, _: &Path) -> io::Result<(File, Meta)> {
                unreachable!()
            }
            fn contains_tree(&self, parent: &Path, child: &Path) -> bool {
                parent.ends_with("Outer") && child.ends_with("Inner")
            }
        }
        sumiya_files::provide(Box::new(Trees));
        let t = Fixture::new();
        let inner = Path::new("/documents/1/Inner");
        let outer = Path::new("/documents/2/Outer");
        t.lib.add_root(inner).unwrap();
        let root = t.lib.add_root(outer).unwrap();
        assert_eq!(t.lib.roots().unwrap().len(), 1);
        assert_eq!(t.lib.roots().unwrap()[0].id, root);
        assert_eq!(
            t.lib.add_root(inner).unwrap_err().message_key(),
            "error-root-nested"
        );
        let mut book = LocalBook {
            path: outer.join("slow.cbz"),
            fingerprint: "copy".into(),
            title: "Slow".into(),
            ..Default::default()
        };
        let original = t
            .lib
            .import_books(root, std::slice::from_ref(&book))
            .unwrap()
            .titles[0];
        book.path = outer.join("copy.cbz");
        let copy = t.lib.import_books(root, &[book]).unwrap();
        assert_eq!((copy.added, copy.moved), (1, 0));
        assert_eq!(
            t.lib.chapters(original).unwrap()[0].url,
            key(&outer.join("slow.cbz")).unwrap()
        );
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
        // An older profile can already have every file missing and a scan date.
        d.t.lib.finish_scan(d.root, &[], &[], true).unwrap();
        assert!(!d.t.lib.check_root(d.root).unwrap());
        std::fs::rename(&away, d.dir.path()).unwrap();
        assert_eq!(d.t.lib.roots().unwrap()[0].missing, 0);
        assert_eq!(d.t.lib.forget_missing().unwrap(), 0);
        d.t.lib
            .finish_scan(d.root, &[], &[d.dir.path().join("S")], true)
            .unwrap();
        assert_eq!(d.t.lib.forget_missing().unwrap(), 0);
        d.scan(&["S/v1.cbz", "S/v2.cbz"]);
        assert_eq!(d.t.lib.summary(id).unwrap().unwrap().counts.saved, 2);
        d.scan(&["S/v2.cbz"]);
        assert_eq!(d.t.lib.forget_missing().unwrap(), 1);
        assert_eq!(d.library(), [("S".to_owned(), 1)]);
        d.t.lib.remove_root(d.root, true).unwrap();
        assert!(d.library().is_empty() && d.t.lib.roots().unwrap().is_empty());
    }

    #[test]
    fn unreadable_books_and_subfolders_do_not_hide_a_genuinely_missing_book() {
        let d = Disk::new();
        d.scan(&[
            "bad.cbz",
            "Hidden/S/one.cbz",
            "Hidden/S/two.cbz",
            "gone.cbz",
        ]);
        let root = d.dir.path();
        // They were all missing while the drive was away.
        d.scan(&[]);
        let gone = root.join("gone.cbz");
        std::fs::remove_file(&gone).unwrap();
        let unreadable = [root.join("bad.cbz"), root.join("Hidden")];
        assert_eq!(
            d.t.lib
                .finish_scan(d.root, &[gone], &unreadable, true)
                .unwrap(),
            1
        );
        let folder = &d.t.lib.roots().unwrap()[0];
        assert!(folder.scanned.is_some());
        assert_eq!(folder.missing, 1);
        assert_eq!(d.t.lib.forget_missing().unwrap(), 1);
        let remaining = d.t.lib.known_files(d.root).unwrap();
        assert_eq!(remaining.len(), 3);
        assert!(remaining.iter().all(|f| !f.missing && f.path.exists()));
    }

    #[test]
    fn a_listing_error_does_not_make_available_books_missing() {
        let d = Disk::new();
        let id = d.scan(&["one.cbz"]).titles[0];
        let folder = d.dir.path();
        let away = folder.with_extension("other");
        std::fs::rename(folder, &away).unwrap();
        std::fs::write(folder, b"not a directory").unwrap();
        let result = d.t.lib.check_root(d.root);
        std::fs::remove_file(folder).unwrap();
        std::fs::rename(&away, folder).unwrap();
        assert!(result.is_err());
        assert_eq!(d.t.lib.summary(id).unwrap().unwrap().counts.saved, 1);
        assert_eq!(d.t.lib.forget_missing().unwrap(), 0);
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
