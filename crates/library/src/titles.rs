//! Titles: arriving from sources, being looked at, being kept.
use crate::{
    Library,
    edit::{self, FieldEdit, TITLE_CHARS},
    row::{self, clip},
};
use std::{collections::HashMap, sync::Arc};
use sumiya_core::{
    Chapter, ChapterId, CollectionId, ContentKind, Event, Manga, MangaDetails, MangaId,
    MangaSummary, PackageName, Publication, ReadingState, Result, SourceChapter, SourceDetails,
    SourceId, SourceInfo, SourceManga, Timestamp, URL_BYTES, ensure, text,
};
use sumiya_database::{Connection, OptionalExtension, Transaction, params};

/// A source that lists more chapters than this is broken.
const CHAPTERS: usize = 20_000;

/// What a refresh brought.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DetailsChange {
    /// Chapters that were not there before, newest first.
    pub new: Vec<ChapterId>,
    /// Those among them that count as news: the title was in the library already.
    pub released: Vec<ChapterId>,
    pub removed: u32,
    /// Anything at all is different.
    pub changed: bool,
}

/// A guess at the kind of work, from its genres and its language.
pub(crate) fn guess_kind(genres: &[String], language: Option<&str>) -> ContentKind {
    for genre in genres {
        let kind = match text::title_key(genre).as_str() {
            "manga" => ContentKind::Manga,
            "manhwa" | "webtoon" | "webtoons" | "long strip" => ContentKind::Manhwa,
            "manhua" => ContentKind::Manhua,
            "comic" | "comics" | "western" | "graphic novel" => ContentKind::Comic,
            "artbook" | "art book" => ContentKind::Artbook,
            "novel" | "light novel" | "web novel" => ContentKind::Novel,
            _ => continue,
        };
        return kind;
    }
    match language.unwrap_or_default().split(['-', '_']).next() {
        Some("ja") => ContentKind::Manga,
        Some("ko") => ContentKind::Manhwa,
        Some("zh") => ContentKind::Manhua,
        _ => ContentKind::Unknown,
    }
}

fn fields(item: &SourceManga, language: Option<&str>) -> Vec<FieldEdit> {
    vec![
        FieldEdit::Title(item.title.clone()),
        FieldEdit::Author(item.author.clone()),
        FieldEdit::Artist(item.artist.clone()),
        FieldEdit::Description(item.description.clone()),
        FieldEdit::Genres(item.genres.clone()),
        FieldEdit::Publication(Publication::from_code(item.status)),
        FieldEdit::Kind(guess_kind(&item.genres, language)),
        FieldEdit::Language(language.map(str::to_owned)),
    ]
}

/// Update a title already known with what its source says now.
fn accept(
    tx: &Transaction<'_>,
    now: &Manga,
    item: &SourceManga,
    language: Option<&str>,
) -> Result<bool> {
    let mut news = fields(item, language);
    if now.kind != ContentKind::Unknown {
        // A guess must not replace a better answer found before.
        news.retain(|e| !matches!(e, FieldEdit::Kind(_)));
    }
    let mut changed = edit::accept(tx, now, news)?;
    let cover = item.cover.as_deref().filter(|c| c.len() <= URL_BYTES);
    if cover.is_some() && cover != now.cover_url.as_deref() {
        changed |= row::execute(
            tx,
            "UPDATE manga SET cover_url=?,cover_revision=cover_revision+(NOT custom_cover),
             tint=iif(custom_cover,tint,NULL) WHERE id=?",
            &[&cover, &now.id.0],
        )? > 0;
    }
    if item.memo.is_some() && item.memo != now.memo {
        row::execute(
            tx,
            "UPDATE manga SET memo=? WHERE id=?",
            &[&item.memo, &now.id.0],
        )?;
    }
    Ok(changed)
}

pub(crate) struct NewTitle<'a> {
    pub package: &'a str,
    pub source: SourceId,
    pub url: &'a str,
    pub cover: Option<&'a str>,
    pub memo: Option<&'a str>,
}
/// Insert a title with these fields. The title itself must be among them.
pub(crate) fn insert(
    tx: &Transaction<'_>,
    new: &NewTitle<'_>,
    fields: Vec<FieldEdit>,
) -> Result<MangaId> {
    let mut fields: Vec<_> = fields.into_iter().map(FieldEdit::clean).collect();
    let title = fields
        .iter()
        .find_map(|f| match f {
            FieldEdit::Title(t) if !t.is_empty() => Some(t.clone()),
            _ => None,
        })
        .unwrap_or_else(|| {
            new.url
                .rsplit(['/', '\\'])
                .find(|s| !s.is_empty())
                .unwrap_or("?")
                .to_owned()
        });
    fields.retain(|f| !matches!(f, FieldEdit::Title(_)));
    let id = MangaId(sumiya_database::next_manga_id(tx)?);
    tx.prepare_cached(
        "INSERT INTO manga(id,package,source,url,title,sort_key,cover_url,memo) VALUES(?,?,?,?,?,?,?,?)",
    )?
    .execute(params![
        id.0,
        new.package,
        new.source.0,
        new.url,
        title,
        text::sort_key(&title),
        new.cover,
        new.memo
    ])?;
    edit::as_source(tx, id, || edit::write_fields(tx, id, &fields))?;
    Ok(id)
}

fn find(
    db: &Connection,
    package: &PackageName,
    source: SourceId,
    url: &str,
) -> Result<Option<MangaId>> {
    let mut stmt =
        db.prepare_cached("SELECT id FROM manga WHERE package=? AND source=? AND url=?")?;
    let mut get = |package: &str| {
        stmt.query_row(params![package, source.0, url], |r| r.get(0).map(MangaId))
            .optional()
    };
    Ok(match get(package.as_str())? {
        Some(id) => Some(id),
        None => get(PackageName::unbound(source).as_str())?,
    })
}

