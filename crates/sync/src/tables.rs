//! Between the tables of the database and records. Reading gives only values that differ
//! from the usual ones; writing takes `null` for "back to the usual value".
use crate::record::{Fields, INFO, Kind, Section};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use sumiya_core::{ContentKind, Preferences, Result, Settings, digest, text};
use sumiya_database::{
    Connection, OptionalExtension, Row as SqlRow, params, rusqlite, types::Value as Sql,
};

pub(crate) type Values = BTreeMap<String, Value>;

/// How much of the profile is of interest.
#[derive(Clone, Debug, Default)]
pub(crate) struct Scope {
    /// Books on this computer, recognised by their paths. They mean nothing elsewhere,
    /// so only backups include them.
    pub files: bool,
    /// Private notes of extensions. They stay on this computer or in its backups.
    pub memo: bool,
    /// Also chapters never opened, so that a restored title is complete at once.
    pub every_chapter: bool,
}
pub(crate) enum Want<'a> {
    All,
    /// Changed at or after this moment, in milliseconds. Only chapters and sessions
    /// are worth the difference; everything else is read whole.
    Since(i64),
    /// The chapters of one title.
    Title(&'a str),
    Keys(&'a [String]),
}

/// One thing as this computer has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Row {
    pub key: String,
    pub id: i64,
    pub fields: Values,
    /// Enough to make the thing where it is missing.
    pub info: Option<Value>,
    /// Milliseconds of the last change by the reader; zero when nobody noted it.
    pub modified: i64,
    /// The best guess of when these values were set.
    pub since: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct MangaInfo {
    pub title: String,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub description: Option<String>,
    pub genres: Vec<String>,
    pub publication: i64,
    pub kind: i64,
    pub cover: Option<String>,
    pub language: Option<String>,
    pub year: Option<i32>,
    pub publisher: Option<String>,
    pub aliases: Vec<(String, Option<String>)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
}
/// Numbers are kept in thousandths: whole numbers survive any trip unchanged.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ChapterInfo {
    pub title: String,
    pub number: Option<i64>,
    pub volume: Option<i64>,
    pub scanlator: Option<String>,
    pub language: Option<String>,
    pub uploaded: Option<i64>,
    pub fetched: Option<i64>,
    pub position: i64,
    pub pages: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<LocalFile>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct LocalFile {
    fingerprint: String,
    size: i64,
    root: Option<String>,
}
/// Where a chapter was left: these four always move together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Reading {
    pub page: u32,
    /// Thousandths of the page.
    pub offset: u32,
    pub finished: bool,
    /// Seconds; zero when unknown.
    pub visited: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct TrackLink {
    pub remote: String,
    pub title: String,
    pub url: String,
    pub total: Option<i64>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SessionData {
    pub title: String,
    pub source: i64,
    pub language: Option<String>,
    pub started: i64,
    pub seconds: i64,
    pub pages: i64,
    pub completed: bool,
}
impl SessionData {
    pub fn valid(&self) -> bool {
        u32::try_from(self.pages).is_ok()
            && u32::try_from(self.seconds).is_ok()
            && (0..=sumiya_core::Timestamp::now().0 + 86_400).contains(&self.started)
    }

    pub fn key(&self) -> String {
        digest(
            format!(
                "{}\0{}\0{}\0{}\0{}\0{}",
                self.title, self.source, self.started, self.seconds, self.pages, self.completed
            )
            .as_bytes(),
        )[..32]
            .to_owned()
    }
}

pub(crate) fn thousandths(n: f64) -> i64 {
    (n * 1000.).round() as i64
}
fn number(thousandths: i64) -> f64 {
    thousandths as f64 / 1000.
}

// Keys are JSON arrays, which leaves no doubt about where one part ends.
pub(crate) fn manga_key(source: i64, url: &str) -> String {
    json!([source, url]).to_string()
}
pub(crate) fn chapter_key(source: i64, manga: &str, url: &str) -> String {
    json!([source, manga, url]).to_string()
}
fn file_key(fingerprint: &str) -> String {
    json!(["file", fingerprint]).to_string()
}
/// What a key names.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Name {
    Manga(i64, String),
    Chapter(i64, String, String),
    /// A book on disk, recognised by its content.
    File(String),
}
fn name(parts: &[Value]) -> Option<Name> {
    let text = |v: &Value| v.as_str().map(str::to_owned);
    Some(match parts {
        [Value::String(kind), print] if kind == "file" => Name::File(text(print)?),
        [source, url] => Name::Manga(source.as_i64()?, text(url)?),
        [source, manga, url] => Name::Chapter(source.as_i64()?, text(manga)?, text(url)?),
        _ => return None,
    })
}
pub(crate) fn parse_key(key: &str) -> Option<Name> {
    name(&serde_json::from_str::<Vec<Value>>(key).ok()?)
}
fn parse_mark(key: &str) -> Option<(Name, i64, i64)> {
    let parts: Vec<Value> = serde_json::from_str(key).ok()?;
    let [chapter @ .., page, kind] = parts.as_slice() else {
        return None;
    };
    Some((name(chapter)?, page.as_i64()?, kind.as_i64()?))
}
/// The title a record is about, if it is about one.
pub(crate) fn title_of(kind: Kind, key: &str) -> Option<String> {
    let name = match kind {
        Kind::Manga | Kind::Chapter => parse_key(key)?,
        Kind::Mark => parse_mark(key)?.0,
        Kind::Preference => parse_key(key.split_once(' ')?.1)?,
        _ => return None,
    };
    match name {
        Name::Manga(source, url) | Name::Chapter(source, url, _) => Some(manga_key(source, &url)),
        Name::File(_) => None,
    }
}
/// The start of the keys of all chapters of a title.
pub(crate) fn chapters_prefix(manga: &str) -> String {
    format!("{},", manga.trim_end_matches(']'))
}

/// Fields the reader may write over what the source says: also the names of columns.
const EDITABLE: [&str; 10] = [
    "title",
    "author",
    "artist",
    "description",
    "genres",
    "publication",
    "kind",
    "language",
    "year",
    "publisher",
];
/// Parts of the settings that say how the reader likes things, rather than what this
/// computer is or where its files are.
const PORTABLE: [&str; 10] = [
    "language",
    "appearance",
    "home",
    "library",
    "reader",
    "upscaling",
    "updates",
    "notifications",
    "ai",
    "shortcuts",
];

fn all<T>(
    db: &Connection,
    sql: &str,
    p: impl rusqlite::Params,
    f: impl FnMut(&SqlRow<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    Ok(db
        .prepare_cached(sql)?
        .query_map(p, f)?
        .collect::<rusqlite::Result<_>>()?)
}
fn one<T>(
    db: &Connection,
    sql: &str,
    p: impl rusqlite::Params,
    f: impl FnOnce(&SqlRow<'_>) -> rusqlite::Result<T>,
) -> Result<Option<T>> {
    Ok(db.prepare_cached(sql)?.query_row(p, f).optional()?)
}
fn put(fields: &mut Values, name: impl Into<String>, value: Value) {
    if !value.is_null() {
        fields.insert(name.into(), value);
    }
}

pub(crate) struct Tables<'a> {
    pub db: &'a Connection,
    pub scope: Scope,
    /// Sessions have no key of their own in the database.
    sessions: Option<HashMap<String, i64>>,
}

impl<'a> Tables<'a> {
    pub fn new(db: &'a Connection, scope: Scope) -> Self {
        Self {
            db,
            scope,
            sessions: None,
        }
    }

    pub fn load(&mut self, kind: Kind, want: &Want<'_>) -> Result<Vec<Row>> {
        match kind {
            Kind::Category => self.categories(want),
            Kind::Tag => self.tags(want),
            Kind::Manga => self.titles(want),
            Kind::Chapter => self.chapters(want),
            Kind::Mark => self.marks(want),
            Kind::Collection => self.collections(want),
            Kind::Session => self.sessions(want),
            Kind::Setting => self.settings(want),
            Kind::Preference => self.preferences(want),
        }
    }
    pub fn find(&mut self, kind: Kind, key: &str) -> Result<Option<Row>> {
        Ok(self.load(kind, &Want::Keys(&[key.to_owned()]))?.pop())
    }

    pub fn find_record(&mut self, kind: Kind, key: &str, fields: &Fields) -> Result<Option<Row>> {
        if kind == Kind::Session
            && let Some(field) = fields.get("session")
            && !field.value.is_null()
        {
            return self.session(key, &field.value);
        }
        self.find(kind, key)
    }

    fn categories(&self, want: &Want<'_>) -> Result<Vec<Row>> {
        let rows = all(
            self.db,
            "SELECT rowid,name,position,flags FROM category ORDER BY position,name",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )?;
        let mut out = Vec::new();
        for (id, name, position, flags) in rows {
            let mut row = Row {
                key: name.to_ascii_lowercase(),
                id,
                ..Row::default()
            };
            put(&mut row.fields, "name", name.into());
            put(&mut row.fields, "position", nonzero(position));
            put(&mut row.fields, "flags", nonzero(flags));
            out.push(row);
        }
        Ok(chosen(out, want))
    }
    fn tags(&self, want: &Want<'_>) -> Result<Vec<Row>> {
        let rows = all(
            self.db,
            "SELECT id,name,color FROM tag ORDER BY name",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )?;
        let mut out = Vec::new();
        for (id, name, color) in rows {
            let mut row = Row {
                key: name.to_ascii_lowercase(),
                id,
                ..Row::default()
            };
            put(&mut row.fields, "name", name.into());
            put(&mut row.fields, "color", color.into());
            out.push(row);
        }
        Ok(chosen(out, want))
    }

    /// Titles the reader did something with.
    const KEPT: &'static str = "(m.favorite OR m.state!=0 OR m.rating IS NOT NULL OR m.pinned OR m.notes!=''
        OR EXISTS(SELECT 1 FROM manga_stat s WHERE s.manga=m.id AND (s.visited IS NOT NULL OR s.bookmarks>0 OR s.saved>0))
        OR EXISTS(SELECT 1 FROM membership x WHERE x.manga=m.id) OR EXISTS(SELECT 1 FROM manga_tag x WHERE x.manga=m.id)
        OR EXISTS(SELECT 1 FROM tracking x WHERE x.manga=m.id) OR EXISTS(SELECT 1 FROM manga_override x WHERE x.manga=m.id)
        OR EXISTS(SELECT 1 FROM collection_item x WHERE x.manga=m.id)
        OR EXISTS(SELECT 1 FROM chapter c WHERE c.manga=m.id AND (c.finished OR c.progress>0 OR c.offset>0))
        OR m.id IN (SELECT c.manga FROM page_mark p JOIN chapter c ON c.id=p.chapter))";

    fn titles(&self, want: &Want<'_>) -> Result<Vec<Row>> {
        const COLUMNS: &str = "SELECT m.id,m.source,m.url,m.title,m.author,m.artist,m.description,m.genres,m.publication,m.kind,
            m.cover_url,m.language,m.year,m.publisher,m.memo,m.favorite,m.added,m.state,m.rating,m.pinned,m.notes,m.modified
            FROM manga m";
        // Of two rows for one title, the one whose source is installed counts.
        const ORDER: &str = "ORDER BY m.package LIKE 'unbound/%',m.favorite DESC,m.id";
        let read = |r: &SqlRow<'_>| {
            let source: i64 = r.get(1)?;
            let url: String = r.get(2)?;
            let modified: i64 = r.get(21)?;
            let added: Option<i64> = r.get(16)?;
            let mut fields = Values::new();
            if r.get(15)? {
                put(&mut fields, "library", added.unwrap_or(0).into());
            }
            put(&mut fields, "state", nonzero(r.get(17)?));
            put(&mut fields, "rating", r.get::<_, Option<i64>>(18)?.into());
            put(&mut fields, "pinned", flag(r.get(19)?));
            put(&mut fields, "notes", words(r.get(20)?));
            let info = MangaInfo {
                title: r.get(3)?,
                author: r.get(4)?,
                artist: r.get(5)?,
                description: r.get(6)?,
                genres: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
                publication: r.get(8)?,
                kind: r.get(9)?,
                cover: r.get(10)?,
                language: r.get(11)?,
                year: r.get(12)?,
                publisher: r.get(13)?,
                aliases: Vec::new(),
                memo: r.get(14)?,
            };
            Ok((
                Row {
                    key: manga_key(source, &url),
                    id: r.get(0)?,
                    fields,
                    info: None,
                    modified,
                    since: if modified > 0 {
                        modified
                    } else {
                        added.unwrap_or(0).saturating_mul(1000)
                    },
                },
                info,
            ))
        };
        let files = self.scope.files;
        let rows = match want {
            Want::Keys(keys) => {
                let mut out = Vec::new();
                for key in *keys {
                    if let Some(Name::Manga(source, url)) = parse_key(key) {
                        out.extend(one(
                            self.db,
                            &format!("{COLUMNS} WHERE m.source=? AND m.url=? {ORDER} LIMIT 1"),
                            params![source, url],
                            read,
                        )?);
                    }
                }
                out
            }
            _ => all(
                self.db,
                &format!(
                    "{COLUMNS} WHERE (m.source!=0 OR ?1) AND ({} OR (?1 AND (m.custom_cover OR m.work IS NOT NULL))) {ORDER}",
                    Self::KEPT
                ),
                [files],
                read,
            )?,
        };
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (mut row, mut info) in rows {
            if !seen.insert(row.key.clone()) {
                continue;
            }
            if !self.scope.memo {
                info.memo = None;
            }
            row.info = Some(self.title_details(&mut row, info)?);
            out.push(row);
        }
        Ok(out)
    }
    /// Fill in what other tables say, and return what describes the title.
    fn title_details(&self, row: &mut Row, mut info: MangaInfo) -> Result<Value> {
        let id = [row.id];
        let name = |r: &SqlRow<'_>| r.get::<_, String>(0);
        for category in all(
            self.db,
            "SELECT c.name FROM membership x JOIN category c ON c.name=x.name WHERE x.manga=?",
            id,
            name,
        )? {
            let key = format!("cat:{}", category.to_ascii_lowercase());
            put(&mut row.fields, key, category.into());
        }
        for tag in all(
            self.db,
            "SELECT t.name FROM manga_tag x JOIN tag t ON t.id=x.tag WHERE x.manga=?",
            id,
            name,
        )? {
            let key = format!("tag:{}", tag.to_ascii_lowercase());
            put(&mut row.fields, key, tag.into());
        }
        for group in all(
            self.db,
            "SELECT name FROM excluded_scanlator WHERE manga=?",
            id,
            name,
        )? {
            put(&mut row.fields, format!("hide:{group}"), true.into());
        }
        let edits = all(
            self.db,
            "SELECT field,original FROM manga_override WHERE manga=?",
            id,
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )?;
        for (field, _) in &edits {
            let value: Value = match field.as_str() {
                "title" => info.title.clone().into(),
                "author" => info.author.clone().into(),
                "artist" => info.artist.clone().into(),
                "description" => info.description.clone().into(),
                "genres" => info.genres.clone().into(),
                "publication" => info.publication.into(),
                "kind" => info.kind.into(),
                "language" => info.language.clone().into(),
                "year" => info.year.into(),
                "publisher" => info.publisher.clone().into(),
                _ => continue,
            };
            // The reader may have emptied a field, which is not the same as leaving it.
            row.fields.insert(format!("edit:{field}"), json!([value]));
        }
        for (service, link) in all(
            self.db,
            "SELECT service,remote,title,url,total FROM tracking WHERE manga=?",
            id,
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    TrackLink {
                        remote: r.get(1)?,
                        title: r.get(2)?,
                        url: r.get(3)?,
                        total: r.get(4)?,
                    },
                ))
            },
        )? {
            put(
                &mut row.fields,
                format!("track:{service}"),
                serde_json::to_value(link)?,
            );
        }
        info.aliases = all(
            self.db,
            "SELECT title,language FROM manga_alias WHERE manga=? ORDER BY title",
            id,
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // The description is the source's own; what the reader wrote over it travels as
        // an edit.
        let mut out = serde_json::to_value(info)?;
        for (field, original) in edits {
            if let Ok(Value::Object(mut was)) = serde_json::from_str(&original)
                && let Some(value) = was.remove(&field)
                && let Some(place) = out.get_mut(&field)
            {
                *place = value;
            }
        }
        Ok(out)
    }

    fn chapters(&self, want: &Want<'_>) -> Result<Vec<Row>> {
        const COLUMNS: &str = "SELECT c.id,m.source,m.url,c.url,c.title,c.number,c.volume,c.scanlator,c.language,c.uploaded,c.fetched,
            c.position,c.pages,c.memo,c.progress,c.offset,c.finished,c.visited,c.bookmark,c.modified";
        const TOUCHED: &str =
            "(c.progress>0 OR c.offset>0 OR c.finished OR c.bookmark OR c.visited IS NOT NULL
            OR c.id IN (SELECT chapter FROM page_mark))";
        let scope = &self.scope;
        let row = |r: &SqlRow<'_>, print: Option<String>| -> rusqlite::Result<(Row, ChapterInfo)> {
            let source: i64 = r.get(1)?;
            let (manga, url): (String, String) = (r.get(2)?, r.get(3)?);
            let modified: i64 = r.get(19)?;
            let reading = Reading {
                page: r.get(14)?,
                offset: (r.get::<_, f64>(15)? * 1000.).round().clamp(0., 1000.) as u32,
                finished: r.get(16)?,
                visited: r.get::<_, Option<i64>>(17)?.unwrap_or(0),
            };
            let mut fields = Values::new();
            if reading != Reading::default() {
                put(&mut fields, "read", json!(reading));
            }
            put(&mut fields, "mark", flag(r.get(18)?));
            let info = ChapterInfo {
                title: r.get(4)?,
                number: r.get::<_, Option<f64>>(5)?.map(thousandths),
                volume: r.get::<_, Option<f64>>(6)?.map(thousandths),
                scanlator: r.get(7)?,
                language: r.get(8)?,
                uploaded: r.get(9)?,
                fetched: r.get(10)?,
                position: r.get(11)?,
                pages: r.get(12)?,
                memo: r.get::<_, Option<String>>(13)?.filter(|_| scope.memo),
                file: None,
            };
            Ok((
                Row {
                    key: match &print {
                        Some(print) => file_key(print),
                        None => chapter_key(source, &manga, &url),
                    },
                    id: r.get(0)?,
                    fields,
                    info: None,
                    modified,
                    since: if modified > 0 {
                        modified
                    } else {
                        reading.visited.saturating_mul(1000)
                    },
                },
                info,
            ))
        };
        let mut found: Vec<(Row, ChapterInfo)> = Vec::new();
        let online = "FROM chapter c JOIN manga m ON m.id=c.manga";
        let on_disk =
            "FROM local_file f JOIN chapter c ON c.id=f.chapter JOIN manga m ON m.id=c.manga";
        match want {
            Want::Keys(keys) => {
                for key in *keys {
                    match parse_key(key) {
                        Some(Name::Chapter(source, manga, url)) => found.extend(one(
                            self.db,
                            &format!(
                                "{COLUMNS} {online} WHERE m.source=? AND m.url=? AND c.url=?
                                 ORDER BY m.package LIKE 'unbound/%',m.favorite DESC,m.id LIMIT 1"
                            ),
                            params![source, manga, url],
                            |r| row(r, None),
                        )?),
                        Some(Name::File(print)) => found.extend(one(
                            self.db,
                            &format!("{COLUMNS} {on_disk} WHERE f.fingerprint=? AND f.fingerprint!='' ORDER BY {FILE_ORDER} LIMIT 1"),
                            [&print],
                            |r| row(r, Some(print.clone())),
                        )?),
                        _ => {}
                    }
                }
            }
            Want::Title(key) => {
                if let Some(Name::Manga(source, url)) = parse_key(key) {
                    let filter = if scope.every_chapter { "1" } else { TOUCHED };
                    found.extend(all(
                        self.db,
                        &format!("{COLUMNS} {online} WHERE m.id=(SELECT id FROM manga x WHERE x.source=? AND x.url=?
                            ORDER BY x.package LIKE 'unbound/%',x.favorite DESC,x.id LIMIT 1) AND {filter} ORDER BY c.position,c.id"),
                        params![source, url],
                        |r| row(r, None),
                    )?);
                }
            }
            Want::All | Want::Since(_) => {
                let since = if let Want::Since(t) = want { *t } else { 0 };
                let filter = if scope.every_chapter {
                    format!("({TOUCHED} OR {})", Self::KEPT)
                } else if since > 0 {
                    // A chapter put back to unread has nothing left but its date.
                    "1".to_owned()
                } else {
                    TOUCHED.to_owned()
                };
                found.extend(all(
                    self.db,
                    &format!("{COLUMNS} {online} WHERE (m.source!=0 OR ?1) AND c.modified>=?2 AND {filter} ORDER BY m.id,c.position,c.id"),
                    params![scope.files, since],
                    |r| row(r, None),
                )?);
                if !scope.files {
                    // Elsewhere the same book has another path, but the same content.
                    found.extend(all(
                        self.db,
                        &format!("{COLUMNS},f.fingerprint {on_disk} WHERE m.source=0 AND f.fingerprint!='' AND c.modified>=?1 AND ({filter} OR c.modified>0) ORDER BY {FILE_ORDER}"),
                        [since],
                        |r| row(r, Some(r.get(20)?)),
                    )?);
                }
            }
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (mut row, mut info) in found {
            if seen.insert(row.key.clone()) {
                if !row.key.starts_with("[\"file\"") {
                    if scope.files && row.key.starts_with("[0,") {
                        info.file = one(
                            self.db,
                            "SELECT f.fingerprint,f.size,r.path FROM local_file f LEFT JOIN library_root r ON r.id=f.root
                             WHERE f.chapter=? ORDER BY f.missing,f.path LIMIT 1",
                            [row.id],
                            |r| Ok(LocalFile { fingerprint: r.get(0)?, size: r.get(1)?, root: r.get(2)? }),
                        )?;
                    }
                    row.info = Some(serde_json::to_value(&info)?);
                }
                out.push(row);
            }
        }
        Ok(out)
    }

    fn marks(&self, want: &Want<'_>) -> Result<Vec<Row>> {
        const COLUMNS: &str = "SELECT p.id,m.source,m.url,c.url,p.page,p.kind,p.note,p.created,
            (SELECT fingerprint FROM local_file WHERE chapter=c.id LIMIT 1)
            FROM page_mark p JOIN chapter c ON c.id=p.chapter JOIN manga m ON m.id=c.manga";
        let files = self.scope.files;
        let read = |r: &SqlRow<'_>| {
            let (source, manga, url): (i64, String, String) = (r.get(1)?, r.get(2)?, r.get(3)?);
            let (page, kind): (i64, i64) = (r.get(4)?, r.get(5)?);
            let print: Option<String> = r.get(8)?;
            let key = if source != 0 || files {
                Some(json!([source, manga, url, page, kind]).to_string())
            } else {
                print
                    .filter(|p| !p.is_empty())
                    .map(|p| json!(["file", p, page, kind]).to_string())
            };
            let created: i64 = r.get(7)?;
            let mut fields = Values::new();
            put(
                &mut fields,
                "mark",
                json!({"note": r.get::<_, String>(6)?, "created": created}),
            );
            Ok(key.map(|key| Row {
                key,
                id: r.get(0).unwrap_or_default(),
                fields,
                info: None,
                modified: 0,
                since: created.saturating_mul(1000),
            }))
        };
        if let Want::Keys(keys) = want {
            let mut out = Vec::new();
            for key in *keys {
                let Some((name, page, kind)) = parse_mark(key) else {
                    continue;
                };
                if let Some(chapter) = self.chapter_id(&name)? {
                    out.extend(
                        one(
                            self.db,
                            &format!("{COLUMNS} WHERE p.chapter=? AND p.page=? AND p.kind=?"),
                            params![chapter, page, kind],
                            read,
                        )?
                        .flatten()
                        .map(|row| Row {
                            key: key.clone(),
                            ..row
                        }),
                    );
                }
            }
            return Ok(out);
        }
        Ok(all(self.db, &format!("{COLUMNS} ORDER BY p.id"), [], read)?
            .into_iter()
            .flatten()
            .collect())
    }
    fn chapter_id(&self, name: &Name) -> Result<Option<i64>> {
        match name {
            Name::Chapter(source, manga, url) => one(
                self.db,
                "SELECT c.id FROM chapter c JOIN manga m ON m.id=c.manga WHERE m.source=? AND m.url=? AND c.url=?
                 ORDER BY m.package LIKE 'unbound/%',m.favorite DESC,m.id LIMIT 1",
                params![source, manga, url],
                |r| r.get(0),
            ),
            Name::File(print) => one(
                self.db,
                &format!("SELECT c.id FROM local_file f JOIN chapter c ON c.id=f.chapter WHERE f.fingerprint=? AND f.fingerprint!='' ORDER BY {FILE_ORDER} LIMIT 1"),
                [print],
                |r| r.get(0),
            ),
            Name::Manga(..) => Ok(None),
        }
    }
    pub fn manga_id(&self, key: &str) -> Result<Option<i64>> {
        let Some(Name::Manga(source, url)) = parse_key(key) else {
            return Ok(None);
        };
        one(
            self.db,
            "SELECT id FROM manga m WHERE source=? AND url=? ORDER BY m.package LIKE 'unbound/%',m.favorite DESC,m.id LIMIT 1",
            params![source, url],
            |r| r.get(0),
        )
    }

    fn collections(&self, want: &Want<'_>) -> Result<Vec<Row>> {
        let rows = all(
            self.db,
            "SELECT id,name,description,rule,position FROM collection ORDER BY position,name",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )?;
        let mut out = Vec::new();
        for (id, name, description, rule, position) in rows {
            let mut row = Row {
                key: name.to_ascii_lowercase(),
                id,
                ..Row::default()
            };
            put(&mut row.fields, "name", name.into());
            put(&mut row.fields, "description", words(description));
            put(&mut row.fields, "position", nonzero(position));
            if let Some(rule) = rule {
                let mut rule: Value = serde_json::from_str(&rule)?;
                self.name_collections(&mut rule)?;
                put(&mut row.fields, "rule", rule);
            }
            for (source, url, at) in all(
                self.db,
                "SELECT m.source,m.url,x.position FROM collection_item x JOIN manga m ON m.id=x.manga
                 WHERE x.collection=?1 AND (m.source!=0 OR ?2)",
                params![id, self.scope.files],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )? {
                put(
                    &mut row.fields,
                    format!("item:{}", manga_key(source, &url)),
                    at.into(),
                );
            }
            out.push(row);
        }
        Ok(chosen(out, want))
    }
    /// Rules may mention other collections by their row number, which only this
    /// database understands. Names work everywhere.
    fn name_collections(&self, rule: &mut Value) -> Result<()> {
        match rule {
            Value::Array(list) => {
                for part in list {
                    self.name_collections(part)?;
                }
            }
            Value::Object(map) => {
                if map.get("field").and_then(Value::as_str) == Some("collection") {
                    let id = match map.get("value") {
                        Some(Value::String(s)) => s.parse::<i64>().ok(),
                        Some(Value::Number(n)) => n.as_f64().map(|n| n as i64),
                        _ => None,
                    };
                    if let Some(id) = id
                        && let Some(name) = one(
                            self.db,
                            "SELECT name FROM collection WHERE id=?",
                            [id],
                            |r| r.get::<_, String>(0),
                        )?
                    {
                        map.insert("value".to_owned(), name.into());
                    }
                } else {
                    for part in map.values_mut() {
                        self.name_collections(part)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    // Session keys are digests. With the original visit we can use the time
    // index instead of hashing the entire history for every incoming batch.
    fn session(&self, key: &str, value: &Value) -> Result<Option<Row>> {
        let Some(started) = value.get("started").and_then(Value::as_i64) else {
            return Ok(None);
        };
        let mut stmt = self.db.prepare_cached(
            "SELECT id,title,source,language,seconds,pages,completed FROM session WHERE started=?",
        )?;
        let mut rows = stmt.query([started])?;
        while let Some(r) = rows.next()? {
            let data = SessionData {
                title: r.get(1)?,
                source: r.get(2)?,
                language: r.get(3)?,
                started,
                seconds: r.get(4)?,
                pages: r.get(5)?,
                completed: r.get(6)?,
            };
            if data.key() == key {
                return Ok(Some(Row {
                    key: key.to_owned(),
                    id: r.get(0)?,
                    fields: [("session".into(), json!(data))].into(),
                    since: started.saturating_mul(1000),
                    ..Row::default()
                }));
            }
        }
        Ok(None)
    }

    fn sessions(&mut self, want: &Want<'_>) -> Result<Vec<Row>> {
        const COLUMNS: &str = "SELECT s.id,s.title,s.source,s.language,s.started,s.seconds,s.pages,s.completed,
            m.source,m.url,c.url FROM session s LEFT JOIN manga m ON m.id=s.manga LEFT JOIN chapter c ON c.id=s.chapter";
        let files = self.scope.files;
        let read = |r: &SqlRow<'_>| {
            let data = SessionData {
                title: r.get(1)?,
                source: r.get(2)?,
                language: r.get(3)?,
                started: r.get(4)?,
                seconds: r.get(5)?,
                pages: r.get(6)?,
                completed: r.get(7)?,
            };
            let source: Option<i64> = r.get(8)?;
            let manga: Option<String> = r.get(9)?;
            let chapter: Option<String> = r.get(10)?;
            // Which title it was helps where it exists; its path would say too much.
            let info = source
                .filter(|s| *s != 0 || files)
                .zip(manga)
                .map(|(source, manga)| json!([source, manga, chapter]));
            let mut fields = Values::new();
            put(&mut fields, "session", json!(data));
            Ok(Row {
                key: data.key(),
                id: r.get(0)?,
                fields,
                info,
                modified: 0,
                since: data.started.saturating_mul(1000),
            })
        };
        if let Want::Keys(keys) = want {
            if self.sessions.is_none() {
                let known = all(self.db, COLUMNS, [], |r| {
                    read(r).map(|row| (row.key, row.id))
                })?;
                self.sessions = Some(known.into_iter().collect());
            }
            let known = self.sessions.as_ref();
            let mut out = Vec::new();
            for key in *keys {
                if let Some(id) = known.and_then(|k| k.get(key)) {
                    out.extend(one(
                        self.db,
                        &format!("{COLUMNS} WHERE s.id=?"),
                        [id],
                        read,
                    )?);
                }
            }
            return Ok(out);
        }
        // Stretches end when they are saved, a while after they started.
        let since = if let Want::Since(t) = want {
            t / 1000 - 86_400
        } else {
            i64::MIN
        };
        all(
            self.db,
            &format!("{COLUMNS} WHERE s.started>=? ORDER BY s.id"),
            [since],
            read,
        )
    }

    fn presets(&self) -> Result<BTreeMap<i64, Preferences>> {
        let raw: Option<String> = one(
            self.db,
            "SELECT value FROM setting WHERE key='presets'",
            [],
            |r| r.get(0),
        )?;
        match raw {
            Some(s) => Ok(serde_json::from_str(&s)?),
            None => Ok(BTreeMap::new()),
        }
    }

    fn settings(&self, want: &Want<'_>) -> Result<Vec<Row>> {
        let mut out = Vec::new();
        // One document on disk, but changing how comics are read leaves manga alone.
        let (presets, settings) = match want {
            Want::Keys(keys) => {
                let n = keys.iter().filter(|k| k.starts_with("preset ")).count();
                (n > 0, n < keys.len())
            }
            _ => (true, true),
        };
        if presets {
            for (code, prefs) in self.presets()? {
                let preset = ContentKind::from_code(code);
                if preset.code() == code {
                    let value = serde_json::to_value(Preferences { preset, ..prefs }.checked())?;
                    out.push(Row {
                        key: format!("preset {code}"),
                        fields: [("value".to_owned(), value)].into(),
                        ..Row::default()
                    });
                }
            }
        }
        if !settings {
            return Ok(chosen(out, want));
        }
        let raw: Option<String> = one(
            self.db,
            "SELECT value FROM setting WHERE key='settings'",
            [],
            |r| r.get(0),
        )?;
        let usual = serde_json::to_value(Settings::default())?;
        let now = match raw {
            Some(raw) => serde_json::to_value(Settings::from_saved(&serde_json::from_str(&raw)?))?,
            None if self.scope.files && matches!(want, Want::All) => {
                for key in usual.as_object().into_iter().flatten().map(|(key, _)| key) {
                    out.push(Row {
                        key: key.clone(),
                        ..Row::default()
                    });
                }
                return Ok(out);
            }
            None => return Ok(chosen(out, want)),
        };
        for (key, value) in now.as_object().into_iter().flatten() {
            if !self.scope.files && !PORTABLE.contains(&key.as_str()) {
                continue;
            }
            let mut fields = Values::new();
            if usual.get(key) != Some(value) {
                put(&mut fields, "value", value.clone());
            }
            out.push(Row {
                key: key.clone(),
                fields,
                ..Row::default()
            });
        }
        Ok(chosen(out, want))
    }

    fn preferences(&self, want: &Want<'_>) -> Result<Vec<Row>> {
        let mut out = Vec::new();
        let mut add = |key, raw: String| -> Result<()> {
            if let Ok(value) = serde_json::from_str::<Preferences>(&raw) {
                out.push(Row {
                    key,
                    fields: [("value".into(), serde_json::to_value(value.checked())?)].into(),
                    ..Row::default()
                });
            }
            Ok(())
        };
        if let Want::Keys(keys) = want {
            for key in *keys {
                if let Some(place) = self.preference_place(key)?
                    && let Some(raw) = one(
                        self.db,
                        "SELECT value FROM setting WHERE key=?",
                        [place],
                        |r| r.get(0),
                    )?
                {
                    add(key.clone(), raw)?;
                }
            }
        } else {
            let mut stmt = self.db.prepare_cached(
                "SELECT key,value FROM setting WHERE key='reader' OR key LIKE 'source/%' OR key LIKE 'book/%' OR key LIKE 'chapter/%'")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                if let Some(key) = self.preference_key(&row.get::<_, String>(0)?)? {
                    add(key, row.get(1)?)?;
                }
            }
        }
        Ok(out)
    }
    /// `book/12` means nothing elsewhere: the title itself takes the place of its row.
    fn preference_key(&self, place: &str) -> Result<Option<String>> {
        let Some((kind, id)) = place.split_once('/') else {
            return Ok(Some(place.to_owned()));
        };
        let Ok(id) = id.parse::<i64>() else {
            return Ok(None);
        };
        let files = self.scope.files;
        Ok(match kind {
            "source" => Some(format!("source {id}")),
            "book" => one(
                self.db,
                "SELECT source,url FROM manga WHERE id=? AND (source!=0 OR ?)",
                params![id, files],
                |r| {
                    Ok(format!(
                        "manga {}",
                        manga_key(r.get(0)?, &r.get::<_, String>(1)?)
                    ))
                },
            )?,
            "chapter" => one(
                self.db,
                "SELECT m.source,m.url,c.url FROM chapter c JOIN manga m ON m.id=c.manga WHERE c.id=? AND (m.source!=0 OR ?)",
                params![id, files],
                |r| {
                    Ok(format!(
                        "chapter {}",
                        chapter_key(r.get(0)?, &r.get::<_, String>(1)?, &r.get::<_, String>(2)?)
                    ))
                },
            )?,
            _ => None,
        })
    }
    fn preference_place(&self, key: &str) -> Result<Option<String>> {
        let Some((kind, rest)) = key.split_once(' ') else {
            return Ok((key == "reader").then(|| key.to_owned()));
        };
        Ok(match kind {
            "source" => rest.parse::<i64>().ok().map(|id| format!("source/{id}")),
            "manga" if matches!(parse_key(rest), Some(Name::Manga(s, _)) if s != 0 || self.scope.files) => {
                self.manga_id(rest)?.map(|id| format!("book/{id}"))
            }
            "chapter" => match parse_key(rest) {
                Some(name @ Name::Chapter(s, _, _)) if s != 0 || self.scope.files => {
                    self.chapter_id(&name)?.map(|id| format!("chapter/{id}"))
                }
                _ => None,
            },
            _ => None,
        })
    }

    // ── Writing ───────────────────────────────────────────────────────────────────

    /// Give a thing these values, making it first when it does not exist and `info`
    /// says enough. `at` becomes the moment of its last change. Returns whether the
    /// database now holds the values.
    pub fn write(
        &mut self,
        kind: Kind,
        key: &str,
        values: &Values,
        info: Option<&Value>,
        at: i64,
    ) -> Result<bool> {
        match kind {
            Kind::Category => self.write_category(key, values),
            Kind::Tag => self.write_tag(key, values),
            Kind::Manga => self.write_title(key, values, info, at),
            Kind::Chapter => self.write_chapter(key, values, info, at),
            Kind::Mark => self.write_mark(key, values),
            Kind::Collection => self.write_collection(key, values),
            Kind::Session => self.write_session(key, values, info),
            Kind::Setting => self.write_setting(key, values),
            Kind::Preference => self.write_preference(key, values),
        }
    }
    fn run(&self, sql: &str, p: impl rusqlite::Params) -> Result<usize> {
        Ok(self.db.prepare_cached(sql)?.execute(p)?)
    }
    fn bury(&self, kind: Kind, name: &str) -> Result<()> {
        self.run(
            "INSERT INTO tombstone(kind,key,at) VALUES(?,?,CAST(unixepoch('subsec')*1000 AS INTEGER))
             ON CONFLICT(kind,key) DO UPDATE SET at=excluded.at",
            [kind.as_str(), name],
        )?;
        Ok(())
    }

    fn write_category(&self, key: &str, values: &Values) -> Result<bool> {
        match values.get("name") {
            Some(Value::Null) => {
                if self.run("DELETE FROM category WHERE name=?", [key])? > 0 {
                    self.bury(Kind::Category, key)?;
                }
                return Ok(true);
            }
            Some(name) => {
                let Some(name) = name.as_str().filter(|n| n.eq_ignore_ascii_case(key)) else {
                    return Ok(false);
                };
                self.run(
                    "INSERT INTO category(name) VALUES(?) ON CONFLICT(name) DO UPDATE SET name=excluded.name",
                    [name],
                )?;
            }
            None => {}
        }
        for (field, column) in [("position", "position"), ("flags", "flags")] {
            if let Some(v) = values.get(field) {
                self.run(
                    &format!("UPDATE category SET {column}=? WHERE name=?"),
                    params![v.as_i64().unwrap_or(0), key],
                )?;
            }
        }
        Ok(true)
    }
    fn write_tag(&self, key: &str, values: &Values) -> Result<bool> {
        match values.get("name") {
            Some(Value::Null) => {
                if self.run("DELETE FROM tag WHERE name=?", [key])? > 0 {
                    self.bury(Kind::Tag, key)?;
                }
                return Ok(true);
            }
            Some(name) => {
                let Some(name) = name.as_str().filter(|n| n.eq_ignore_ascii_case(key)) else {
                    return Ok(false);
                };
                self.run(
                    "INSERT INTO tag(name) VALUES(?) ON CONFLICT(name) DO UPDATE SET name=excluded.name",
                    [name],
                )?;
            }
            None => {}
        }
        if let Some(color) = values.get("color") {
            self.run(
                "UPDATE tag SET color=? WHERE name=?",
                params![color.as_i64(), key],
            )?;
        }
        Ok(true)
    }

    fn package(&self, source: i64) -> Result<String> {
        if source == 0 {
            return Ok("local".to_owned());
        }
        Ok(one(
            self.db,
            "SELECT package FROM source WHERE id=?",
            [source],
            |r| r.get(0),
        )?
        .unwrap_or_else(|| format!("unbound/{source}")))
    }
    pub fn make_title(&self, key: &str, info: &Value) -> Result<Option<i64>> {
        let Some(Name::Manga(source, url)) = parse_key(key) else {
            return Ok(None);
        };
        if source == 0 && !self.scope.files {
            return Ok(None);
        }
        let info: MangaInfo = serde_json::from_value(info.clone()).unwrap_or_default();
        let title = if info.title.trim().is_empty() {
            &url
        } else {
            &info.title
        };
        let id: i64 = self
            .db
            .prepare_cached(
                "INSERT INTO manga(id,package,source,url,title,sort_key,author,artist,description,genres,publication,kind,cover_url,
                    language,year,publisher,memo) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) RETURNING id",
            )?
            .query_row(
                params![
                    sumiya_database::next_manga_id(self.db)?,
                    self.package(source)?,
                    source,
                    url,
                    title,
                    text::sort_key(title),
                    info.author,
                    info.artist,
                    info.description,
                    serde_json::to_string(&info.genres)?,
                    info.publication,
                    info.kind,
                    info.cover,
                    info.language,
                    info.year,
                    info.publisher,
                    info.memo
                ],
                |r| r.get(0),
            )?;
        for (name, language) in info.aliases.iter().take(100) {
            self.run(
                // Not `OR IGNORE`, which would also rule in the trigger that feeds the search.
                "INSERT INTO manga_alias(manga,title,language) VALUES(?,?,?) ON CONFLICT DO NOTHING",
                params![id, name, language],
            )?;
        }
        self.derive(id)?;
        Ok(Some(id))
    }
    /// Bring the tables that answer questions about genres and people in line.
    fn derive(&self, id: i64) -> Result<()> {
        let row = one(
            self.db,
            "SELECT title,author,artist,genres FROM manga WHERE id=?",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )?;
        let Some((title, author, artist, genres)) = row else {
            return Ok(());
        };
        self.run(
            "UPDATE manga SET sort_key=? WHERE id=?",
            params![text::sort_key(&title), id],
        )?;
        self.run("DELETE FROM manga_genre WHERE manga=?", [id])?;
        self.run("DELETE FROM manga_person WHERE manga=?", [id])?;
        for genre in serde_json::from_str::<Vec<String>>(&genres).unwrap_or_default() {
            self.run(
                "INSERT OR IGNORE INTO manga_genre VALUES(?,?)",
                params![id, genre],
            )?;
        }
        for (names, role) in [(author, 0), (artist, 1)] {
            for name in names
                .iter()
                .flat_map(|n| n.split([',', ';']))
                .map(str::trim)
                .filter(|n| !n.is_empty())
            {
                self.run(
                    "INSERT OR IGNORE INTO manga_person VALUES(?,?,?)",
                    params![id, name, role],
                )?;
            }
        }
        Ok(())
    }

    fn write_title(
        &self,
        key: &str,
        values: &Values,
        info: Option<&Value>,
        at: i64,
    ) -> Result<bool> {
        let id = match self.manga_id(key)? {
            Some(id) => id,
            None => match info {
                // Titles nobody has any use for are not brought back to life.
                Some(info) if values.values().any(|v| !v.is_null()) => {
                    match self.make_title(key, info)? {
                        Some(id) => id,
                        None => return Ok(false),
                    }
                }
                _ => return Ok(false),
            },
        };
        for (field, value) in values {
            match field.split_once(':') {
                None => match field.as_str() {
                    "library" => {
                        self.run(
                            "UPDATE manga SET listed=iif(favorite AND NOT ?1,unixepoch(),listed),
                                favorite=?1,added=nullif(?2,0) WHERE id=?3",
                            params![!value.is_null(), value.as_i64().unwrap_or(0), id],
                        )?;
                    }
                    "state" => {
                        self.run(
                            "UPDATE manga SET state=? WHERE id=?",
                            params![value.as_i64().unwrap_or(0), id],
                        )?;
                    }
                    "rating" => {
                        self.run(
                            "UPDATE manga SET rating=? WHERE id=?",
                            params![value.as_i64().filter(|n| (1..=100).contains(n)), id],
                        )?;
                    }
                    "pinned" => {
                        self.run(
                            "UPDATE manga SET pinned=? WHERE id=?",
                            params![value.as_bool().unwrap_or(false), id],
                        )?;
                    }
                    "notes" => {
                        self.run(
                            "UPDATE manga SET notes=? WHERE id=?",
                            params![value.as_str().unwrap_or_default(), id],
                        )?;
                    }
                    _ => {}
                },
                Some(("cat", name)) => {
                    if value.is_null() {
                        self.run(
                            "DELETE FROM membership WHERE manga=? AND name=?",
                            params![id, name],
                        )?;
                    } else {
                        // Not when the category was deleted in the meantime.
                        self.run(
                            "INSERT OR IGNORE INTO membership(manga,name) SELECT ?,name FROM category WHERE name=?",
                            params![id, name],
                        )?;
                    }
                }
                Some(("tag", name)) => {
                    if value.is_null() {
                        self.run(
                            "DELETE FROM manga_tag WHERE manga=? AND tag=(SELECT id FROM tag WHERE name=?)",
                            params![id, name],
                        )?;
                    } else {
                        self.run(
                            "INSERT OR IGNORE INTO manga_tag(manga,tag) SELECT ?,id FROM tag WHERE name=?",
                            params![id, name],
                        )?;
                    }
                }
                Some(("hide", name)) => {
                    let sql = if value.is_null() {
                        "DELETE FROM excluded_scanlator WHERE manga=? AND name=?"
                    } else {
                        "INSERT OR IGNORE INTO excluded_scanlator(manga,name) VALUES(?,?)"
                    };
                    self.run(sql, params![id, name])?;
                }
                Some(("track", service)) => self.write_link(id, service, value)?,
                Some(("edit", column)) => self.write_edit(id, column, value)?,
                Some(_) => {}
            }
        }
        // Said last, and by itself, so that the clock of this computer has no say.
        self.run("UPDATE manga SET modified=? WHERE id=?", params![at, id])?;
        Ok(true)
    }
    fn write_link(&self, id: i64, service: &str, value: &Value) -> Result<()> {
        if value.is_null() {
            self.run(
                "DELETE FROM tracking WHERE manga=? AND service=?",
                params![id, service],
            )?;
            self.run(
                "DELETE FROM track_queue WHERE manga=? AND service=?",
                params![id, service],
            )?;
            return Ok(());
        }
        let link: TrackLink = serde_json::from_value(value.clone()).unwrap_or_default();
        if !link.remote.is_empty() {
            self.run(
                "DELETE FROM track_queue WHERE manga=?1 AND service=?2 AND EXISTS(
                 SELECT 1 FROM tracking WHERE manga=?1 AND service=?2 AND remote<>?3)",
                params![id, service, link.remote],
            )?;
            // What was agreed with the service belongs to the account of this computer.
            self.run(
                "INSERT INTO tracking(manga,service,remote,title,url,total) VALUES(?,?,?,?,?,?)
                 ON CONFLICT(manga,service) DO UPDATE SET title=excluded.title,url=excluded.url,total=excluded.total,
                    synced=CASE WHEN remote=excluded.remote THEN synced END,
                    local_progress=CASE WHEN remote=excluded.remote THEN local_progress END,
                    entry=CASE WHEN remote=excluded.remote THEN entry END,remote=excluded.remote",
                params![id, service, link.remote, link.title, link.url, link.total],
            )?;
        }
        Ok(())
    }
    fn write_edit(&self, id: i64, column: &str, value: &Value) -> Result<()> {
        if !EDITABLE.contains(&column) {
            return Ok(());
        }
        let coded = matches!(column, "publication" | "kind");
        let sql = |v: &Value| match v {
            Value::String(s) => Sql::Text(s.clone()),
            Value::Number(n) => Sql::Integer(n.as_i64().unwrap_or(0)),
            Value::Array(list) => Sql::Text(Value::Array(list.clone()).to_string()),
            _ if column == "genres" => Sql::Text("[]".to_owned()),
            _ if coded => Sql::Integer(0),
            _ if column == "title" => Sql::Text(String::new()),
            _ => Sql::Null,
        };
        let wanted = if value.is_null() {
            // Back to what the source says, which waits beside the edit.
            let original: Option<String> = one(
                self.db,
                "DELETE FROM manga_override WHERE manga=? AND field=? RETURNING original",
                params![id, column],
                |r| r.get(0),
            )?;
            let original = original.and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
            match original.and_then(|o| o.get(column).cloned()) {
                Some(v) => v,
                None => return Ok(()),
            }
        } else {
            let expression = if column == "genres" {
                "json(genres)"
            } else {
                column
            };
            self.run(
                &format!(
                    "INSERT OR IGNORE INTO manga_override(manga,field,original)
                     SELECT id,?2,json_object(?2,{expression}) FROM manga WHERE id=?1"
                ),
                params![id, column],
            )?;
            value.get(0).cloned().unwrap_or_default()
        };
        if column == "title" && wanted.as_str().is_none_or(|t| t.trim().is_empty()) {
            return Ok(());
        }
        self.run(
            &format!("UPDATE manga SET {column}=? WHERE id=?"),
            params![sql(&wanted), id],
        )?;
        self.derive(id)
    }

    fn write_chapter(
        &self,
        key: &str,
        values: &Values,
        info: Option<&Value>,
        at: i64,
    ) -> Result<bool> {
        let Some(name) = parse_key(key) else {
            return Ok(false);
        };
        let id = match (self.chapter_id(&name)?, &name) {
            (Some(id), _) => id,
            (None, Name::Chapter(source, manga, url)) => {
                let Some(manga) = self.manga_id(&manga_key(*source, manga))? else {
                    return Ok(false);
                };
                // Books on disk come from the folder they are in, nothing else.
                if *source == 0 && !self.scope.files {
                    return Ok(false);
                }
                let info: ChapterInfo = info
                    .and_then(|i| serde_json::from_value(i.clone()).ok())
                    .unwrap_or_default();
                let id: i64 = self.db
                    .prepare_cached(
                        "INSERT INTO chapter(id,manga,url,title,number,volume,scanlator,language,uploaded,fetched,position,pages,memo,offline)
                         VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?) RETURNING id",
                    )?
                    .query_row(
                        params![
                            sumiya_database::next_chapter_id(self.db)?,
                            manga,
                            url,
                            info.title,
                            info.number.map(number),
                            info.volume.map(number),
                            info.scanlator,
                            info.language,
                            info.uploaded,
                            info.fetched,
                            info.position,
                            info.pages,
                            info.memo,
                            *source == 0 && local_path(std::path::Path::new(url))
                        ],
                        |r| r.get(0),
                    )?;
                if *source == 0 {
                    // A scan can recognise a moved book. Older backups give
                    // only its path, so the file still needs to be checked.
                    let file = info.file.unwrap_or_default();
                    self.run(
                        "INSERT INTO local_file(path,chapter,root,size,modified,fingerprint,missing)
                         VALUES(?,?,(SELECT id FROM library_root WHERE path=?),?,?,?,0)
                         ON CONFLICT DO NOTHING",
                        params![url, id, file.root, file.size.max(0), crate::UNCHECKED_FILE, file.fingerprint],
                    )?;
                }
                id
            }
            _ => return Ok(false),
        };
        if let Some(value) = values.get("read") {
            let reading: Reading = serde_json::from_value(value.clone()).unwrap_or_default();
            self.run(
                "UPDATE chapter SET progress=min(?,coalesce(pages,3000)),offset=?,finished=?,visited=nullif(?,0) WHERE id=?",
                params![
                    reading.page,
                    f64::from(reading.offset.min(1000)) / 1000.,
                    reading.finished,
                    reading.visited,
                    id
                ],
            )?;
        }
        if let Some(value) = values.get("mark") {
            self.run(
                "UPDATE chapter SET bookmark=? WHERE id=?",
                params![value.as_bool().unwrap_or(false), id],
            )?;
        }
        self.run("UPDATE chapter SET modified=? WHERE id=?", params![at, id])?;
        Ok(true)
    }

    fn write_mark(&self, key: &str, values: &Values) -> Result<bool> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Mark {
            note: String,
            created: i64,
        }
        let Some((name, page, kind)) = parse_mark(key) else {
            return Ok(false);
        };
        let (Some(chapter), Some(value)) = (self.chapter_id(&name)?, values.get("mark")) else {
            return Ok(false);
        };
        if value.is_null() {
            if self.run(
                "DELETE FROM page_mark WHERE chapter=? AND page=? AND kind=?",
                params![chapter, page, kind],
            )? > 0
            {
                self.bury(Kind::Mark, key)?;
            }
            return Ok(true);
        }
        let mark: Mark = serde_json::from_value(value.clone()).unwrap_or_default();
        self.run(
            "INSERT INTO page_mark(chapter,page,kind,note,created) VALUES(?,?,?,?,?)
             ON CONFLICT(chapter,page,kind) DO UPDATE SET note=excluded.note,created=excluded.created",
            params![chapter, page, kind, mark.note, mark.created],
        )?;
        Ok(true)
    }

    fn write_collection(&self, key: &str, values: &Values) -> Result<bool> {
        match values.get("name") {
            Some(Value::Null) => {
                if self.run("DELETE FROM collection WHERE name=?", [key])? > 0 {
                    self.bury(Kind::Collection, key)?;
                }
                return Ok(true);
            }
            Some(name) => {
                let Some(name) = name.as_str().filter(|n| n.eq_ignore_ascii_case(key)) else {
                    return Ok(false);
                };
                self.run(
                    "INSERT INTO collection(name) VALUES(?) ON CONFLICT(name) DO UPDATE SET name=excluded.name",
                    [name],
                )?;
            }
            None => {}
        }
        let Some(id) = one(
            self.db,
            "SELECT id FROM collection WHERE name=?",
            [key],
            |r| r.get::<_, i64>(0),
        )?
        else {
            return Ok(false);
        };
        let mut complete = true;
        for (field, value) in values {
            match field.as_str() {
                "description" => {
                    self.run(
                        "UPDATE collection SET description=? WHERE id=?",
                        params![value.as_str().unwrap_or_default(), id],
                    )?;
                }
                "position" => {
                    self.run(
                        "UPDATE collection SET position=? WHERE id=?",
                        params![value.as_i64().unwrap_or(0), id],
                    )?;
                }
                "rule" => {
                    // A rule this version cannot read would break the whole list.
                    let rule = checked_rule(value);
                    if self.scope.files && !value.is_null() && rule.is_none() {
                        continue;
                    }
                    let raw = rule.map(|r| serde_json::to_string(&r)).transpose()?;
                    self.run("UPDATE collection SET rule=? WHERE id=?", params![raw, id])?;
                }
                _ => {
                    let Some(title) = field.strip_prefix("item:") else {
                        continue;
                    };
                    let Some(manga) = self.manga_id(title)? else {
                        complete &= value.is_null();
                        continue;
                    };
                    match value.as_i64() {
                        Some(at) => self.run(
                            "INSERT INTO collection_item(collection,manga,position) VALUES(?,?,?)
                             ON CONFLICT(collection,manga) DO UPDATE SET position=excluded.position",
                            params![id, manga, at],
                        )?,
                        None => self.run(
                            "DELETE FROM collection_item WHERE collection=? AND manga=?",
                            params![id, manga],
                        )?,
                    };
                }
            }
        }
        Ok(complete)
    }

    fn write_session(&mut self, key: &str, values: &Values, info: Option<&Value>) -> Result<bool> {
        let Some(value) = values.get("session") else {
            return Ok(false);
        };
        if value.is_null() {
            if let Some(row) = self.find(Kind::Session, key)? {
                self.run("DELETE FROM session WHERE id=?", [row.id])?;
                if let Some(map) = &mut self.sessions {
                    map.remove(key);
                }
            }
            return Ok(true);
        }
        let Ok(data) = serde_json::from_value::<SessionData>(value.clone()) else {
            return Ok(false);
        };
        if !data.valid() || data.key() != key {
            return Ok(false);
        }
        if self.session(key, value)?.is_some() {
            return Ok(true);
        }
        let place: Option<(i64, String, Option<String>)> =
            info.and_then(|i| serde_json::from_value(i.clone()).ok());
        let (mut manga, mut chapter) = (None, None);
        if let Some((source, title, url)) = place {
            manga = self.manga_id(&manga_key(source, &title))?;
            if let Some(url) = url {
                chapter = self.chapter_id(&Name::Chapter(source, title, url))?;
            }
        }
        let id: i64 = self
            .db
            .prepare_cached(
                "INSERT INTO session(manga,chapter,title,source,language,started,seconds,pages,completed)
                 VALUES(?,?,?,?,?,?,?,?,?) RETURNING id",
            )?
            .query_row(
                params![
                    manga,
                    chapter,
                    data.title,
                    data.source,
                    data.language,
                    data.started,
                    data.seconds,
                    data.pages,
                    data.completed
                ],
                |r| r.get(0),
            )?;
        if let Some(map) = &mut self.sessions {
            map.insert(key.to_owned(), id);
        }
        Ok(true)
    }

    fn write_preset(&self, name: &str, value: &Value) -> Result<bool> {
        let Some(preset) = preset_kind(name) else {
            return Ok(false);
        };
        let mut saved = self.presets()?;
        if value.is_null() {
            saved.remove(&preset.code());
        } else {
            let Some(prefs) = read_preset(preset, value) else {
                return Ok(false);
            };
            saved.insert(preset.code(), prefs);
        }
        if saved.is_empty() {
            self.run("DELETE FROM setting WHERE key='presets'", [])?;
        } else {
            self.run(
                "INSERT INTO setting(key,value) VALUES('presets',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [serde_json::to_string(&saved)?],
            )?;
        }
        Ok(true)
    }

    fn write_setting(&self, key: &str, values: &Values) -> Result<bool> {
        let Some(value) = values.get("value") else {
            return Ok(false);
        };
        if let Some(name) = key.strip_prefix("preset ") {
            return self.write_preset(name, value);
        }
        if !self.scope.files && !PORTABLE.contains(&key) {
            return Ok(false);
        }
        let raw: Option<String> = one(
            self.db,
            "SELECT value FROM setting WHERE key='settings'",
            [],
            |r| r.get(0),
        )?;
        let now = match raw {
            Some(raw) => Settings::from_saved(&serde_json::from_str(&raw)?),
            None => Settings::default(),
        };
        let mut document = serde_json::to_value(now)?;
        let usual = serde_json::to_value(Settings::default())?;
        let Some(map) = document.as_object_mut().filter(|m| m.contains_key(key)) else {
            // From a later version: kept, but nothing here can use it.
            return Ok(false);
        };
        let value = if value.is_null() {
            usual.get(key).cloned().unwrap_or_default()
        } else {
            value.clone()
        };
        map.insert(key.to_owned(), value);
        let mut next = Settings::from_saved(&document);
        // Only a backup can bring paths from another computer. A portable
        // preference must not unset local folders on a disconnected drive.
        if self.scope.files {
            for folder in [
                &mut next.downloads.folder,
                &mut next.cache.folder,
                &mut next.backup.folder,
            ] {
                if folder.as_ref().is_some_and(|f| !f.is_dir()) {
                    *folder = None;
                }
            }
        }
        self.run(
            "INSERT INTO setting(key,value) VALUES('settings',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [serde_json::to_string(&next)?],
        )?;
        Ok(true)
    }
    fn write_preference(&self, key: &str, values: &Values) -> Result<bool> {
        let (Some(place), Some(value)) = (self.preference_place(key)?, values.get("value")) else {
            return Ok(false);
        };
        if value.is_null() {
            self.run("DELETE FROM setting WHERE key=?", [place])?;
            return Ok(true);
        }
        let Ok(next) = serde_json::from_value::<Preferences>(value.clone()) else {
            return Ok(false);
        };
        self.run(
            "INSERT INTO setting(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [place, serde_json::to_string(&next.checked())?],
        )?;
        Ok(true)
    }
}

