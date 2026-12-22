//! The fields of a title: what the source says, and what the reader wrote over it.
use crate::{
    Library,
    row::{self, clip, people},
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use sumiya_core::{Alias, ContentKind, Event, Manga, MangaId, Publication, Result, ensure, text};
use sumiya_database::{Connection, params, types::Value};

pub(crate) const TITLE_CHARS: usize = 500;
const NAME_CHARS: usize = 500;
const TEXT_CHARS: usize = 20_000;
const GENRES: usize = 200;

macro_rules! fields {
    ($($name:ident($type:ty) = $column:literal),+ $(,)?) => {
        /// A fact about a title that the reader may correct.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum MangaField { $($name),+ }
        impl MangaField {
            pub const ALL: &'static [Self] = &[$(Self::$name),+];
            /// The name in the database, which is also the name of the column.
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$name => $column),+ }
            }
        }
        /// A field with its new value.
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum FieldEdit { $($name($type)),+ }
        impl FieldEdit {
            pub const fn field(&self) -> MangaField {
                match self { $(Self::$name(_) => MangaField::$name),+ }
            }
        }
    };
}
fields! {
    Title(String) = "title",
    Author(Option<String>) = "author",
    Artist(Option<String>) = "artist",
    Description(Option<String>) = "description",
    Genres(Vec<String>) = "genres",
    Publication(Publication) = "publication",
    Kind(ContentKind) = "kind",
    Language(Option<String>) = "language",
    Year(Option<i32>) = "year",
    Publisher(Option<String>) = "publisher",
}

impl FieldEdit {
    pub fn current(m: &Manga, field: MangaField) -> Self {
        match field {
            MangaField::Title => Self::Title(m.title.clone()),
            MangaField::Author => Self::Author(m.author.clone()),
            MangaField::Artist => Self::Artist(m.artist.clone()),
            MangaField::Description => Self::Description(m.description.clone()),
            MangaField::Genres => Self::Genres(m.genres.clone()),
            MangaField::Publication => Self::Publication(m.publication),
            MangaField::Kind => Self::Kind(m.kind),
            MangaField::Language => Self::Language(m.language.clone()),
            MangaField::Year => Self::Year(m.year),
            MangaField::Publisher => Self::Publisher(m.publisher.clone()),
        }
    }
    /// Trimmed and cut to a reasonable size: values come from sources and files.
    pub(crate) fn clean(self) -> Self {
        let text = |s: Option<String>, max| s.and_then(|s| clip(&s, max));
        match self {
            Self::Title(s) => Self::Title(clip(&s, TITLE_CHARS).unwrap_or_default()),
            Self::Author(s) => Self::Author(text(s, NAME_CHARS)),
            Self::Artist(s) => Self::Artist(text(s, NAME_CHARS)),
            Self::Description(s) => Self::Description(text(s, TEXT_CHARS)),
            Self::Genres(list) => {
                let mut out: Vec<String> = Vec::with_capacity(list.len().min(GENRES));
                for genre in list.iter().filter_map(|g| clip(g, 100)) {
                    if out.len() < GENRES && !out.iter().any(|g| g.eq_ignore_ascii_case(&genre)) {
                        out.push(genre);
                    }
                }
                Self::Genres(out)
            }
            Self::Language(s) => Self::Language(text(s, 35)),
            Self::Year(y) => Self::Year(y.filter(|y| (1000..=3000).contains(y))),
            Self::Publisher(s) => Self::Publisher(text(s, NAME_CHARS)),
            Self::Publication(_) | Self::Kind(_) => self,
        }
    }
    /// The source has nothing to say about this field.
    fn is_blank(&self) -> bool {
        match self {
            Self::Title(s) => s.is_empty(),
            Self::Author(s)
            | Self::Artist(s)
            | Self::Description(s)
            | Self::Language(s)
            | Self::Publisher(s) => s.is_none(),
            Self::Genres(list) => list.is_empty(),
            Self::Publication(p) => *p == Publication::Unknown,
            Self::Kind(k) => *k == ContentKind::Unknown,
            Self::Year(y) => y.is_none(),
        }
    }
    fn value(&self) -> Result<Value> {
        let text = |s: &Option<String>| s.clone().map_or(Value::Null, Value::Text);
        Ok(match self {
            Self::Title(s) => Value::Text(s.clone()),
            Self::Author(s)
            | Self::Artist(s)
            | Self::Description(s)
            | Self::Language(s)
            | Self::Publisher(s) => text(s),
            Self::Genres(list) => Value::Text(serde_json::to_string(list)?),
            Self::Publication(p) => Value::Integer(p.code()),
            Self::Kind(k) => Value::Integer(k.code()),
            Self::Year(y) => y.map_or(Value::Null, |y| Value::Integer(y.into())),
        })
    }
}