/// Attach categories and tags, which live in tables of their own.
pub(crate) fn decorate(db: &Connection, list: &mut [MangaSummary]) -> Result<()> {
    if list.is_empty() {
        return Ok(());
    }
    // For a few titles look them up; for a whole library read the tables once.
    let few = (list.len() < 200).then(|| row::json_ids(list.iter().map(|m| m.id.0)));
    let filter = |column: &str| match few {
        Some(_) => format!("WHERE {column} IN (SELECT value FROM json_each(?1))"),
        None => "WHERE ?1 IS NULL".to_owned(),
    };
    let load = |sql: &str| -> Result<HashMap<i64, Vec<String>>> {
        let mut map: HashMap<i64, Vec<String>> = HashMap::new();
        let mut stmt = db.prepare_cached(sql)?;
        let mut rows = stmt.query([&few])?;
        while let Some(r) = rows.next()? {
            map.entry(r.get(0)?).or_default().push(r.get(1)?);
        }
        Ok(map)
    };
    let mut categories = load(&format!(
        "SELECT b.manga,c.name FROM membership b JOIN category c ON c.name=b.name {} ORDER BY c.position,c.name",
        filter("b.manga")
    ))?;
    let mut tags = load(&format!(
        "SELECT b.manga,t.name FROM manga_tag b JOIN tag t ON t.id=b.tag {} ORDER BY t.name",
        filter("b.manga")
    ))?;
    for m in list {
        m.categories = categories.remove(&m.id.0).unwrap_or_default();
        m.tags = tags.remove(&m.id.0).unwrap_or_default();
    }
    Ok(())
}
/// Summaries in the order of `ids`; titles that no longer exist are left out.
pub(crate) fn summaries_of(db: &Connection, ids: &[MangaId]) -> Result<Vec<MangaSummary>> {
    let mut found: HashMap<MangaId, MangaSummary> = row::collect(
        db,
        &format!(
            "SELECT {} FROM {} WHERE m.id IN (SELECT value FROM json_each(?))",
            row::SUMMARY,
            row::SUMMARY_FROM
        ),
        [row::manga_ids(ids)],
        row::summary,
    )?
    .into_iter()
    .map(|m| (m.id, m))
    .collect();
    let mut out: Vec<_> = ids.iter().filter_map(|id| found.remove(id)).collect();
    decorate(db, &mut out)?;
    Ok(out)
}

impl Library {
    /// Keep what a source listed, so each result has an identity. New titles stay out
    /// of the library; those in it only change when their own page is refreshed.
    pub fn upsert_listing(
        &self,
        source: &SourceInfo,
        items: &[SourceManga],
    ) -> Result<Vec<MangaId>> {
        let language = Some(source.language.as_str()).filter(|l| !l.is_empty());
        let mut changed = Vec::new();
        let ids = self.write(|tx| {
            let mut ids = Vec::with_capacity(items.len());
            for item in items {
                ensure!(
                    item.has_usable_url(),
                    Invalid,
                    "a listed title has no usable address"
                );
                let id = match find(tx, &source.package, source.id, &item.url)? {
                    Some(id) => {
                        let now = row::load_manga(tx, id)?;
                        if now.package != source.package {
                            tx.execute(
                                "UPDATE manga SET package=? WHERE id=?",
                                params![source.package.as_str(), id.0],
                            )?;
                        }
                        if !now.favorite && accept(tx, &now, item, language)? {
                            changed.push(id);
                        }
                        id
                    }
                    None => insert(
                        tx,
                        &NewTitle {
                            package: source.package.as_str(),
                            source: source.id,
                            url: &item.url,
                            cover: item.cover.as_deref().filter(|c| c.len() <= URL_BYTES),
                            memo: item.memo.as_deref(),
                        },
                        fields(item, language),
                    )?,
                };
                tx.prepare_cached(
                    "UPDATE manga SET listed=unixepoch() WHERE id=? AND listed IS NOT unixepoch()",
                )?
                .execute([id.0])?;
                ids.push(id);
            }
            Ok(ids)
        })?;
        self.changed(changed);
        Ok(ids)
    }

    /// Take over the page of a title: its description and its chapters.
    pub fn upsert_details(&self, id: MangaId, details: &SourceDetails) -> Result<DetailsChange> {
        let (change, chapters_changed) = self.write(|tx| {
            let now = row::load_manga(tx, id)?;
            let language: Option<String> = tx
                .prepare_cached("SELECT nullif(language,'') FROM source WHERE id=?")?
                .query_row([now.source.0], |r| r.get(0))
                .optional()?
                .flatten()
                .or_else(|| now.language.clone());
            let title_changed = accept(tx, &now, &details.manga, language.as_deref())?;
            let mut change = DetailsChange::default();
            merge_chapters(tx, &now, &details.chapters, &mut change)?;
            tx.execute(
                "UPDATE manga SET refreshed=? WHERE id=?",
                params![Timestamp::now().0, id.0],
            )?;
            let chapters_changed = change.changed;
            change.changed |= title_changed;
            Ok((change, chapters_changed))
        })?;
        if chapters_changed {
            self.emit(Event::Chapters(id, Vec::new()));
        }
        if change.changed {
            self.changed(vec![id]);
        }
        Ok(change)
    }

    pub fn manga(&self, id: MangaId) -> Result<Manga> {
        self.0.db.read(|db| row::load_manga(db, id))
    }