// Copies of one book have one shared position. Always read and write the
// copy that the reader changed last, even in a full comparison.
const FILE_ORDER: &str =
    "coalesce(nullif(c.modified,0),c.visited*1000,0) DESC,c.visited DESC,f.missing,c.id";

// Never open a network share or resolve a foreign path against the
// application folder just because a backup named a book there.
fn local_path(path: &std::path::Path) -> bool {
    use std::path::{Component, Prefix};
    path.is_absolute()
        && path.components().all(|c| match c {
            Component::Prefix(prefix) => matches!(prefix.kind(), Prefix::Disk(_)),
            Component::ParentDir => false,
            _ => true,
        })
}

pub(crate) fn checked_rule(value: &Value) -> Option<sumiya_core::Rule> {
    let rule = serde_json::from_value(value.clone()).ok()?;
    sumiya_core::check_rule(&rule).ok()?;
    Some(rule)
}

fn preset_kind(name: &str) -> Option<ContentKind> {
    let code = name.parse::<i64>().ok()?;
    let preset = ContentKind::from_code(code);
    (preset.code() == code && code.to_string() == name).then_some(preset)
}

fn read_preset(preset: ContentKind, value: &Value) -> Option<Preferences> {
    let prefs = serde_json::from_value::<Preferences>(value.clone()).ok()?;
    Some(Preferences { preset, ..prefs }.checked())
}

