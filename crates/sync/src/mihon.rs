//! Backups of Mihon and of the applications that share its format, read and written.
//! Only data is taken: never code, never trust in a repository, never a login.
use crate::{
    proto::{self, Metadata, TITLE, TITLE_CHAPTER, walk},
    record::{Field, INFO, Kind, Record, Section},
    restore::{Choice, RestoreReport, restore},
    tables::{
        ChapterInfo, MangaInfo, Reading, Row, Scope, SessionData, Tables, TrackLink, Want,
        chapter_key, manga_key, thousandths,
    },
};
use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
use prost::Message;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};
use sumiya_core::{
    ContentKind, Context, Ctl, Error, ErrorKind, Mode, Preferences, ReadingState, Result, SourceId,
    Timestamp, ensure, text,
};
use sumiya_database::{Connection, Database, OptionalExtension, Transaction, params, rusqlite};

/// Unpacked. The largest libraries stay well below.
const MAX_BYTES: u64 = 256 << 20;
const MAX_TITLES: usize = 200_000;
/// A chapter can take as little as two bytes in the file but hundreds in memory.
const MAX_CHAPTERS: usize = 100_000;
const MAX_ALL_CHAPTERS: usize = 5_000_000;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct MihonContents {
    pub titles: Vec<MihonTitle>,
    pub categories: Vec<String>,
    pub sources: Vec<MihonSource>,
    /// Repositories of extensions the other application used.
    pub repositories: Vec<MihonRepository>,
    pub chapters: u32,
    pub history: u32,
    pub tracking: u32,
    /// Settings of the other application, which mean nothing here.
    pub ignored_preferences: u32,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MihonTitle {
    /// For [`Choice::titles`].
    pub key: String,
    pub source: SourceId,
    pub title: String,
    pub favorite: bool,
    pub chapters: u32,
    pub read: u32,
    /// Already in this profile.
    pub known: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MihonSource {
    pub id: SourceId,
    pub name: String,
    pub titles: u32,
    pub installed: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MihonRepository {
    pub name: String,
    pub url: String,
    pub fingerprint: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MihonExport {
    pub path: PathBuf,
    pub titles: u32,
    pub chapters: u32,
    /// Books on disk have no place in this format.
    pub skipped: u32,
}

fn broken() -> Error {
    Error::new(ErrorKind::Corrupt, "not a backup of Mihon").key("error-backup-format")
}
fn open(path: &Path) -> Result<Vec<u8>> {
    let mut source = BufReader::new(File::open(path)?);
    let gzip = source.fill_buf()?.starts_with(&[0x1f, 0x8b]);
    let mut raw = Vec::new();
    let input: &mut dyn Read = if gzip {
        &mut MultiGzDecoder::new(source)
    } else {
        &mut source
    };
    input.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_BYTES,
        Unsupported,
        "the backup is too large"
    );
    // Older applications wrote JSON, which has nothing in common with this.
    if raw.first() == Some(&b'{') {
        return Err(broken());
    }
    Ok(raw)
}
/// Split a backup into its titles, still encoded, and the rest.
fn split(raw: &[u8]) -> Result<(Vec<&[u8]>, Metadata)> {
    let mut titles = Vec::new();
    let mut rest = Vec::new();
    let mut metadata_fields = 0;
    let mut invalid_title = false;
    walk(raw, &mut |number, content, whole| {
        match (number, content) {
            (TITLE, Some(content)) => titles.push(content),
            (TITLE, None) => {
                invalid_title = true;
                return false;
            }
            _ => {
                metadata_fields += 1;
                rest.extend_from_slice(whole);
            }
        }
        titles.len() <= MAX_TITLES && metadata_fields <= MAX_TITLES
    })
    .ok_or_else(broken)?;
    if invalid_title {
        return Err(broken());
    }
    ensure!(titles.len() <= MAX_TITLES, Unsupported, "too many titles");
    // Empty category and preference messages cost only a few bytes on disk.
    ensure!(
        metadata_fields <= MAX_TITLES,
        Unsupported,
        "too many metadata entries"
    );
    let metadata = Metadata::decode(rest.as_slice()).map_err(|_| broken())?;
    if titles.is_empty() && metadata.categories.is_empty() {
        return Err(broken());
    }
    Ok((titles, metadata))
}
fn title(raw: &[u8]) -> Result<proto::Title> {
    let (mut chapters, mut other) = (0, 0);
    walk(raw, &mut |number, _, _| {
        if number == TITLE_CHAPTER {
            chapters += 1;
        } else {
            // History and tracking are repeated messages too.
            other += 1;
        }
        chapters <= MAX_CHAPTERS && other <= MAX_TITLES
    })
    .ok_or_else(broken)?;
    ensure!(chapters <= MAX_CHAPTERS, Unsupported, "too many chapters");
    ensure!(other <= MAX_TITLES, Unsupported, "too many title fields");
    let title = proto::Title::decode(raw).map_err(|_| broken())?;
    ensure!(!title.url.is_empty(), Corrupt, "a title without an address");
    // From here on each chapter's key also contains its title's address.
    ensure!(
        title.url.len().saturating_mul(chapters) <= MAX_BYTES as usize,
        Unsupported,
        "chapter addresses are too large"
    );
    Ok(title)
}

/// What a file holds, before anything is changed.
pub fn inspect_mihon(db: &Database, path: &Path, ctl: &Ctl) -> Result<MihonContents> {
    let raw = open(path)?;
    let (titles, metadata) = split(&raw)?;
    let mut out = MihonContents {
        categories: categories(&metadata).map(|c| c.name.clone()).collect(),
        repositories: metadata
            .stores
            .iter()
            .map(|s| MihonRepository {
                name: s.name.clone(),
                url: s.url.clone(),
                fingerprint: s.key.clone(),
            })
            .collect(),
        ignored_preferences: (metadata.preferences.len() + metadata.source_preferences.len())
            as u32,
        ..MihonContents::default()
    };
    let mut per_source: BTreeMap<i64, u32> = BTreeMap::new();
    db.read(|db| {
        let tables = Tables::new(db, Scope::default());
        for raw in titles {
            ctl.check()?;
            let t = title(raw)?;
            if t.source == 0 {
                continue;
            }
            let key = manga_key(t.source, &t.url);
            out.chapters += t.chapters.len() as u32;
            ensure!(
                out.chapters as usize <= MAX_ALL_CHAPTERS,
                Unsupported,
                "too many chapters"
            );
            out.history += t.history.len() as u32;
            out.tracking += t.tracking.len() as u32;
            *per_source.entry(t.source).or_default() += 1;
            out.titles.push(MihonTitle {
                known: tables.manga_id(&key)?.is_some(),
                key,
                source: SourceId(t.source),
                favorite: t.favorite.unwrap_or(true),
                chapters: t.chapters.len() as u32,
                read: t.chapters.iter().filter(|c| c.read).count() as u32,
                title: if t.title.is_empty() { t.url } else { t.title },
            });
        }
        for (id, count) in per_source {
            let here: Option<String> = db
                .prepare_cached("SELECT name FROM source WHERE id=?")?
                .query_row([id], |r| r.get(0))
                .optional()?;
            let named = metadata
                .sources
                .iter()
                .find(|s| s.id == id && !s.name.is_empty());
            out.sources.push(MihonSource {
                id: SourceId(id),
                installed: here.is_some(),
                name: here
                    .or_else(|| named.map(|s| s.name.clone()))
                    .unwrap_or_else(|| id.to_string()),
                titles: count,
            });
        }
        Ok(())
    })?;
    Ok(out)
}
fn categories(metadata: &Metadata) -> impl Iterator<Item = &proto::Category> {
    metadata
        .categories
        .iter()
        .filter(|c| !c.name.trim().is_empty() && c.name.chars().count() <= 512)
}

fn json_object(raw: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(raw).ok()?;
    value
        .as_object()
        .filter(|o| !o.is_empty())
        .map(|_| value.to_string())
}
fn seconds(ms: i64) -> Option<i64> {
    (ms > 0).then_some(ms / 1000)
}
fn given(s: &Option<String>) -> Option<String> {
    s.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
fn record(kind: Kind, key: String, fields: impl IntoIterator<Item = (String, Value)>) -> Record {
    Record {
        kind,
        key,
        fields: fields
            .into_iter()
            .map(|(name, value)| {
                (
                    name,
                    Field {
                        value,
                        at: 0,
                        by: String::new(),
                    },
                )
            })
            .collect(),
    }
}

/// Services both applications know. Others keep their number, so that they can go back.
fn service_name(id: i32) -> String {
    match id {
        1 => "myanimelist".to_owned(),
        2 => "anilist".to_owned(),
        other => format!("mihon/{other}"),
    }
}
fn service_id(name: &str) -> Option<i32> {
    match name {
        "myanimelist" => Some(1),
        "anilist" => Some(2),
        other => other.strip_prefix("mihon/")?.parse().ok(),
    }
}
/// Each service numbers its states in its own way.
const STATES: [(ReadingState, i32, i32); 5] = [
    (ReadingState::Reading, 1, 1),
    (ReadingState::Completed, 2, 2),
    (ReadingState::Paused, 3, 3),
    (ReadingState::Dropped, 4, 4),
    (ReadingState::Planned, 6, 5),
];
fn state_from(service: i32, status: i32) -> i64 {
    match service {
        // 7 and 6 mean "reading again".
        1 if status == 7 => ReadingState::Reading.code(),
        2 if status == 6 => ReadingState::Reading.code(),
        1 | 2 => STATES
            .iter()
            .find(|s| if service == 1 { s.1 } else { s.2 } == status)
            .map_or(0, |s| s.0.code()),
        _ => i64::from(status),
    }
}
fn state_to(service: i32, state: i64) -> i32 {
    match service {
        1 | 2 => STATES
            .iter()
            .find(|s| s.0.code() == state)
            .map_or(0, |s| if service == 1 { s.1 } else { s.2 }),
        _ => state as i32,
    }
}
/// AniList scores go from 1 to 100 in the file, the others from 1 to 10.
fn score_unit(service: i32) -> f32 {
    if service == 2 { 1. } else { 10. }
}

fn from_title(t: &proto::Title, categories: &HashMap<i64, String>) -> Result<Vec<Record>> {
    let key = manga_key(t.source, &t.url);
    let kind = match t.original_language.as_deref().map(str::to_ascii_lowercase) {
        Some(l) if l == "ja" => ContentKind::Manga,
        Some(l) if l == "ko" => ContentKind::Manhwa,
        Some(l) if l.starts_with("zh") => ContentKind::Manhua,
        _ => ContentKind::Unknown,
    };
    let info = MangaInfo {
        title: if t.title.trim().is_empty() {
            t.url.clone()
        } else {
            t.title.clone()
        },
        author: given(&t.author),
        artist: given(&t.artist),
        description: given(&t.description),
        genres: t.genres.clone(),
        publication: i64::from(t.status.clamp(0, 6)),
        kind: kind.code(),
        cover: given(&t.cover),
        language: given(&t.language),
        aliases: t.alt_titles.iter().map(|a| (a.clone(), None)).collect(),
        memo: json_object(&t.memo),
        ..MangaInfo::default()
    };
    let mut fields = vec![(INFO.to_owned(), serde_json::to_value(info)?)];
    if t.favorite.unwrap_or(true) {
        let added = seconds(t.added).or(t.favorite_modified).unwrap_or(0);
        fields.push(("library".to_owned(), added.max(0).into()));
    }
    if !t.notes.is_empty() {
        fields.push(("notes".to_owned(), t.notes.clone().into()));
    }
    for order in &t.categories {
        if let Some(name) = categories.get(order) {
            fields.push((
                format!("cat:{}", name.to_ascii_lowercase()),
                name.clone().into(),
            ));
        }
    }
    for group in &t.excluded_scanlators {
        fields.push((format!("hide:{group}"), true.into()));
    }
    for track in &t.tracking {
        let link = TrackLink {
            remote: remote(track).to_string(),
            title: track.title.clone(),
            url: track.url.clone(),
            total: (track.total > 0).then_some(i64::from(track.total)),
        };
        fields.push((
            format!("track:{}", service_name(track.service)),
            serde_json::to_value(link)?,
        ));
    }
    let mut out = vec![record(Kind::Manga, key.clone(), fields)];

    let mode = t.viewer_flags.unwrap_or(t.viewer) & 7;
    if (1..=5).contains(&mode) {
        let mut prefs = Preferences::default();
        match mode {
            2 => prefs.rtl = true,
            3 => prefs.layout = Mode::Vertical,
            4 | 5 => prefs.layout = Mode::Strip,
            _ => {}
        }
        out.push(record(
            Kind::Preference,
            format!("manga {key}"),
            [("value".to_owned(), serde_json::to_value(prefs)?)],
        ));
    }

    let mut visits: HashMap<&str, i64> = HashMap::new();
    for h in &t.history {
        if let Some(at) = seconds(h.last_read) {
            let old = visits.entry(h.url.as_str()).or_default();
            *old = (*old).max(at);
        }
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for c in &t.chapters {
        if c.url.is_empty() {
            continue;
        }
        let exact = |s: &Option<String>| s.as_ref()?.trim().parse::<f64>().ok();
        let number = exact(&c.number_text)
            .or_else(|| Some(f64::from(c.number)).filter(|n| *n > 0. || c.number_text.is_none()))
            .filter(|n| n.is_finite() && (0. ..=1e9).contains(n));
        let volume = exact(&c.volume_text)
            .or_else(|| text::volume_number(&c.name))
            .filter(|n| n.is_finite() && (0. ..=1e6).contains(n));
        let groups: Vec<&str> = c
            .scanlators
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let info = ChapterInfo {
            title: c.name.clone(),
            number: number.map(thousandths),
            volume: volume.map(thousandths),
            scanlator: given(&c.scanlator)
                .or_else(|| (!groups.is_empty()).then(|| groups.join(", "))),
            language: given(&c.language),
            uploaded: seconds(c.uploaded),
            fetched: seconds(c.fetched),
            position: c.order,
            pages: None,
            memo: json_object(&c.memo),
            file: None,
        };
        let visited = visits.get(c.url.as_str()).copied();
        let reading = Reading {
            page: if c.last_page > 0 || visited.is_some() {
                c.last_page.clamp(0, 2999) as u32 + 1
            } else {
                0
            },
            offset: 0,
            finished: c.read,
            visited: visited.unwrap_or(0),
        };
        let mut fields = vec![(INFO.to_owned(), serde_json::to_value(info)?)];
        if reading != Reading::default() {
            fields.push(("read".to_owned(), json!(reading)));
        }
        if c.bookmark {
            fields.push(("mark".to_owned(), true.into()));
        }
        let next = record(Kind::Chapter, chapter_key(t.source, &t.url, &c.url), fields);
        // Libraries that still had duplicates carry one copy for each.
        match seen.get(c.url.as_str()) {
            Some(at) => combine(&mut out[*at], next),
            None => {
                seen.insert(&c.url, out.len());
                out.push(next);
            }
        }
    }
    Ok(out)
}
fn combine(old: &mut Record, new: Record) {
    for (name, field) in new.fields {
        match old.fields.get_mut(&name) {
            Some(have) if name == "read" => {
                have.value = crate::restore::furthest(&have.value, &field.value);
            }
            Some(_) => {}
            None => {
                old.fields.insert(name, field);
            }
        }
    }
}
fn remote(track: &proto::Tracking) -> i64 {
    if track.old_remote != 0 {
        track.old_remote.into()
    } else {
        track.remote
    }
}

/// Read a backup into the profile, all of it or nothing.
pub fn import_mihon(
    db: &Database,
    path: &Path,
    choice: &Choice,
    ctl: &Ctl,
) -> Result<RestoreReport> {
    let raw = open(path)?;
    let (titles, metadata) = split(&raw)?;
    let now = Timestamp::now().0 * 1000;
    let by_order: HashMap<i64, String> = categories(&metadata)
        .map(|c| (c.order, c.name.trim().to_owned()))
        .collect();
    let mut report = RestoreReport::default();
    db.write(|tx| {
        let scope = Scope {
            memo: true,
            ..Scope::default()
        };
        let mut tables = Tables::new(tx, scope);
        for c in categories(&metadata) {
            ctl.check()?;
            let name = c.name.trim();
            let mut fields = vec![("name".to_owned(), name.into())];
            for (field, value) in [("position", c.order), ("flags", c.flags)] {
                if value != 0 {
                    fields.push((field.to_owned(), value.into()));
                }
            }
            let record = record(Kind::Category, name.to_ascii_lowercase(), fields);
            restore(&mut tables, &record, choice, now, &mut report)?;
        }
        let mut chapters = 0;
        for raw in titles {
            ctl.check()?;
            let mut t = title(raw)?;
            // Folders on a telephone cannot be opened from here.
            if t.source == 0 {
                continue;
            }
            chapters += t.chapters.len();
            ensure!(
                chapters <= MAX_ALL_CHAPTERS,
                Unsupported,
                "too many chapters"
            );
            let key = manga_key(t.source, &t.url);
            if choice.titles.as_ref().is_some_and(|c| !c.contains(&key)) {
                continue;
            }
            // The link and its last known progress must follow the same rule.
            // `synced IS NULL` also includes existing, locally edited entries.
            if choice.rule != crate::Rule::Replace
                && choice.sections.contains(&Section::Tracking)
                && !t.tracking.is_empty()
                && let Some(manga) = tables.manga_id(&key)?
            {
                let known = tx
                    .prepare_cached("SELECT service FROM tracking WHERE manga=?")?
                    .query_map([manga], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<HashSet<_>>>()?;
                t.tracking
                    .retain(|entry| !known.contains(&service_name(entry.service)));
            }
            for record in from_title(&t, &by_order)? {
                restore(&mut tables, &record, choice, now, &mut report)?;
            }
            if let Some(manga) = tables.manga_id(&key)? {
                if choice.sections.contains(&Section::Tracking) {
                    keep_entries(tx, manga, &t)?;
                }
                if choice.sections.contains(&Section::Statistics) {
                    report.sessions += keep_time(tx, manga, &t)?;
                }
                let unbound: bool = tx
                    .prepare_cached("SELECT package LIKE 'unbound/%' FROM manga WHERE id=?")?
                    .query_row([manga], |r| r.get(0))?;
                report.without_source += u32::from(unbound);
            }
        }
        ctl.check()
    })?;
    Ok(report)
}
/// What the other application last knew about the entry on a service. It shows
/// something until the first exchange here, which starts from scratch.
fn keep_entries(tx: &Transaction<'_>, manga: i64, t: &proto::Title) -> Result<()> {
    for track in &t.tracking {
        let day = |ms: i64| seconds(ms).map(|s| Timestamp(s).day(0).start(0).0);
        let score = (track.score * score_unit(track.service)).round();
        tx.prepare_cached(
            "UPDATE tracking SET progress=?3,state=?4,score=?5,started=?6,completed=?7,private=?8,entry=?9
             WHERE manga=?1 AND service=?2 AND synced IS NULL AND remote=?10",
        )?
        .execute(params![
            manga,
            service_name(track.service),
            f64::from(track.progress).clamp(0., 1e6),
            state_from(track.service, track.status),
            (score >= 1.).then_some(score.min(100.) as i64),
            day(track.started),
            day(track.finished),
            track.private,
            (track.entry != 0).then(|| track.entry.to_string()),
            remote(track).to_string()
        ])?;
    }
    Ok(())
}
/// Mihon keeps one sum of the time spent in each chapter. The part of it nobody here
/// knows about becomes a stretch of reading that ends with the last visit.
fn keep_time(tx: &Transaction<'_>, manga: i64, t: &proto::Title) -> Result<u32> {
    let mut sums: BTreeMap<&str, (i64, i64)> = BTreeMap::new();
    for h in &t.history {
        let sum = sums.entry(&h.url).or_default();
        sum.0 = sum.0.max(h.last_read / 1000);
        sum.1 = sum.1.saturating_add(h.duration.max(0) / 1000);
    }
    let mut added = 0;
    for (url, (last, total)) in sums {
        let known = tx
            .prepare_cached(
                "SELECT c.id,c.finished,coalesce((SELECT sum(seconds) FROM session WHERE chapter=c.id),0),m.title,m.source,
                    coalesce(c.language,m.language) FROM chapter c JOIN manga m ON m.id=c.manga WHERE m.id=? AND c.url=?",
            )?
            .query_row(params![manga, url], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .optional()?;
        let Some((chapter, completed, have, title, source, language)) = known else {
            continue;
        };
        // Nobody reads one chapter for more than a month.
        let missing = total.min(30 * 86_400) - have;
        if last <= 0 || missing <= 0 {
            continue;
        }
        let data = SessionData {
            title,
            source,
            language,
            started: last - missing,
            seconds: missing,
            pages: 0,
            completed: completed && have == 0,
        };
        if !data.valid() {
            continue;
        }
        tx.prepare_cached(
            "INSERT INTO session(manga,chapter,title,source,language,started,seconds,pages,completed) VALUES(?,?,?,?,?,?,?,?,?)",
        )?
        .execute(params![
            manga,
            chapter,
            data.title,
            data.source,
            data.language,
            data.started,
            data.seconds,
            data.pages,
            data.completed
        ])?;
        added += 1;
    }
    Ok(added)
}

/// Write a backup Mihon can restore. An existing file is never replaced.
pub fn export_mihon(db: &Database, path: &Path, ctl: &Ctl) -> Result<MihonExport> {
    let target = std::path::absolute(path)?;
    let folder = target
        .parent()
        .or_kind(ErrorKind::Invalid, "a backup needs a folder")?;
    std::fs::create_dir_all(folder)?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    let mut out = MihonExport {
        path: target.clone(),
        titles: 0,
        chapters: 0,
        skipped: 0,
    };
    let mut gz = GzEncoder::new(temp.as_file_mut(), Compression::default());
    db.read(|db| {
        let mut tables = Tables::new(
            db,
            Scope {
                memo: true,
                every_chapter: true,
                ..Scope::default()
            },
        );
        let mut metadata = Metadata::default();
        for (n, row) in tables.load(Kind::Category, &Want::All)?.iter().enumerate() {
            metadata.categories.push(proto::Category {
                name: words(row, "name"),
                // Titles refer to this number, so it has to be unique.
                order: n as i64 + 1,
                id: n as i64 + 1,
                flags: whole(row, "flags"),
            });
        }
        metadata.sources = db
            .prepare("SELECT id,name,language FROM source ORDER BY name")?
            .query_map([], |r| {
                Ok(proto::Source {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    language: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        out.skipped = db.query_row(
            "SELECT count(*) FROM manga WHERE source=0 AND favorite",
            [],
            |r| r.get(0),
        )?;
        for row in tables.load(Kind::Manga, &Want::All)? {
            ctl.check()?;
            let chapters = tables.load(Kind::Chapter, &Want::Title(&row.key))?;
            let title = to_title(db, &row, &chapters, &metadata.categories)?;
            out.titles += 1;
            out.chapters += title.chapters.len() as u32;
            let mut raw = Vec::new();
            prost::encoding::message::encode(TITLE, &title, &mut raw);
            gz.write_all(&raw)?;
        }
        gz.write_all(&metadata.encode_to_vec())?;
        Ok(())
    })?;
    gz.finish()?.sync_all()?;
    temp.persist_noclobber(&target).map_err(|e| {
        Error::from(e.error)
            .with_kind(ErrorKind::Conflict)
            .key("error-file-exists")
            .arg("path", target.display())
    })?;
    Ok(out)
}
fn words(row: &Row, field: &str) -> String {
    row.fields
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}
fn whole(row: &Row, field: &str) -> i64 {
    row.fields.get(field).and_then(Value::as_i64).unwrap_or(0)
}
fn plain(thousandths: i64) -> String {
    format!("{}", thousandths as f64 / 1000.)
}

fn to_title(
    db: &Connection,
    row: &Row,
    chapters: &[Row],
    categories: &[proto::Category],
) -> Result<proto::Title> {
    // What the reader corrected is what they want to see there too.
    let mut info = row.info.clone().unwrap_or_default();
    for (name, value) in &row.fields {
        if let Some(field) = name.strip_prefix("edit:")
            && let Some(place) = info.get_mut(field)
        {
            *place = value.get(0).cloned().unwrap_or_default();
        }
    }
    let info: MangaInfo = serde_json::from_value(info)?;
    let (source, url): (i64, String) = serde_json::from_str(&row.key)?;
    let memo = |m: &Option<String>| m.clone().unwrap_or_else(|| "{}".to_owned()).into_bytes();
    let mut title = proto::Title {
        source,
        url,
        title: info.title,
        artist: info.artist,
        author: info.author,
        initialized: info.description.is_some(),
        description: info.description,
        genres: info.genres,
        status: info.publication as i32,
        cover: info.cover,
        added: whole(row, "library") * 1000,
        favorite: Some(row.fields.contains_key("library")),
        notes: words(row, "notes"),
        memo: memo(&info.memo),
        alt_titles: info.aliases.into_iter().map(|a| a.0).collect(),
        language: info.language,
        original_language: match ContentKind::from_code(info.kind) {
            ContentKind::Manga => Some("ja".to_owned()),
            ContentKind::Manhwa => Some("ko".to_owned()),
            ContentKind::Manhua => Some("zh".to_owned()),
            _ => None,
        },
        ..proto::Title::default()
    };
    for (name, value) in &row.fields {
        if name.starts_with("cat:") {
            let name = value.as_str().unwrap_or_default();
            title.categories.extend(
                categories
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(name))
                    .map(|c| c.order),
            );
        } else if let Some(group) = name.strip_prefix("hide:") {
            title.excluded_scanlators.push(group.to_owned());
        }
    }
    let prefs: Option<String> = db
        .prepare_cached("SELECT value FROM setting WHERE key='book/'||?")?
        .query_row([row.id], |r| r.get(0))
        .optional()?;
    if let Some(prefs) = prefs.and_then(|p| serde_json::from_str::<Preferences>(&p).ok()) {
        let mode = match (prefs.layout, prefs.rtl) {
            (Mode::Strip, _) => 4,
            (Mode::Vertical, _) => 3,
            (_, true) => 2,
            _ => 1,
        };
        title.viewer = mode;
        title.viewer_flags = Some(mode);
    }
    title.tracking = db
        .prepare_cached(
            "SELECT service,remote,title,url,total,progress,state,score,started,completed,private,entry FROM tracking WHERE manga=?",
        )?
        .query_map([row.id], |r| {
            let service: String = r.get(0)?;
            let Some(id) = service_id(&service) else {
                return Ok(None);
            };
            let ms = |t: Option<i64>| t.unwrap_or(0) * 1000;
            Ok(Some(proto::Tracking {
                service: id,
                entry: r.get::<_, Option<String>>(11)?.and_then(|e| e.parse().ok()).unwrap_or(0),
                old_remote: 0,
                remote: r.get::<_, String>(1)?.parse().unwrap_or(0),
                title: r.get(2)?,
                url: r.get(3)?,
                total: r.get::<_, Option<i32>>(4)?.unwrap_or(0),
                progress: r.get::<_, f64>(5)? as f32,
                status: state_to(id, r.get(6)?),
                score: r.get::<_, Option<i64>>(7)?.unwrap_or(0) as f32 / score_unit(id),
                started: ms(r.get(8)?),
                finished: ms(r.get(9)?),
                private: r.get(10)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .filter(|t| t.remote != 0)
        .collect();
    let time: HashMap<i64, i64> = db
        .prepare_cached("SELECT chapter,sum(seconds) FROM session WHERE manga=? AND chapter IS NOT NULL GROUP BY chapter")?
        .query_map([row.id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for c in chapters {
        let info: ChapterInfo = serde_json::from_value(c.info.clone().unwrap_or_default())?;
        let reading: Reading = c
            .fields
            .get("read")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let (_, _, url): (i64, String, String) = serde_json::from_str(&c.key)?;
        if reading.visited > 0 {
            title.history.push(proto::History {
                url: url.clone(),
                last_read: reading.visited * 1000,
                duration: time.get(&c.id).copied().unwrap_or(0) * 1000,
            });
        }
        title.chapters.push(proto::Chapter {
            url,
            name: info.title,
            scanlators: info.scanlator.iter().cloned().collect(),
            scanlator: info.scanlator,
            read: reading.finished,
            bookmark: c.fields.contains_key("mark"),
            last_page: i64::from(reading.page.saturating_sub(1)),
            fetched: info.fetched.unwrap_or(0) * 1000,
            uploaded: info.uploaded.unwrap_or(0) * 1000,
            // -1 is how the other side writes "no number".
            number: info.number.map_or(-1., |n| n as f32 / 1000.),
            number_text: info.number.map(plain),
            volume_text: info.volume.map(plain),
            order: info.position,
            memo: memo(&info.memo),
            language: info.language,
        });
    }
    Ok(title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        restore::Rule,
        testing::{fill, number, profile, sql, state, text},
    };
    use proptest::prelude::*;
    use sumiya_core::Priority;

    fn ctl() -> Ctl {
        Ctl::new(Priority::Background)
    }
    fn sample() -> (Vec<proto::Title>, Metadata) {
        let title = proto::Title {
            source: 982,
            url: "/a".into(),
            title: "Test".into(),
            genres: vec!["Adventure".into()],
            artist: Some("Artist".into()),
            status: 2,
            added: 5_000_000,
            categories: vec![6],
            favorite: Some(true),
            viewer_flags: Some(4 | 8),
            notes: "una nota".into(),
            excluded_scanlators: vec!["Gruppo X".into()],
            alt_titles: vec!["Prova".into()],
            original_language: Some("ko".into()),
            memo: br#"{"k":1}"#.to_vec(),
            tracking: vec![
                proto::Tracking {
                    service: 2,
                    entry: 11,
                    remote: 30002,
                    title: "Test".into(),
                    progress: 2.,
                    score: 85.,
                    status: 5,
                    started: 86_400_000,
                    ..Default::default()
                },
                proto::Tracking {
                    service: 7,
                    old_remote: 99,
                    score: 7.5,
                    status: 3,
                    ..Default::default()
                },
            ],
            chapters: vec![
                proto::Chapter {
                    url: "1".into(),
                    name: "un capitolo".into(),
                    number: 12.1,
                    uploaded: 123_456_000,
                    language: Some("it".into()),
                    scanlators: vec!["uno".into(), "due".into()],
                    last_page: 2,
                    bookmark: true,
                    ..Default::default()
                },
                proto::Chapter {
                    url: "2".into(),
                    name: "Vol.3 Ch.13".into(),
                    number: 13.,
                    read: true,
                    order: 1,
                    ..Default::default()
                },
            ],
            history: vec![proto::History {
                url: "1".into(),
                last_read: 12_000_000,
                duration: 90_000,
            }],
            ..Default::default()
        };
        let metadata = Metadata {
            categories: vec![proto::Category {
                name: "Da leggere".into(),
                order: 6,
                id: 75,
                flags: 64,
            }],
            sources: vec![proto::Source {
                id: 982,
                name: "Sorgente".into(),
                language: "it".into(),
            }],
            preferences: vec![b"\x0a\x01x".to_vec()],
            stores: vec![proto::Store {
                url: "https://repo.example/index.pb".into(),
                name: "Repo".into(),
                key: "ab".into(),
            }],
            ..Default::default()
        };
        (vec![title], metadata)
    }
    fn encode(titles: &[proto::Title], metadata: &Metadata) -> Vec<u8> {
        let mut raw = Vec::new();
        for t in titles {
            prost::encoding::message::encode(TITLE, t, &mut raw);
        }
        raw.extend(metadata.encode_to_vec());
        // Something only a later version knows.
        prost::encoding::string::encode(777, &"futuro".to_owned(), &mut raw);
        raw
    }

    #[test]
    fn everything_worth_keeping_survives_two_trips() {
        let dir = tempfile::tempdir().unwrap();
        let (titles, metadata) = sample();
        let file = dir.path().join("mihon.tachibk");
        std::fs::write(&file, encode(&titles, &metadata)).unwrap();
        let first = Database::open(&dir.path().join("one/reader.sqlite")).unwrap();
        let seen = inspect_mihon(&first, &file, &ctl()).unwrap();
        assert_eq!(
            (
                seen.titles.len(),
                seen.chapters,
                seen.tracking,
                seen.ignored_preferences
            ),
            (1, 2, 2, 1)
        );
        assert_eq!(
            (
                seen.sources[0].name.as_str(),
                seen.sources[0].installed,
                seen.titles[0].known
            ),
            ("Sorgente", false, false)
        );
        assert_eq!(seen.repositories[0].url, "https://repo.example/index.pb");
        let choice = Choice::default();
        let report = import_mihon(&first, &file, &choice, &ctl()).unwrap();
        assert_eq!(
            (
                report.titles_added,
                report.chapters,
                report.sessions,
                report.without_source
            ),
            (1, 2, 1, 1)
        );

        let back = dir.path().join("sumiya.tachibk");
        let done = export_mihon(&first, &back, &ctl()).unwrap();
        assert_eq!((done.titles, done.chapters), (1, 2));
        assert_eq!(
            export_mihon(&first, &back, &ctl()).unwrap_err().kind(),
            ErrorKind::Conflict
        );
        let second = Database::open(&dir.path().join("two/reader.sqlite")).unwrap();
        import_mihon(&second, &back, &choice, &ctl()).unwrap();
        // Again: nothing is counted twice.
        import_mihon(&second, &back, &choice, &ctl()).unwrap();
        for db in [&first, &second] {
            assert_eq!(
                text(
                    db,
                    "SELECT package||title||artist||genres||publication||notes||memo||kind||added FROM manga"
                ),
                "unbound/982TestArtist[\"Adventure\"]2una nota{\"k\":1}25000"
            );
            assert_eq!(
                text(
                    db,
                    "SELECT number||'|'||scanlator||'|'||language||'|'||uploaded||'|'||progress||'|'||visited||'|'||bookmark FROM chapter WHERE url='1'"
                ),
                "12.1|uno, due|it|123456|3|12000|1"
            );
            assert_eq!(
                number(
                    db,
                    "SELECT finished*100+CAST(volume AS INTEGER) FROM chapter WHERE url='2'"
                ),
                103
            );
            assert_eq!(
                text(
                    db,
                    "SELECT x.name||c.flags FROM membership x JOIN category c ON c.name=x.name"
                ),
                "Da leggere64"
            );
            assert_eq!(
                number(
                    db,
                    "SELECT count(*) FROM excluded_scanlator WHERE name='Gruppo X'"
                ),
                1
            );
            assert_eq!(
                number(db, "SELECT count(*) FROM manga_alias WHERE title='Prova'"),
                1
            );
            assert_eq!(
                number(db, "SELECT sum(seconds)*10+count(*) FROM session"),
                901
            );
            assert_eq!(
                text(
                    db,
                    "SELECT group_concat(service||':'||remote||':'||state||':'||score||':'||coalesce(entry,''),' ') FROM (SELECT * FROM tracking ORDER BY service)"
                ),
                "anilist:30002:1:85:11 mihon/7:99:3:75:"
            );
            assert_eq!(
                number(db, "SELECT started FROM tracking WHERE service='anilist'"),
                86_400
            );
            assert!(
                text(db, "SELECT value FROM setting WHERE key LIKE 'book/%'")
                    .contains("\"layout\":\"Strip\"")
            );
        }
        // Categories are numbered again on the way out; only their order means anything.
        sql(&first, "UPDATE category SET position=1;");
        assert_eq!(state(&first), state(&second));
    }

    #[test]
    fn a_broken_backup_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        let (mut titles, mut metadata) = sample();
        metadata.categories[0].name = "rollback".into();
        titles.push(proto::Title::default());
        let file = dir.path().join("bad");
        std::fs::write(&file, encode(&titles, &metadata)).unwrap();
        assert!(import_mihon(&db, &file, &Choice::default(), &ctl()).is_err());
        assert_eq!(
            number(
                &db,
                "SELECT (SELECT count(*) FROM category)+(SELECT count(*) FROM manga)"
            ),
            0
        );
        for raw in [
            b"{\"version\":2}".as_slice(),
            b"",
            b"\xff\xff\xff",
            b"\x0a\xff\xff\xff\xff\x0f",
        ] {
            std::fs::write(&file, raw).unwrap();
            assert!(inspect_mihon(&db, &file, &ctl()).is_err(), "{raw:?}");
        }
        // A title with the wrong wire type cannot be skipped as unknown metadata.
        let mut bad_field = encode(&titles[..1], &metadata);
        bad_field.extend_from_slice(&[0x08, 0x01]);
        std::fs::write(&file, bad_field).unwrap();
        assert!(import_mihon(&db, &file, &Choice::default(), &ctl()).is_err());
        assert_eq!(number(&db, "SELECT count(*) FROM manga"), 0);
        // A varint with a 65th bit must not wrap into a valid title tag.
        let mut overflow = vec![0x8a];
        overflow.extend_from_slice(&[0x80; 8]);
        overflow.push(2);
        overflow.extend_from_slice(&encode(&titles[..1], &metadata)[1..]);
        std::fs::write(&file, overflow).unwrap();
        assert!(inspect_mihon(&db, &file, &ctl()).is_err());
        // Chapters of two bytes each would take a thousand times that in memory.
        let bomb: Vec<u8> = [0x82, 0x01, 0x00].repeat(MAX_CHAPTERS + 1);
        let mut raw = Vec::new();
        prost::encoding::bytes::encode(TITLE, &bomb, &mut raw);
        std::fs::write(&file, raw).unwrap();
        assert_eq!(
            inspect_mihon(&db, &file, &ctl()).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }

    #[test]
    fn tiny_repeated_messages_and_amplified_keys_are_bounded() {
        let categories = [0x12, 0x00].repeat(MAX_TITLES + 1);
        assert_eq!(
            split(&categories).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
        let history = [0xc2, 0x06, 0x00].repeat(MAX_TITLES + 1);
        assert_eq!(title(&history).unwrap_err().kind(), ErrorKind::Unsupported);
        let t = proto::Title {
            source: 5,
            url: "x".repeat(1 << 16),
            chapters: vec![proto::Chapter::default(); 4097],
            ..Default::default()
        };
        assert_eq!(
            title(&t.encode_to_vec()).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }

    #[test]
    fn extreme_durations_respect_the_existing_month_limit() {
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        let file = dir.path().join("time.tachibk");
        let (mut titles, metadata) = sample();
        titles[0].history = vec![
            proto::History {
                url: "1".into(),
                last_read: 1_750_000_000_000,
                duration: i64::MAX,
            };
            1001
        ];
        std::fs::write(&file, encode(&titles, &metadata)).unwrap();
        import_mihon(&db, &file, &Choice::default(), &ctl()).unwrap();
        assert_eq!(number(&db, "SELECT sum(seconds) FROM session"), 30 * 86_400);
    }

    #[test]
    fn importing_does_not_replace_unsynced_tracking_progress() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("entry.tachibk");
        let (titles, metadata) = sample();
        std::fs::write(&file, encode(&titles, &metadata)).unwrap();
        let db = profile(dir.path());
        import_mihon(&db, &file, &Choice::default(), &ctl()).unwrap();
        sql(
            &db,
            "UPDATE tracking SET progress=42,score=95,private=1 WHERE service='anilist'",
        );
        for (rule, expected) in [
            (Rule::KeepHere, "42.0:95:1"),
            (Rule::Combine, "42.0:95:1"),
            (Rule::Replace, "2.0:85:0"),
        ] {
            let choice = Choice {
                rule,
                ..Choice::default()
            };
            import_mihon(&db, &file, &choice, &ctl()).unwrap();
            assert_eq!(
                text(
                    &db,
                    "SELECT progress||':'||score||':'||private FROM tracking WHERE service='anilist'"
                ),
                expected
            );
        }
    }

    #[test]
    fn damaged_gzip_tail_does_not_commit_a_valid_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        let file = dir.path().join("prefix.tachibk");
        let (titles, metadata) = sample();
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&encode(&titles, &metadata)).unwrap();
        let mut bytes = gz.finish().unwrap();
        bytes.extend_from_slice(&[0x1f, 0x8b, 0x08]);
        std::fs::write(&file, bytes).unwrap();
        assert!(import_mihon(&db, &file, &Choice::default(), &ctl()).is_err());
        assert_eq!(number(&db, "SELECT count(*) FROM manga"), 0);
    }

    #[test]
    fn rules_decide_who_wins() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("b");
        let title = proto::Title {
            source: 5,
            url: "/a".into(),
            title: "Altro nome".into(),
            favorite: Some(true),
            notes: "dal telefono".into(),
            chapters: vec![proto::Chapter {
                url: "1".into(),
                name: "x".into(),
                last_page: 9,
                ..Default::default()
            }],
            ..Default::default()
        };
        let other = proto::Title {
            url: "/z".into(),
            title: "Nuovo".into(),
            ..title.clone()
        };
        std::fs::write(&file, encode(&[title, other], &Metadata::default())).unwrap();
        for (rule, notes, page) in [
            (Rule::Combine, "mie", 15),
            (Rule::Replace, "dal telefono", 10),
            (Rule::KeepHere, "mie", 15),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let db = profile(dir.path());
            fill(&db);
            sql(
                &db,
                "UPDATE manga SET notes='mie' WHERE url='/a'; UPDATE chapter SET progress=15,visited=1 WHERE id=1;",
            );
            let choice = Choice {
                rule,
                ..Choice::default()
            };
            import_mihon(&db, &file, &choice, &ctl()).unwrap();
            assert_eq!(
                text(&db, "SELECT notes FROM manga WHERE url='/a'"),
                notes,
                "{rule:?}"
            );
            assert_eq!(
                number(&db, "SELECT progress FROM chapter WHERE id=1"),
                page,
                "{rule:?}"
            );
            assert_eq!(
                text(&db, "SELECT title FROM manga WHERE url='/a'"),
                "Titolo 0"
            );
            // The source is installed: the new title opens at once.
            assert_eq!(
                text(&db, "SELECT package FROM manga WHERE url='/z'"),
                "ext.a"
            );
        }
        // Only one title, only its place in the library.
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        let choice = Choice {
            sections: [Section::Library].into(),
            titles: Some([manga_key(5, "/z")].into()),
            ..Choice::default()
        };
        import_mihon(&db, &file, &choice, &ctl()).unwrap();
        assert_eq!(
            (
                number(&db, "SELECT count(*) FROM manga"),
                number(&db, "SELECT count(*) FROM chapter")
            ),
            (1, 0)
        );
    }

    proptest! {
        #[test]
        fn hostile_bytes_never_panic(raw in proptest::collection::vec(any::<u8>(), 0..300)) {
            if let Ok((titles, _)) = split(&raw) {
                for t in titles {
                    if let Ok(t) = title(t) {
                        let _ = from_title(&t, &HashMap::new());
                    }
                }
            }
        }
        #[test]
        fn states_and_scores_go_back_as_they_came(state in 1..=5i64, service in 1..=2i32) {
            prop_assert_eq!(state_from(service, state_to(service, state)), state);
        }
    }
}