    /// Keep the returned handle while the page is open, even across a long absence.
    pub fn visit_title(&self, title: &Manga) -> Result<Arc<MangaId>> {
        let id = title.id;
        if !title.favorite && !title.source.is_local() {
            self.write(|tx| {
                Ok(tx
                    .prepare_cached("UPDATE manga SET listed=unixepoch() WHERE id=? RETURNING id")?
                    .query_row([id.0], |_| Ok(()))?)
            })?;
        }
        let mut visits = crate::lock(&self.0.visits);
        if let Some(visit) = visits.get(&id).and_then(|v| v.upgrade()) {
            return Ok(visit);
        }
        visits.retain(|_, v| v.strong_count() > 0);
        let visit = Arc::new(id);
        visits.insert(id, Arc::downgrade(&visit));
        Ok(visit)
    }

    /// Everything the page of a title shows.
    pub fn get(&self, id: MangaId) -> Result<MangaDetails> {
        self.fresh(|db| {
            let summary = summaries_of(db, &[id])?
                .pop()
                .ok_or_else(|| sumiya_core::Error::new(sumiya_core::ErrorKind::NotFound, format!("title {id}")))?;
            let manga = row::load_manga(db, id)?;
            let editions = match manga.work {
                Some(work) => crate::works::editions(db, work)?
                    .into_iter()
                    .filter(|m| m.id != id)
                    .collect(),
                None => Vec::new(),
            };
            Ok(MangaDetails {
                counts: summary.counts,
                source_name: summary.source_name,
                aliases: row::load_aliases(db, id)?,
                categories: summary.categories,
                tags: summary.tags,
                collections: row::collect(
                    db,
                    "SELECT i.collection FROM collection_item i JOIN collection c ON c.id=i.collection
                     WHERE i.manga=? ORDER BY c.position,c.name",
                    [id.0],
                    |r| r.get(0).map(CollectionId),
                )?,
                chapters: row::load_chapters(db, id)?,
                editions,
                seconds: db
                    .prepare_cached("SELECT coalesce(sum(seconds),0) FROM session WHERE manga=?")?
                    .query_row([id.0], |r| r.get::<_, i64>(0))?
                    .max(0) as u64,
                tint: summary.tint,
                manga,
            })
        })
    }

    /// One title as the library shows it, to refresh a single tile.
    pub fn summary(&self, id: MangaId) -> Result<Option<MangaSummary>> {
        Ok(self.summaries_of(&[id])?.pop())
    }
    /// Several titles, in the order asked for. Those that are gone are left out.
    pub fn summaries_of(&self, ids: &[MangaId]) -> Result<Vec<MangaSummary>> {
        self.read(|db| summaries_of(db, ids))
    }

    /// Put titles into the library or take them out. Reading progress stays either way.
    pub fn set_favorite(&self, ids: &[MangaId], favorite: bool) -> Result<()> {
        let done = self.write(|tx| {
            let list = row::manga_ids(ids);
            let done = row::execute(
                tx,
                "UPDATE manga SET favorite=?1,added=CASE WHEN ?1 THEN coalesce(added,unixepoch()) END,
                     listed=iif(?1,listed,unixepoch())
                 WHERE id IN (SELECT value FROM json_each(?2)) AND favorite!=?1",
                &[&favorite, &list],
            )?;
            if favorite && done < ids.len() {
                let missing: Option<i64> = tx.prepare_cached(
                    "SELECT value FROM json_each(?) WHERE NOT EXISTS(SELECT 1 FROM manga WHERE id=value) LIMIT 1",
                )?.query_row([&list], |r| r.get(0)).optional()?;
                if let Some(id) = missing {
                    return Err(sumiya_core::Error::new(sumiya_core::ErrorKind::NotFound, format!("title {id}")));
                }
            }
            Ok(done)
        })?;
        if done > 0 {
            self.emit(Event::Library);
        }
        Ok(())
    }
    pub fn set_state(&self, ids: &[MangaId], state: ReadingState) -> Result<()> {
        self.set_all(ids, "state", &state.code())
    }
    /// From 1 to 100, or nothing.
    pub fn set_rating(&self, ids: &[MangaId], rating: Option<u8>) -> Result<()> {
        self.set_all(
            ids,
            "rating",
            &rating.filter(|r| *r > 0).map(|r| r.min(100)),
        )
    }
    pub fn set_pinned(&self, ids: &[MangaId], pinned: bool) -> Result<()> {
        self.set_all(ids, "pinned", &pinned)
    }
    pub fn set_notes(&self, id: MangaId, notes: &str) -> Result<()> {
        let end = notes
            .char_indices()
            .nth(100_000)
            .map_or(notes.len(), |(i, _)| i);
        let notes = &notes[..end];
        let notes = if notes.trim().is_empty() { "" } else { notes };
        self.set_all(&[id], "notes", &notes)
    }
    fn set_all(
        &self,
        ids: &[MangaId],
        column: &str,
        value: &dyn sumiya_database::rusqlite::ToSql,
    ) -> Result<()> {
        let done = self.write(|tx| {
            row::collect(
                tx,
                &format!(
                    "UPDATE manga SET {column}=?1 WHERE id IN (SELECT value FROM json_each(?2)) AND {column} IS NOT ?1
                     RETURNING id"
                ),
                [value, &row::manga_ids(ids)],
                |r| r.get(0).map(MangaId),
            )
        })?;
        self.changed(done);
        Ok(())
    }