/// Compare with what this version can read, keeping the original record for others.
pub(crate) fn same_setting(key: &str, here: &Value, before: &Value) -> Result<bool> {
    if let Some(name) = key.strip_prefix("preset ") {
        let Some(prefs) = preset_kind(name).and_then(|kind| read_preset(kind, before)) else {
            return Ok(false);
        };
        return Ok(serde_json::to_value(prefs)? == *here);
    }
    let saved = Settings::from_saved(&json!({ (key): before }));
    let document = serde_json::to_value(saved)?;
    if here.is_null() {
        return Ok(document.get(key) == serde_json::to_value(Settings::default())?.get(key));
    }
    Ok(document.get(key) == Some(here))
}

fn nonzero(n: i64) -> Value {
    if n == 0 { Value::Null } else { n.into() }
}
fn flag(set: bool) -> Value {
    if set { true.into() } else { Value::Null }
}
fn words(s: String) -> Value {
    if s.is_empty() { Value::Null } else { s.into() }
}
/// Short lists are read whole and picked from here.
fn chosen(rows: Vec<Row>, want: &Want<'_>) -> Vec<Row> {
    match want {
        Want::Keys(keys) => rows.into_iter().filter(|r| keys.contains(&r.key)).collect(),
        _ => rows,
    }
}
/// Leave only fields of the chosen sections.
pub(crate) fn within(kind: Kind, field: &str, sections: &BTreeSet<Section>) -> bool {
    field == INFO || sections.contains(&Section::of(kind, field))
}
/// Whether anything of a kind can belong to the chosen sections.
pub(crate) fn reads(kind: Kind, sections: &BTreeSet<Section>) -> bool {
    match kind {
        Kind::Manga => {
            ["", "cat:", "tag:", "track:"]
            .iter()
            .any(|f| sections.contains(&Section::of(kind, f)))
            // Neither chapters nor collections can be made without their titles.
            || sections.contains(&Section::Progress)
            || sections.contains(&Section::Collections)
        }
        _ => sections.contains(&Section::of(kind, "")),
    }
}