/// Write fields with one statement, together with everything derived from them.
pub(crate) fn write_fields(db: &Connection, id: MangaId, edits: &[FieldEdit]) -> Result<()> {
    if edits.is_empty() {
        return Ok(());
    }
    let mut set = Vec::with_capacity(edits.len() + 1);
    let mut values = Vec::with_capacity(edits.len() + 2);
    for edit in edits {
        set.push(format!("{}=?", edit.field().as_str()));
        values.push(edit.value()?);
        if let FieldEdit::Title(title) = edit {
            set.push("sort_key=?".to_owned());
            values.push(Value::Text(text::sort_key(title)));
        }
    }
    values.push(Value::Integer(id.0));
    db.prepare_cached(&format!("UPDATE manga SET {} WHERE id=?", set.join(",")))?
        .execute(sumiya_database::rusqlite::params_from_iter(values))?;
    for edit in edits {
        match edit {
            FieldEdit::Genres(list) => write_genres(db, id, list)?,
            FieldEdit::Author(names) => write_people(db, id, 0, names.as_deref())?,
            FieldEdit::Artist(names) => write_people(db, id, 1, names.as_deref())?,
            _ => {}
        }
    }
    Ok(())
}
pub(crate) fn write_genres(db: &Connection, id: MangaId, list: &[String]) -> Result<()> {
    row::execute(db, "DELETE FROM manga_genre WHERE manga=?", &[&id.0])?;
    for genre in list {
        row::execute(
            db,
            "INSERT OR IGNORE INTO manga_genre VALUES(?,?)",
            &[&id.0, genre],
        )?;
    }
    Ok(())
}
pub(crate) fn write_people(
    db: &Connection,
    id: MangaId,
    role: i64,
    names: Option<&str>,
) -> Result<()> {
    row::execute(
        db,
        "DELETE FROM manga_person WHERE manga=? AND role=?",
        &[&id.0, &role],
    )?;
    for name in people(names.unwrap_or_default()) {
        row::execute(
            db,
            "INSERT OR IGNORE INTO manga_person VALUES(?,?,?)",
            &[&id.0, &name, &role],
        )?;
    }
    Ok(())
}

fn overridden(db: &Connection, id: MangaId) -> Result<Vec<String>> {
    row::collect(
        db,
        "SELECT field FROM manga_override WHERE manga=?",
        [id.0],
        |r| r.get(0),
    )
}

/// Take over what a source says. Blank values never erase what is known, and fields the
/// reader wrote stay: the source's version waits beside them. Returns whether anything
/// visible changed.
pub(crate) fn accept(db: &Connection, now: &Manga, news: Vec<FieldEdit>) -> Result<bool> {
    let kept = overridden(db, now.id)?;
    let mut writes = Vec::new();
    for edit in news.into_iter().map(FieldEdit::clean) {
        let field = edit.field();
        if edit.is_blank() {
            continue;
        }
        if kept.iter().any(|f| f == field.as_str()) {
            row::execute(
                db,
                "UPDATE manga_override SET original=?3 WHERE manga=?1 AND field=?2 AND original!=?3",
                &[&now.id.0, &field.as_str(), &serde_json::to_string(&edit)?],
            )?;
        } else if edit != FieldEdit::current(now, field) {
            writes.push(edit);
        }
    }
    if writes.is_empty() {
        return Ok(false);
    }
    as_source(db, now.id, || write_fields(db, now.id, &writes))?;
    Ok(true)
}

/// Run a change that the reader did not make: it must not win over a real edit when two
/// computers are synchronised.
pub(crate) fn as_source(
    db: &Connection,
    id: MangaId,
    change: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let before: i64 = db
        .prepare_cached("SELECT modified FROM manga WHERE id=?")?
        .query_row([id.0], |r| r.get(0))?;
    change()?;
    row::execute(
        db,
        "UPDATE manga SET modified=? WHERE id=?",
        &[&before, &id.0],
    )?;
    Ok(())
}