    /// Remove titles with their chapters and everything the reader did to them. Reading
    /// times stay in the statistics under the name of the title. Files that were saved
    /// are the caller's business.
    pub fn delete_titles(&self, ids: &[MangaId]) -> Result<()> {
        self.flush_progress()?;
        self.write(|tx| {
            for id in ids {
                let key: Option<String> = tx
                    .prepare_cached("SELECT json_array(source,url) FROM manga WHERE id=?")?
                    .query_row([id.0], |r| r.get(0))
                    .optional()?;
                if let Some(key) = key {
                    delete(tx, *id)?;
                    row::bury(tx, "manga", &key)?;
                }
            }
            Ok(())
        })?;
        self.emit(Event::Library);
        self.emit(Event::Queue);
        Ok(())
    }

    /// Forget titles that were only listed, or opened long ago and never read. Anything
    /// the reader did to a title keeps it.
    pub fn sweep(&self, days: u32) -> Result<usize> {
        let before = Timestamp::now().0 - i64::from(days) * 86_400;
        let mut after = 0;
        let mut removed = 0;
        let result = (|| {
            // Find the next range without the writer. Check eligibility under it.
            while let Some(last) = self.read(|db| {
                Ok(db
                    .prepare_cached(
                        "SELECT max(id) FROM (SELECT id FROM manga WHERE id>? AND NOT favorite
                     AND source!=0 AND listed<? ORDER BY id LIMIT 200)",
                    )?
                    .query_row([after, before], |r| r.get::<_, Option<i64>>(0))?)
            })? {
                if self.exec().stopping().is_cancelled() {
                    break;
                }
                self.flush_progress()?;
                removed += self.sweep_range(after, last, before)?;
                after = last;
            }
            Ok(removed)
        })();
        if removed > 0 {
            self.emit(Event::Library);
        }
        result
    }

    fn sweep_range(&self, after: i64, last: i64, before: i64) -> Result<usize> {
        self.write(|tx| {
            let mut idle = row::collect(
                tx,
                "SELECT m.id FROM manga m JOIN manga_stat t ON t.manga=m.id
                 WHERE m.id>? AND m.id<=? AND NOT m.favorite AND m.source!=0
                   AND t.visited IS NULL AND t.saved=0 AND t.bookmarks=0 AND t.unread=t.total
                   AND max(m.listed,coalesce(m.refreshed,0))<?
                   AND m.state=0 AND m.rating IS NULL AND m.notes='' AND NOT m.pinned AND NOT m.custom_cover
                   AND m.work IS NULL AND NOT EXISTS(SELECT 1 FROM work WHERE preferred=m.id)
                   AND NOT EXISTS(SELECT 1 FROM collection_item WHERE manga=m.id)
                   AND NOT EXISTS(SELECT 1 FROM membership WHERE manga=m.id)
                   AND NOT EXISTS(SELECT 1 FROM manga_tag WHERE manga=m.id)
                   AND NOT EXISTS(SELECT 1 FROM manga_override WHERE manga=m.id)
                   AND NOT EXISTS(SELECT 1 FROM tracking WHERE manga=m.id)
                   AND NOT EXISTS(SELECT 1 FROM track_queue WHERE manga=m.id)
                   AND NOT EXISTS(SELECT 1 FROM manga_alias WHERE manga=m.id)
                   AND NOT EXISTS(SELECT 1 FROM session WHERE manga=m.id)
                   AND NOT EXISTS(SELECT 1 FROM excluded_scanlator WHERE manga=m.id)
                   AND NOT EXISTS(SELECT 1 FROM setting WHERE key='book/'||m.id)
                   AND NOT EXISTS(SELECT 1 FROM chapter c WHERE c.manga=m.id AND (
                       c.progress>0 OR c.offset>0 OR c.finished
                       OR EXISTS(SELECT 1 FROM download WHERE chapter=c.id)
                       OR EXISTS(SELECT 1 FROM page_mark WHERE chapter=c.id)
                       OR EXISTS(SELECT 1 FROM session WHERE chapter=c.id)
                       OR EXISTS(SELECT 1 FROM ocr_region WHERE chapter=c.id AND edited)
                       OR EXISTS(SELECT 1 FROM setting WHERE key='chapter/'||c.id)))",
                [after, last, before],
                |r| r.get(0).map(MangaId),
            )?;
            {
                let visits = crate::lock(&self.0.visits);
                idle.retain(|id| visits.get(id).is_none_or(|v| v.strong_count() == 0));
            }
            for &id in &idle {
                delete(tx, id)?;
            }
            Ok(idle.len())
        })
    }
}

/// Remove a title and everything that hangs from it.
pub(crate) fn delete(tx: &Transaction<'_>, id: MangaId) -> Result<()> {
    row::execute(tx, "DELETE FROM chapter WHERE manga=?", &[&id.0])?;
    row::execute(tx, "DELETE FROM manga WHERE id=?", &[&id.0])?;
    Ok(())
}

/// A chapter as the source lists it, with what its title reveals.
struct Incoming<'a> {
    source: &'a SourceChapter,
    title: String,
    number: Option<f64>,
    volume: Option<f64>,
    scanlator: Option<String>,
}
impl<'a> Incoming<'a> {
    fn new(source: &'a SourceChapter) -> Self {
        let title = clip(&source.title, TITLE_CHARS).unwrap_or_default();
        Self {
            number: Some(source.number)
                .filter(|n| n.is_finite() && *n >= 0.)
                .or_else(|| text::chapter_number(&title)),
            volume: text::volume_number(&title),
            scanlator: source.scanlator.as_deref().and_then(|s| clip(s, 300)),
            title,
            source,
        }
    }
    /// What stays the same when a site changes its addresses.
    fn identity(&self) -> (String, Option<u64>, Option<String>) {
        identity(&self.title, self.number, self.scanlator.as_deref())
    }
}
fn identity(
    title: &str,
    number: Option<f64>,
    scanlator: Option<&str>,
) -> (String, Option<u64>, Option<String>) {
    (
        text::title_key(title),
        number.map(f64::to_bits),
        scanlator.map(text::fold),
    )
}

