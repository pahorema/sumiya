//! From database rows to the models of `sumiya-core`.
use std::path::PathBuf;
use sumiya_core::{
    Alias, Chapter, ChapterId, ContentKind, Manga, MangaCounts, MangaId, MangaSummary, PackageName,
    Publication, ReadingState, Result, SourceId, Timestamp, WorkId,
};
use sumiya_database::{
    Connection, Row, params,
    rusqlite::{self, ToSql},
};

type Sql<T> = rusqlite::Result<T>;

/// For queries over `manga m`.
pub const MANGA: &str = "m.id,m.package,m.source,m.url,m.title,m.author,m.artist,m.description,m.genres,
    m.publication,m.kind,m.cover_url,m.language,m.year,m.publisher,m.memo,m.favorite,m.state,m.rating,m.pinned,
    m.notes,m.work,m.added,m.refreshed,m.cover_revision";
pub fn manga(r: &Row<'_>) -> Sql<Manga> {
    Ok(Manga {
        id: MangaId(r.get(0)?),
        package: PackageName(r.get(1)?),
        source: SourceId(r.get(2)?),
        url: r.get(3)?,
        title: r.get(4)?,
        author: r.get(5)?,
        artist: r.get(6)?,
        description: r.get(7)?,
        genres: list(r, 8)?,
        publication: Publication::from_code(r.get(9)?),
        kind: ContentKind::from_code(r.get(10)?),
        cover_url: r.get(11)?,
        language: r.get(12)?,
        year: r.get(13)?,
        publisher: r.get(14)?,
        memo: r.get(15)?,
        favorite: r.get(16)?,
        state: ReadingState::from_code(r.get(17)?),
        rating: r.get(18)?,
        pinned: r.get(19)?,
        notes: r.get(20)?,
        work: r.get::<_, Option<i64>>(21)?.map(WorkId),
        added: time(r, 22)?,
        refreshed: time(r, 23)?,
        cover_revision: r.get(24)?,
    })
}
pub fn load_manga(db: &Connection, id: MangaId) -> Result<Manga> {
    Ok(db
        .prepare_cached(&format!("SELECT {MANGA} FROM manga m WHERE m.id=?"))?
        .query_row([id.0], manga)?)
}

/// For queries over `manga m JOIN manga_stat t ON t.manga=m.id LEFT JOIN source s ON s.id=m.source`.
pub const SUMMARY: &str = "m.id,m.work,m.package,m.source,s.name,m.title,m.author,m.artist,m.genres,
    m.publication,m.kind,m.language,m.year,m.favorite,m.state,m.rating,m.pinned,t.total,t.unread,t.saved,
    t.bookmarks,t.visited,t.latest,m.added,m.cover_revision,m.tint,iif(m.source=0,m.url,NULL)";
pub const SUMMARY_FROM: &str =
    "manga m JOIN manga_stat t ON t.manga=m.id LEFT JOIN source s ON s.id=m.source";
pub fn summary(r: &Row<'_>) -> Sql<MangaSummary> {
    Ok(MangaSummary {
        id: MangaId(r.get(0)?),
        work: r.get::<_, Option<i64>>(1)?.map(WorkId),
        package: PackageName(r.get(2)?),
        source: SourceId(r.get(3)?),
        source_name: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
        title: r.get(5)?,
        author: r.get(6)?,
        artist: r.get(7)?,
        genres: list(r, 8)?,
        publication: Publication::from_code(r.get(9)?),
        kind: ContentKind::from_code(r.get(10)?),
        language: r.get(11)?,
        year: r.get(12)?,
        favorite: r.get(13)?,
        state: ReadingState::from_code(r.get(14)?),
        rating: r.get(15)?,
        pinned: r.get(16)?,
        counts: MangaCounts {
            total: r.get(17)?,
            unread: r.get(18)?,
            saved: r.get(19)?,
            bookmarks: r.get(20)?,
            visited: time(r, 21)?,
            latest: time(r, 22)?,
        },
        added: time(r, 23)?,
        cover_revision: r.get(24)?,
        tint: r.get(25)?,
        categories: Vec::new(),
        tags: Vec::new(),
        path: r.get::<_, Option<String>>(26)?.map(PathBuf::from),
    })
}

/// For queries over `chapter c`.
pub const CHAPTER: &str = "c.id,c.manga,c.url,c.title,c.number,c.volume,c.scanlator,c.language,c.uploaded,
    c.fetched,c.memo,c.position,c.pages,c.offline,c.progress,c.offset,c.visited,c.finished,c.bookmark,c.bytes";