impl Library {
    /// Correct some fields by hand. They keep the reader's value from now on.
    pub fn edit(&self, id: MangaId, edits: Vec<FieldEdit>) -> Result<()> {
        let edits: Vec<_> = edits.into_iter().map(FieldEdit::clean).collect();
        ensure!(
            !edits
                .iter()
                .any(|e| matches!(e, FieldEdit::Title(t) if t.is_empty())),
            Invalid,
            "a title cannot be empty"
        );
        self.write(|tx| {
            let now = row::load_manga(tx, id)?;
            for edit in &edits {
                let was = FieldEdit::current(&now, edit.field());
                row::execute(
                    tx,
                    "INSERT OR IGNORE INTO manga_override(manga,field,original) VALUES(?,?,?)",
                    &[&id.0, &edit.field().as_str(), &serde_json::to_string(&was)?],
                )?;
            }
            write_fields(tx, id, &edits)
        })?;
        self.changed(vec![id]);
        Ok(())
    }
    /// Go back to what the source says.
    pub fn reset(&self, id: MangaId, fields: &[MangaField]) -> Result<()> {
        self.write(|tx| {
            let mut back = Vec::new();
            for field in fields {
                let original: Option<String> = tx
                    .prepare_cached(
                        "DELETE FROM manga_override WHERE manga=? AND field=? RETURNING original",
                    )?
                    .query_map(params![id.0, field.as_str()], |r| r.get(0))?
                    .next()
                    .transpose()?;
                let original =
                    original.and_then(|raw| serde_json::from_str::<FieldEdit>(&raw).ok());
                back.extend(original.filter(|edit| edit.field() == *field));
            }
            write_fields(tx, id, &back)
        })?;
        self.changed(vec![id]);
        Ok(())
    }
    /// The fields the reader wrote.
    pub fn edited(&self, id: MangaId) -> Result<Vec<MangaField>> {
        let names = self.0.db.read(|db| overridden(db, id))?;
        Ok(MangaField::ALL
            .iter()
            .copied()
            .filter(|f| names.iter().any(|n| n == f.as_str()))
            .collect())
    }

    /// Replace the other names a title is known by.
    pub fn set_aliases(&self, id: MangaId, aliases: &[Alias]) -> Result<()> {
        self.write(|tx| {
            row::execute(tx, "DELETE FROM manga_alias WHERE manga=?", &[&id.0])?;
            add_aliases(tx, id, aliases)?;
            Ok(())
        })?;
        self.changed(vec![id]);
        Ok(())
    }
    /// Add names, leaving those already there. Returns how many were new.
    pub fn add_aliases(&self, id: MangaId, aliases: &[Alias]) -> Result<usize> {
        let added = self.write(|tx| add_aliases(tx, id, aliases))?;
        if added > 0 {
            self.changed(vec![id]);
        }
        Ok(added)
    }

    /// The other names of every title that has any.
    pub fn all_aliases(&self) -> Result<HashMap<MangaId, Vec<String>>> {
        self.read(|db| {
            let mut map: HashMap<MangaId, Vec<String>> = HashMap::new();
            let rows = row::collect(db, "SELECT manga,title FROM manga_alias", [], |r| {
                Ok((MangaId(r.get(0)?), r.get(1)?))
            })?;
            for (id, name) in rows {
                map.entry(id).or_default().push(name);
            }
            Ok(map)
        })
    }

    /// Say whether the picture of a title was chosen by the reader. The file itself is
    /// the caller's business; the new revision, part of its name, is returned.
    pub fn set_custom_cover(&self, id: MangaId, custom: bool) -> Result<i64> {
        let revision = self.write(|tx| {
            Ok(tx
                .prepare_cached(
                    "UPDATE manga SET custom_cover=?,cover_revision=cover_revision+1,tint=NULL WHERE id=?
                     RETURNING cover_revision",
                )?
                .query_row(params![custom, id.0], |r| r.get(0))?)
        })?;
        self.changed(vec![id]);
        Ok(revision)
    }
    pub fn has_custom_cover(&self, id: MangaId) -> Result<bool> {
        self.0.db.read(|db| {
            Ok(db
                .prepare_cached("SELECT custom_cover FROM manga WHERE id=?")?
                .query_row([id.0], |r| r.get(0))?)
        })
    }
    /// Note the average colour of a cover, unless the picture changed in the meantime.
    pub fn set_tint(&self, id: MangaId, revision: i64, rgb: u32) -> Result<()> {
        let done = self.write(|tx| {
            row::execute(
                tx,
                "UPDATE manga SET tint=?1 WHERE id=?2 AND cover_revision=?3 AND tint IS NOT ?1",
                &[&(rgb & 0xff_ffff), &id.0, &revision],
            )
        })?;
        if done > 0 {
            self.emit(Event::Manga(vec![id]));
        }
        Ok(())
    }
}

pub(crate) fn add_aliases(db: &Connection, id: MangaId, aliases: &[Alias]) -> Result<usize> {
    let title: String = db
        .prepare_cached("SELECT title FROM manga WHERE id=?")?
        .query_row([id.0], |r| r.get(0))?;
    let mut added = 0;
    for alias in aliases.iter().take(100) {
        if let Some(name) = clip(&alias.title, TITLE_CHARS)
            && name != title
        {
            added += row::execute(
                db,
                "INSERT INTO manga_alias(manga,title,language) VALUES(?,?,?) ON CONFLICT DO NOTHING",
                &[&id.0, &name, &alias.language],
            )?;
        }
    }
    Ok(added)
}