fn merge_chapters(
    tx: &Transaction<'_>,
    manga: &Manga,
    list: &[SourceChapter],
    change: &mut DetailsChange,
) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    let incoming: Vec<Incoming<'_>> = list
        .iter()
        .filter(|c| !c.url.is_empty() && c.url.len() <= URL_BYTES && seen.insert(c.url.as_str()))
        .take(CHAPTERS)
        .map(Incoming::new)
        .collect();
    if incoming.is_empty() {
        // An empty or unusable answer is far more often a broken site than a title without chapters.
        return Ok(());
    }
    let old = row::load_chapters(tx, manga.id)?;
    let by_url: HashMap<&str, &Chapter> = old.iter().map(|c| (c.url.as_str(), c)).collect();

    // Addresses change when a site is redone. A chapter that vanished and one that
    // appeared with the same name, number and group are the same chapter.
    let mut lost: HashMap<_, Vec<&Chapter>> = HashMap::new();
    for c in old.iter().filter(|c| !seen.contains(c.url.as_str())) {
        lost.entry(identity(&c.title, c.number, c.scanlator.as_deref()))
            .or_default()
            .push(c);
    }
    let mut fresh: HashMap<_, u32> = HashMap::new();
    for c in incoming
        .iter()
        .filter(|c| !by_url.contains_key(c.source.url.as_str()))
    {
        *fresh.entry(c.identity()).or_default() += 1;
    }
    let renamed = |c: &Incoming<'_>| -> Option<&Chapter> {
        let id = c.identity();
        match lost.get(&id)?.as_slice() {
            [only] if fresh.get(&id) == Some(&1) => Some(only),
            _ => None,
        }
    };

    let known = manga.refreshed.is_some() || !old.is_empty();
    let now = Timestamp::now();
    let mut order: Vec<(ChapterId, Option<f64>)> = Vec::with_capacity(incoming.len());
    let mut matched = std::collections::HashSet::new();
    // Insert triggers can advance the latest arrival but a correction or removal
    // can move it back. Include every retained chapter as we merge the list.
    let mut latest = None;
    for c in &incoming {
        let uploaded = c.source.uploaded_at();
        let existing = by_url
            .get(c.source.url.as_str())
            .copied()
            .or_else(|| renamed(c));
        let id = if let Some(was) = existing {
            matched.insert(was.id);
            latest = latest.max(was.fetched.or(uploaded).or(was.uploaded));
            let same = was.url == c.source.url
                && was.title == c.title
                && was.number == c.number
                && was.volume == c.volume
                && was.scanlator == c.scanlator
                && (uploaded.is_none() || was.uploaded == uploaded)
                && was.memo == c.source.memo;
            if !same {
                change.changed = true;
                row::execute(
                    tx,
                    "UPDATE chapter SET url=?,title=?,number=?,volume=?,scanlator=?,uploaded=coalesce(?,uploaded),memo=? WHERE id=?",
                    &[
                        &c.source.url,
                        &c.title,
                        &c.number,
                        &c.volume,
                        &c.scanlator,
                        &uploaded.map(|t| t.0),
                        &c.source.memo,
                        &was.id.0,
                    ],
                )?;
            }
            was.id
        } else {
            change.changed = true;
            // The first time a title is opened its chapters did not just arrive.
            let fetched = (known || uploaded.is_none()).then_some(now);
            latest = latest.max(fetched.or(uploaded));
            let id = ChapterId(sumiya_database::next_chapter_id(tx)?);
            tx.prepare_cached(
                "INSERT INTO chapter(id,manga,url,title,number,volume,scanlator,uploaded,fetched,memo,position)
                 VALUES(?,?,?,?,?,?,?,?,?,?,-1)",
            )?
            .execute(params![
                id.0,
                manga.id.0,
                c.source.url,
                c.title,
                c.number,
                c.volume,
                c.scanlator,
                uploaded.map(|t| t.0),
                fetched.map(Timestamp::get),
                c.source.memo
            ])?;
            change.new.push(id);
            if known && manga.favorite {
                row::execute(
                    tx,
                    "INSERT OR IGNORE INTO release(chapter,manga,detected) VALUES(?,?,?)",
                    &[&id.0, &manga.id.0, &now.0],
                )?;
                change.released.push(id);
            }
            id
        };
        order.push((id, c.number));
    }

    // Chapters the source no longer lists stay when the reader has something in them.
    for c in old.iter().filter(|c| !matched.contains(&c.id)) {
        let gone = row::execute(
            tx,
            "DELETE FROM chapter WHERE id=?1 AND NOT offline AND NOT finished AND NOT bookmark AND progress=0
             AND visited IS NULL AND NOT EXISTS(SELECT 1 FROM page_mark WHERE chapter=?1)
             AND NOT EXISTS(SELECT 1 FROM download WHERE chapter=?1)",
            &[&c.id.0],
        )?;
        if gone > 0 {
            change.removed += 1;
            change.changed = true;
            continue;
        }
        latest = latest.max(c.fetched.or(c.uploaded));
        // Back to its place among the others: before the first older one.
        let place = c
            .number
            .and_then(|n| order.iter().position(|(_, o)| o.is_some_and(|o| o < n)));
        order.insert(place.unwrap_or(order.len()), (c.id, c.number));
    }
    change.changed |= row::execute(
        tx,
        "UPDATE manga_stat SET latest=?1 WHERE manga=?2 AND latest IS NOT ?1",
        &[&latest.map(Timestamp::get), &manga.id.0],
    )? > 0;
    let places: HashMap<ChapterId, i64> = old.iter().map(|c| (c.id, c.position)).collect();
    for (position, (id, _)) in order.iter().enumerate() {
        let position = position as i64;
        if places.get(id) != Some(&position) {
            change.changed = true;
            row::execute(
                tx,
                "UPDATE chapter SET position=? WHERE id=?",
                &[&position, &id.0],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use crate::{MangaField, Mark};
    use sumiya_core::Alias;

    #[test]
    fn listings_wait_outside_and_details_fill_in() {
        let t = Fixture::new();
        let source = info(7, "en");
        let ids = t
            .lib
            .upsert_listing(&source, &[item("/a", "The City"), item("/b", "Other")])
            .unwrap();
        assert_eq!(t.lib.summaries(&Default::default()).unwrap().len(), 0);
        t.lib.set_favorite(&ids[..1], true).unwrap();
        // A listing renames strangers, not titles of the library.
        let again = t
            .lib
            .upsert_listing(&source, &[item("/a", "Changed"), item("/b", "Changed too")])
            .unwrap();
        assert_eq!(again, ids);
        assert_eq!(t.lib.manga(ids[0]).unwrap().title, "The City");
        assert_eq!(t.lib.manga(ids[1]).unwrap().title, "Changed too");

        let mut details = SourceDetails {
            manga: SourceManga {
                author: Some("A. One, B. Two".into()),
                genres: vec!["Drama".into(), "drama".into(), "Manhwa".into()],
                status: 1,
                cover: Some("https://example.org/1.jpg".into()),
                ..item("/a", "The City")
            },
            chapters: vec![
                chapter("/2", "Ch. 2", 2.),
                chapter("/1", "Vol. 1 Ch. 1", -1.),
            ],
        };
        let first = t.lib.upsert_details(ids[0], &details).unwrap();
        assert_eq!((first.new.len(), first.released.len()), (2, 0));
        let page = t.lib.get(ids[0]).unwrap();
        assert_eq!(page.manga.genres, ["Drama", "Manhwa"]);
        assert_eq!(
            (page.manga.kind, page.manga.publication),
            (ContentKind::Manhwa, Publication::Ongoing)
        );
        assert_eq!(
            (page.chapters[1].number, page.chapters[1].volume),
            (Some(1.), Some(1.))
        );
        assert_eq!(page.counts.total, 2);

        // Same answer, nothing to announce.
        t.events();
        assert_eq!(
            t.lib.upsert_details(ids[0], &details).unwrap(),
            DetailsChange::default()
        );
        assert!(t.events().is_empty());

        details.chapters.insert(0, chapter("/3", "Ch. 3", 3.));
        let next = t.lib.upsert_details(ids[0], &details).unwrap();
        assert_eq!(
            (next.new.len(), next.released.clone()),
            (1, next.new.clone())
        );
        let page = t.lib.get(ids[0]).unwrap();
        assert_eq!(
            page.chapters
                .iter()
                .map(|c| c.number.unwrap())
                .collect::<Vec<_>>(),
            [3., 2., 1.]
        );
        assert_eq!(page.manga.cover_revision, 1);
    }

    #[test]
    fn latest_arrival_follows_corrected_and_withdrawn_chapters() {
        let t = Fixture::new();
        let id = t
            .lib
            .upsert_listing(&info(7, "en"), &[item("/t", "T")])
            .unwrap()[0];
        let mut details = SourceDetails {
            manga: item("/t", "T"),
            chapters: vec![chapter("/2", "Ch. 2", 2.), chapter("/1", "Ch. 1", 1.)],
        };
        details.chapters[0].uploaded = 300_000;
        details.chapters[1].uploaded = 200_000;
        let refresh = |details: &SourceDetails| {
            t.lib.upsert_details(id, details).unwrap();
            t.lib.summary(id).unwrap().unwrap().counts.latest
        };
        assert_eq!(refresh(&details), Some(Timestamp(300)));
        details.chapters[0].uploaded = 100_000;
        details.chapters[1].uploaded = 0; // Unknown now: keep the previously supplied date.
        assert_eq!(refresh(&details), Some(Timestamp(200)));
        details.chapters.pop();
        assert_eq!(refresh(&details), Some(Timestamp(100)));
        details.chapters.push(chapter("/3", "Ch. 3", 3.));
        let received = refresh(&details);
        assert_eq!(received, t.lib.chapters(id).unwrap()[1].fetched);
        details.chapters[1].uploaded = 5_000;
        assert_eq!(refresh(&details), received);
    }

    #[test]
    fn a_response_without_usable_chapters_does_not_remove_them() {
        let t = Fixture::new();
        let id = t.title(&["2", "1"]);
        let before = t.lib.chapters(id).unwrap();
        let details = SourceDetails {
            manga: item("/t", "T"),
            chapters: vec![chapter("", "Ch. 3", 3.)],
        };
        let change = t.lib.upsert_details(id, &details).unwrap();
        assert_eq!(change.removed, 0);
        assert_eq!(t.lib.chapters(id).unwrap(), before);
    }

    #[test]
    fn vanished_chapters_stay_only_when_they_matter() {
        let t = Fixture::new();
        let id = t.title(&["5", "4", "3", "2", "1"]);
        let c = t.lib.chapters(id).unwrap();
        t.lib.mark(&[c[1].id], Mark::Read).unwrap();
        let list = |names: &[&str]| SourceDetails {
            manga: item("/t", "T"),
            chapters: names
                .iter()
                .map(|n| chapter(&format!("/{n}"), &format!("Ch. {n}"), n.parse().unwrap()))
                .collect(),
        };
        let change = t.lib.upsert_details(id, &list(&["5", "3", "1"])).unwrap();
        assert_eq!((change.removed, change.new.len()), (1, 0));
        let numbers = |t: &Fixture| {
            t.lib
                .chapters(id)
                .unwrap()
                .iter()
                .map(|c| c.number.unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(numbers(&t), [5., 4., 3., 1.]);
        // A site that answers with nothing is not believed.
        t.lib.upsert_details(id, &list(&[])).unwrap();
        assert_eq!(numbers(&t), [5., 4., 3., 1.]);
        // New addresses for the same chapters keep what was read.
        let mut moved = list(&["5", "4", "3", "1"]);
        for c in &mut moved.chapters {
            c.url = format!("/new{}", c.url);
        }
        let change = t.lib.upsert_details(id, &moved).unwrap();
        assert_eq!((change.new.len(), change.removed), (0, 0));
        let after = t.lib.chapters(id).unwrap();
        assert!(after[1].finished && after[1].url == "/new/4" && after[1].id == c[1].id);
    }

    #[test]
    fn edits_survive_refreshes_and_can_be_undone() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        t.lib
            .edit(
                id,
                vec![
                    FieldEdit::Title("Mine".into()),
                    FieldEdit::Genres(vec!["Weird".into()]),
                ],
            )
            .unwrap();
        let details = SourceDetails {
            manga: SourceManga {
                genres: vec!["Action".into()],
                ..item("/t", "Theirs")
            },
            chapters: vec![chapter("/1", "Ch. 1", 1.)],
        };
        t.lib.upsert_details(id, &details).unwrap();
        let m = t.lib.manga(id).unwrap();
        assert_eq!((m.title.as_str(), m.genres[0].as_str()), ("Mine", "Weird"));
        assert_eq!(
            t.lib.edited(id).unwrap(),
            [MangaField::Title, MangaField::Genres]
        );
        t.lib
            .reset(id, &[MangaField::Title, MangaField::Genres])
            .unwrap();
        let m = t.lib.manga(id).unwrap();
        assert_eq!(
            (m.title.as_str(), m.genres[0].as_str()),
            ("Theirs", "Action")
        );
        assert!(t.lib.edited(id).unwrap().is_empty());
        assert!(t.lib.edit(id, vec![FieldEdit::Title("  ".into())]).is_err());
    }

    #[test]
    fn covers_have_revisions() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        let first = t.lib.set_custom_cover(id, true).unwrap();
        t.lib.set_tint(id, first, 0x12_3456).unwrap();
        assert_eq!(t.lib.summary(id).unwrap().unwrap().tint, Some(0x12_3456));
        let details = SourceDetails {
            manga: SourceManga {
                cover: Some("https://example.org/n.jpg".into()),
                ..item("/t", "T")
            },
            chapters: Vec::new(),
        };
        t.lib.upsert_details(id, &details).unwrap();
        assert_eq!(t.lib.manga(id).unwrap().cover_revision, first);
        let second = t.lib.set_custom_cover(id, false).unwrap();
        t.lib.set_tint(id, first, 1).unwrap();
        assert_eq!(
            (second, t.lib.summary(id).unwrap().unwrap().tint),
            (first + 1, None)
        );
    }

    #[test]
    fn bulk_changes_announce_only_what_changed() {
        let t = Fixture::new();
        let (a, b) = (t.title_at("/a", "A", &["1"]), t.title_at("/b", "B", &["1"]));
        t.lib.set_state(&[a], ReadingState::Paused).unwrap();
        t.events();
        t.lib.set_state(&[a, b], ReadingState::Paused).unwrap();
        assert_eq!(t.events(), [Event::Manga(vec![b])]);
        t.lib.set_rating(&[a], Some(200)).unwrap();
        t.lib.set_notes(a, " good ").unwrap();
        t.lib.set_pinned(&[a], true).unwrap();
        let m = t.lib.manga(a).unwrap();
        assert_eq!(
            (m.rating, m.notes.as_str(), m.pinned),
            (Some(100), " good ", true)
        );
        t.lib.set_notes(a, " \n ").unwrap();
        assert!(t.lib.manga(a).unwrap().notes.is_empty());
        t.lib
            .add_aliases(
                a,
                &[Alias {
                    title: "Alpha".into(),
                    language: Some("en".into()),
                }],
            )
            .unwrap();
        assert_eq!(t.lib.get(a).unwrap().aliases.len(), 1);
    }

    #[test]
    fn a_new_title_cannot_inherit_deleted_covers_pages_or_preferences() {
        let t = Fixture::new();
        let old = t.title(&["1"]);
        let chapter = t.lib.chapters(old).unwrap()[0].id;
        t.lib
            .write(|tx| {
                tx.execute(
                    "INSERT INTO setting VALUES('chapter/'||?,'{}')",
                    [chapter.0],
                )?;
                tx.execute("DELETE FROM chapter WHERE id=?", [chapter.0])?;
                Ok(())
            })
            .unwrap();
        t.lib.delete_titles(&[old]).unwrap();
        let new = t.title_at("/another", "Another", &["2"]);
        assert_ne!(new, old);
        assert_ne!(t.lib.chapters(new).unwrap()[0].id, chapter);
        assert_eq!(
            t.lib
                .read(|db| Ok(db.query_row(
                    "SELECT count(*) FROM setting WHERE key='chapter/'||?",
                    [chapter.0],
                    |r| r.get::<_, i64>(0),
                )?))
                .unwrap(),
            0
        );
    }

    #[test]
    fn deleting_leaves_reading_times() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        let chapter = t.lib.chapters(id).unwrap()[0].id;
        t.lib
            .save_session(&crate::SessionRecord {
                manga: id,
                chapter,
                started: Timestamp(1_700_000_000),
                seconds: 60,
                pages: 3,
                completed: true,
            })
            .unwrap();
        t.lib.delete_titles(&[id, MangaId(999)]).unwrap();
        assert!(t.lib.manga(id).is_err());
        let zone = crate::Zone::fixed(0);
        let stats = t
            .lib
            .statistics(crate::StatsRange::default(), &zone)
            .unwrap();
        assert_eq!(
            (stats.titles[0].title.as_str(), stats.totals.seconds),
            ("T", 60)
        );
        assert!(t.lib.database().check().unwrap().ok);
    }

    /// The queries every screen starts with must follow an index, however large the
    /// library: none may read all chapters, and pages must not sort first.
    #[test]
    fn hot_queries_follow_an_index() {
        let t = Fixture::new();
        t.lib
            .database()
            .read(|db| {
                let shelf = format!(
                    "SELECT {} FROM {} WHERE m.favorite=1 ORDER BY m.pinned DESC,m.sort_key,m.id",
                    row::SUMMARY,
                    row::SUMMARY_FROM
                );
                for (sql, index, sorts) in [
                    (shelf.as_str(), "manga_shelf", false),
                    (crate::history::PAGE, "chapter_visited", false),
                    (crate::releases::FEED, "release_time", false),
                    (crate::releases::CALENDAR, "chapter_date", true),
                ] {
                    let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let count = stmt.parameter_count();
                    let plan = stmt
                        .query_map(
                            sumiya_database::rusqlite::params_from_iter(vec![1i64; count]),
                            |r| r.get::<_, String>(3),
                        )?
                        .collect::<sumiya_database::rusqlite::Result<Vec<_>>>()?
                        .join("\n");
                    assert!(plan.contains(index), "{sql}\n{plan}");
                    assert!(!plan.contains("SCAN"), "{sql}\n{plan}");
                    assert!(sorts || !plan.contains("TEMP B-TREE"), "{sql}\n{plan}");
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn a_sweep_keeps_preferred_editions_and_corrected_text_across_batches() {
        let t = Fixture::new();
        let other = t.title_at("/other", "Other", &["1"]);
        let chosen = t.title_at("/chosen", "Chosen", &["1"]);
        let edited = t.title_at("/edited", "Edited", &["1"]);
        t.lib.group_editions(&[other, chosen], false).unwrap();
        t.lib.prefer_edition(chosen).unwrap();
        t.lib.set_favorite(&[chosen, edited], false).unwrap();
        t.lib.write(|tx| {
            tx.execute("INSERT INTO ocr_page SELECT id,0,'text','en',1 FROM chapter WHERE manga=?", [edited.0])?;
            tx.execute("INSERT INTO ocr_region(chapter,page,position,x,y,w,h,vertical,text,edited)
                        SELECT id,0,0,0,0,10,10,0,'corrected',1 FROM chapter WHERE manga=?", [edited.0])?;
            tx.execute_batch(
                "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<450)
                 INSERT INTO manga(package,source,url,title) SELECT 'pkg7',7,'/stale/'||i,'Old' FROM n;
                 UPDATE manga SET listed=1,refreshed=1;",
            )?;
            Ok(())
        }).unwrap();
        t.events();
        assert_eq!(t.lib.sweep(30).unwrap(), 450);
        assert_eq!(t.events(), [Event::Library]);
        assert_eq!(t.all(), [other, chosen, edited]);
        assert_eq!(
            t.lib
                .editions(t.lib.manga(other).unwrap().work.unwrap())
                .unwrap()[0]
                .id,
            chosen
        );
    }

    #[test]
    fn sweeping_removes_only_strangers() {
        let t = Fixture::new();
        let source = info(7, "en");
        let ids = t
            .lib
            .upsert_listing(
                &source,
                &[item("/x", "X"), item("/y", "Y"), item("/z", "Z")],
            )
            .unwrap();
        t.lib.set_rating(&ids[1..2], Some(50)).unwrap();
        t.lib.set_favorite(&ids[2..], true).unwrap();
        let marked = t.title_at("/marked", "Marked", &["1"]);
        let reading = t.title_at("/read", "Reading", &["1"]);
        let hidden = t.title_at("/hidden", "Hidden", &["1"]);
        t.lib
            .set_favorite(&[marked, reading, hidden], false)
            .unwrap();
        t.lib.hide_group(hidden, "Other", true).unwrap();
        t.lib
            .write(|tx| {
                tx.execute("UPDATE manga SET listed=1,refreshed=1", [])?;
                tx.execute(
                    "INSERT INTO page_mark(chapter,page) SELECT id,0 FROM chapter WHERE manga=?",
                    [marked.0],
                )?;
                tx.execute("UPDATE chapter SET progress=2 WHERE manga=?", [reading.0])?;
                Ok(())
            })
            .unwrap();
        t.lib
            .upsert_listing(&source, &[item("/fresh", "Fresh")])
            .unwrap();
        t.events();
        assert_eq!(t.lib.sweep(30).unwrap(), 1);
        assert_eq!(t.events(), [Event::Library]);
        assert_eq!(t.lib.sweep(30).unwrap(), 0);
        assert!(t.events().is_empty());
        assert!(t.lib.manga(ids[0]).is_err());
        assert!(t.lib.manga(ids[1]).is_ok() && t.lib.manga(ids[2]).is_ok());
    }
}