pub fn chapter(r: &Row<'_>) -> Sql<Chapter> {
    Ok(Chapter {
        id: ChapterId(r.get(0)?),
        manga: MangaId(r.get(1)?),
        url: r.get(2)?,
        title: r.get(3)?,
        number: r.get(4)?,
        volume: r.get(5)?,
        scanlator: r.get(6)?,
        language: r.get(7)?,
        uploaded: time(r, 8)?,
        fetched: time(r, 9)?,
        memo: r.get(10)?,
        position: r.get(11)?,
        pages: r.get(12)?,
        offline: r.get(13)?,
        progress: r.get(14)?,
        offset: r.get(15)?,
        visited: time(r, 16)?,
        finished: r.get(17)?,
        bookmark: r.get(18)?,
        bytes: r.get::<_, i64>(19)?.max(0) as u64,
    })
}
pub fn load_chapters(db: &Connection, id: MangaId) -> Result<Vec<Chapter>> {
    collect(
        db,
        &format!("SELECT {CHAPTER} FROM chapter c WHERE c.manga=? ORDER BY c.position,c.id"),
        [id.0],
        chapter,
    )
}

/// The chapters a reader sees: without the groups hidden for the title, but always with
/// the one that is open.
pub fn load_shown(db: &Connection, id: MangaId, open: Option<ChapterId>) -> Result<Vec<Chapter>> {
    collect(
        db,
        &format!(
            "SELECT {CHAPTER} FROM chapter c WHERE c.manga=?1 AND (NOT c.hidden OR c.id IS ?2) ORDER BY c.position,c.id"
        ),
        sumiya_database::rusqlite::params![id.0, open.map(|c| c.0)],
        chapter,
    )
}

pub fn time(r: &Row<'_>, column: usize) -> Sql<Option<Timestamp>> {
    Ok(r.get::<_, Option<i64>>(column)?.map(Timestamp))
}
fn list(r: &Row<'_>, column: usize) -> Sql<Vec<String>> {
    Ok(match r.get_ref(column)?.as_str() {
        Ok("[]") | Err(_) => Vec::new(),
        Ok(raw) => serde_json::from_str(raw).unwrap_or_default(),
    })
}
pub fn load_aliases(db: &Connection, id: MangaId) -> Result<Vec<Alias>> {
    collect(
        db,
        "SELECT title,language FROM manga_alias WHERE manga=?",
        [id.0],
        |r| {
            Ok(Alias {
                title: r.get(0)?,
                language: r.get(1)?,
            })
        },
    )
}

/// All rows of a query whose text stays the same between calls.
pub fn collect<T>(
    db: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    f: impl FnMut(&Row<'_>) -> Sql<T>,
) -> Result<Vec<T>> {
    let mut stmt = db.prepare_cached(sql)?;
    let rows = stmt.query_map(params, f)?;
    Ok(rows.collect::<Sql<_>>()?)
}
/// All rows of a query put together on the spot.
pub fn collect_with<T>(
    db: &Connection,
    sql: &str,
    params: &[rusqlite::types::Value],
    f: impl FnMut(&Row<'_>) -> Sql<T>,
) -> Result<Vec<T>> {
    let mut stmt = db.prepare_cached(sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params), f)?;
    Ok(rows.collect::<Sql<_>>()?)
}
pub fn count(db: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<u32> {
    Ok(db
        .prepare_cached(sql)?
        .query_row(params, |r| r.get::<_, i64>(0))?
        .try_into()?)
}

/// Identifiers for `IN (SELECT value FROM json_each(?))`.
pub fn json_ids(ids: impl IntoIterator<Item = i64>) -> String {
    let mut out = String::from("[");
    for id in ids {
        if out.len() > 1 {
            out.push(',');
        }
        out.push_str(&id.to_string());
    }
    out.push(']');
    out
}
pub fn manga_ids(ids: &[MangaId]) -> String {
    json_ids(ids.iter().map(|id| id.0))
}
pub fn chapter_ids(ids: &[ChapterId]) -> String {
    json_ids(ids.iter().map(|id| id.0))
}

/// Remember that something was deleted, for the synchronisation with other computers.
pub fn bury(db: &Connection, kind: &str, key: &str) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO tombstone(kind,key,at) VALUES(?,?,CAST(unixepoch('subsec')*1000 AS INTEGER))
         ON CONFLICT(kind,key) DO UPDATE SET at=excluded.at",
    )?
    .execute(params![kind, key])?;
    Ok(())
}
pub fn unbury(db: &Connection, kind: &str, key: &str) -> Result<()> {
    db.prepare_cached("DELETE FROM tombstone WHERE kind=? AND key=? COLLATE NOCASE")?
        .execute([kind, key])?;
    Ok(())
}

pub fn execute(db: &Connection, sql: &str, params: &[&dyn ToSql]) -> Result<usize> {
    Ok(db.prepare_cached(sql)?.execute(params)?)
}

/// At most `max` characters, trimmed; nothing when nothing is left.
pub fn clip(s: &str, max: usize) -> Option<String> {
    let s = s.trim();
    let end = s.char_indices().nth(max).map_or(s.len(), |(i, _)| i);
    let s = s[..end].trim_end();
    (!s.is_empty()).then(|| s.to_owned())
}
/// "A. Uno, B. Due" names two people.
pub fn people(names: &str) -> impl Iterator<Item = &str> {
    names
        .split([',', ';'])
        .map(str::trim)
        .filter(|n| !n.is_empty())
}
