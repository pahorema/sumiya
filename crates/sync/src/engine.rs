//! What every device agreed on, kept beside the tables, and the two steps that bring
//! both together: `capture` notices what the reader changed here, `absorb` takes over
//! what changed elsewhere.
//!
//! The rules, for the documentation and for the reader:
//! - every field stands alone: a rating changed here and a note written there both stay;
//! - of two changes to the same field the later one wins, wherever it was made. A change
//!   made after seeing another always counts as later, whatever the clocks say;
//! - a title removed from the library, a deleted category or a chapter put back to unread
//!   are changes like any other;
//! - reading sessions travel between devices, as do their removals.
use crate::{
    record::{Field, Fields, INFO, Kind, Record, Section, merge},
    tables::{
        Reading, Row, Scope, Tables, Values, Want, chapters_prefix, reads, same_setting, title_of,
        within,
    },
};
use serde_json::Value;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
};
use sumiya_core::{Result, Timestamp};
use sumiya_database::{Connection, OptionalExtension, Transaction, params, rusqlite};

/// Entries of the log the reader can look at.
const LOG: i64 = 500;

pub(crate) struct Engine<'a> {
    pub tx: &'a Transaction<'a>,
    pub device: &'a str,
    pub sections: &'a BTreeSet<Section>,
    /// Milliseconds.
    pub now: i64,
    /// Changes above this number have not left this computer yet.
    pub exported: i64,
    pub expired: OnceCell<Result<Option<i64>>>,
}
struct Kept {
    fields: Fields,
    serial: i64,
    here: bool,
}
/// What an exchange touched, for announcing it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Touched {
    pub kinds: BTreeSet<Kind>,
    pub records: u32,
    /// Descriptions alone may make a waiting chapter, page mark or collection usable.
    pub descriptions: bool,
}

fn kept(db: &Connection, kind: Kind, key: &str) -> Result<Option<Kept>> {
    let raw = db
        .prepare_cached("SELECT fields,serial,here FROM sync_record WHERE kind=? AND key=?")?
        .query_row([kind.as_str(), key], |r| {
            Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    raw.map(|(fields, serial, here)| {
        Ok(Kept {
            fields: serde_json::from_str(&fields)?,
            serial,
            here,
        })
    })
    .transpose()
}
fn save(db: &Connection, kind: Kind, key: &str, kept: &Kept) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO sync_record(kind,key,fields,serial,here) VALUES(?,?,?,?,?)
         ON CONFLICT(kind,key) DO UPDATE SET fields=excluded.fields,serial=excluded.serial,here=excluded.here",
    )?
    .execute(params![
        kind.as_str(),
        key,
        serde_json::to_string(&kept.fields)?,
        kept.serial,
        kept.here
    ])?;
    Ok(())
}
pub(crate) fn last_serial(db: &Connection) -> Result<i64> {
    Ok(db.query_row(
        "SELECT coalesce(max(serial),0) FROM sync_record WHERE serial>0",
        [],
        |r| r.get(0),
    )?)
}
fn moment(at: i64) -> i64 {
    at.max(1)
}
/// Lists of names exist as long as their name does.
fn dead(kind: Kind, fields: &Fields) -> bool {
    matches!(kind, Kind::Category | Kind::Tag | Kind::Collection)
        && fields.get("name").is_none_or(|f| f.value.is_null())
}

/// What the tables hold now, and what they no longer hold.
pub(crate) struct Look {
    pub rows: Vec<Row>,
    pub missing: Vec<String>,
}
/// Read one kind of thing. With `since`, only chapters and sessions touched after that
/// moment, and then nothing is said about those that are missing.
pub(crate) fn look(db: &Connection, kind: Kind, since: Option<i64>) -> Result<Look> {
    let mut tables = Tables::new(db, Scope::default());
    if let Some(t) = since
        && matches!(kind, Kind::Chapter | Kind::Session)
    {
        return Ok(Look {
            rows: tables.load(kind, &Want::Since(t))?,
            missing: Vec::new(),
        });
    }
    let rows = tables.load(kind, &Want::All)?;
    let present: HashSet<&str> = rows.iter().map(|r| r.key.as_str()).collect();
    let missing = db
        .prepare_cached("SELECT key FROM sync_record WHERE kind=? AND here")?
        .query_map([kind.as_str()], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?
        .into_iter()
        .filter(|k| !present.contains(k.as_str()))
        .collect();
    Ok(Look { rows, missing })
}

/// Records the tables do not hold.
pub(crate) fn waiting(db: &Connection, kind: Kind) -> Result<Vec<String>> {
    Ok(db
        .prepare_cached("SELECT key FROM sync_record WHERE kind=? AND NOT here")?
        .query_map([kind.as_str()], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

impl Engine<'_> {
    fn field(&self, value: Value, at: i64) -> Field {
        Field {
            value,
            at,
            by: self.device.to_owned(),
        }
    }

    /// Expiry is local. A chapter can still move without another visit, for
    /// example when the reader marks it as read.
    fn change(
        &self,
        kind: Kind,
        key: &str,
        name: &str,
        here: &Value,
        old: Option<&Field>,
    ) -> Result<Option<Value>> {
        let before = old.map_or(&Value::Null, |f| &f.value);
        if before == here
            || kind == Kind::Collection
                && name == "rule"
                && here.is_null()
                && !before.is_null()
                && crate::tables::checked_rule(before).is_none()
            || kind == Kind::Setting
                && name == "value"
                && !before.is_null()
                && same_setting(key, here, before)?
            || kind == Kind::Preference
                && name == "value"
                && serde_json::from_value::<sumiya_core::Preferences>(before.clone())
                    .is_ok_and(|prefs| serde_json::json!(prefs.checked()) == *here)
        {
            return Ok(None);
        }
        let mut next = here.clone();
        if kind == Kind::Chapter
            && name == "read"
            && here.get("visited").and_then(Value::as_i64).unwrap_or(0) == 0
            && let Some(visited) = before.get("visited").and_then(Value::as_i64)
            && visited != 0
        {
            let through = self
                .expired
                .get_or_init(|| {
                    Ok(self
                        .tx
                        .prepare_cached(
                            "SELECT json_extract(value,'$') FROM setting WHERE key='history:expired'",
                        )?
                        .query_row([], |r| r.get(0))
                        .optional()?)
                })
                .clone()?;
            if through.is_some_and(|t| visited <= t) {
                if next.is_null() {
                    next = serde_json::to_value(Reading::default())?;
                }
                next["visited"] = visited.into();
                if before == &next {
                    return Ok(None);
                }
            }
        }
        Ok(Some(next))
    }

    /// Fields of the record that differ from what the tables hold, stamped as changes
    /// made here.
    fn differences(&self, kind: Kind, row: &Row, fields: &mut Fields) -> Result<bool> {
        let mut changed = false;
        let names: BTreeSet<String> = row
            .fields
            .keys()
            .chain(fields.keys())
            .filter(|n| *n != INFO && within(kind, n, self.sections))
            .cloned()
            .collect();
        for name in names {
            let here = row.fields.get(&name).unwrap_or(&Value::Null);
            let old = fields.get(&name);
            let Some(here) = self.change(kind, &row.key, &name, here, old)? else {
                continue;
            };
            let written = if row.modified > 0 {
                row.modified
            } else {
                self.now
            };
            // Later than anything this computer has seen, even from a clock that runs
            // ahead of ours.
            let at = written.max(old.map_or(0, |f| f.at.saturating_add(1)));
            fields.insert(name, self.field(here, at));
            changed = true;
        }
        Ok(changed)
    }
    /// The first meeting of a row with a record that came from elsewhere: whatever is
    /// not the usual value competes with its own date.
    fn join(&self, kind: Kind, row: &Row, fields: &mut Fields) -> Result<bool> {
        let mut own = Fields::new();
        for (name, value) in &row.fields {
            if within(kind, name, self.sections)
                && let Some(next) = self.change(kind, &row.key, name, value, fields.get(name))?
            {
                own.insert(name.clone(), self.field(next, moment(row.since)));
            }
        }
        Ok(!merge(fields, &own).is_empty())
    }
    /// Values the tables should hold but do not.
    fn owed(&self, kind: Kind, row: &Row, fields: &Fields) -> Values {
        fields
            .iter()
            .filter(|(n, f)| {
                n.as_str() != INFO
                    && within(kind, n, self.sections)
                    && row.fields.get(*n).unwrap_or(&Value::Null) != &f.value
            })
            .map(|(n, f)| (n.clone(), f.value.clone()))
            .collect()
    }
    fn latest(fields: &Fields) -> i64 {
        fields
            .iter()
            .filter(|(n, _)| n.as_str() != INFO)
            .map(|(_, f)| f.at)
            .max()
            .unwrap_or(0)
    }

    /// Notice everything the reader changed since last time, all in one go. The service
    /// does the same steps in small groups, so that nobody waits long for the database.
    #[cfg(test)]
    pub fn capture(&self, since: Option<i64>) -> Result<u32> {
        let mut count = 0;
        for kind in Kind::ALL {
            if !reads(kind, self.sections) {
                continue;
            }
            let look = look(self.tx, kind, since)?;
            count += self.notice_all(kind, &look.rows)?;
            count += self.lost_all(kind, &look.missing)?;
        }
        Ok(count)
    }
    /// Compare rows with their records. Returns how many had changed.
    pub fn notice_all(&self, kind: Kind, rows: &[Row]) -> Result<u32> {
        let mut serial = last_serial(self.tx)?;
        let mut tables = Tables::new(self.tx, Scope::default());
        let mut count = 0;
        for row in rows {
            count += u32::from(self.notice(&mut tables, kind, row, &mut serial)?);
        }
        Ok(count)
    }
    pub fn lost_all(&self, kind: Kind, keys: &[String]) -> Result<u32> {
        let mut serial = last_serial(self.tx)?;
        let mut tables = Tables::new(self.tx, Scope::default());
        let mut count = 0;
        for key in keys {
            count += u32::from(self.lost(&mut tables, kind, key, &mut serial)?);
        }
        Ok(count)
    }
    fn notice(
        &self,
        tables: &mut Tables<'_>,
        kind: Kind,
        row: &Row,
        serial: &mut i64,
    ) -> Result<bool> {
        let mut record = match kept(self.tx, kind, &row.key)? {
            Some(record) => record,
            None => {
                // Inserting a page mark does not change chapter.modified, so
                // the incremental chapter pass may have missed its parent.
                if kind == Kind::Mark && title_of(kind, &row.key).is_some() {
                    let chapter = Self::chapter_of(&row.key)?;
                    if !self
                        .tx
                        .prepare_cached("SELECT 1 FROM sync_record WHERE kind='chapter' AND key=?")?
                        .exists([&chapter])?
                        && let Some(parent) = tables.find(Kind::Chapter, &chapter)?
                    {
                        self.notice(tables, Kind::Chapter, &parent, serial)?;
                    }
                }
                let mut fields = Fields::new();
                self.join(kind, row, &mut fields)?;
                if fields.is_empty() && kind != Kind::Manga {
                    // A marked page needs its chapter even after progress was reset.
                    if kind != Kind::Chapter
                        || row.info.is_none()
                        || !self
                            .tx
                            .prepare_cached(
                                "SELECT EXISTS(SELECT 1 FROM page_mark WHERE chapter=?)",
                            )?
                            .query_row([row.id], |r| r.get::<_, bool>(0))?
                    {
                        return Ok(false);
                    }
                }
                if let Some(info) = &row.info {
                    fields.insert(INFO.to_owned(), self.field(info.clone(), 1));
                }
                *serial += 1;
                let new = Kept {
                    fields,
                    serial: *serial,
                    here: true,
                };
                save(self.tx, kind, &row.key, &new)?;
                return Ok(true);
            }
        };
        let changed = if record.here {
            self.differences(kind, row, &mut record.fields)?
        } else {
            let changed = self.join(kind, row, &mut record.fields)?;
            let owed = self.owed(kind, row, &record.fields);
            // A collection can exist before all its titles do. Do not interpret
            // the missing items as local removals during the next capture.
            record.here = owed.is_empty()
                || tables.write(kind, &row.key, &owed, None, Self::latest(&record.fields))?;
            if !changed && record.here {
                save(self.tx, kind, &row.key, &record)?;
            }
            changed
        };
        if changed {
            *serial += 1;
            record.serial = *serial;
            save(self.tx, kind, &row.key, &record)?;
        }
        Ok(changed)
    }
    /// Something the tables used to hold is gone from the usual lists.
    fn lost(
        &self,
        tables: &mut Tables<'_>,
        kind: Kind,
        key: &str,
        serial: &mut i64,
    ) -> Result<bool> {
        if let Some(row) = tables.find(kind, key)? {
            // Still there, only with nothing special about it any more.
            return self.notice(tables, kind, &row, serial);
        }
        let Some(mut record) = kept(self.tx, kind, key)? else {
            return Ok(false);
        };
        let changed = self.missing(tables, kind, key, &mut record)?;
        if changed {
            *serial += 1;
            record.serial = *serial;
        }
        if changed || !record.here {
            save(self.tx, kind, key, &record)?;
        }
        Ok(changed)
    }
    fn missing(
        &self,
        tables: &mut Tables<'_>,
        kind: Kind,
        key: &str,
        record: &mut Kept,
    ) -> Result<bool> {
        if dead(kind, &record.fields) {
            return Ok(false);
        }
        if kind == Kind::Chapter
            || kind == Kind::Mark
                && tables
                    .find(Kind::Chapter, &Self::chapter_of(key)?)?
                    .is_none()
        {
            // The source dropped the chapter, or its title was cleared away. The reader
            // did not say anything about their progress.
            record.here = false;
            return Ok(false);
        }
        let buried: Option<i64> = self
            .tx
            .prepare_cached("SELECT at FROM tombstone WHERE kind=? AND key=? COLLATE NOCASE")?
            .query_row([kind.as_str(), key], |r| r.get(0))
            .optional()?;
        let empty = Row {
            key: key.to_owned(),
            modified: buried.unwrap_or(0),
            ..Row::default()
        };
        record.here = kind != Kind::Manga;
        self.differences(kind, &empty, &mut record.fields)
    }
    fn chapter_of(mark: &str) -> Result<String> {
        let mut parts: Vec<Value> = serde_json::from_str(mark)?;
        parts.truncate(parts.len().saturating_sub(2));
        Ok(Value::Array(parts).to_string())
    }

    /// Merge records from another device and bring the tables in line.
    pub fn absorb(&self, records: Vec<Record>, from: &str, touched: &mut Touched) -> Result<()> {
        let mut news: BTreeMap<Kind, Vec<(String, Vec<String>)>> = BTreeMap::new();
        let mut tables = Tables::new(self.tx, Scope::default());
        for record in records {
            if !reads(record.kind, self.sections) {
                continue;
            }
            let mut theirs = record.fields;
            theirs.retain(|n, _| within(record.kind, n, self.sections));
            let mine = kept(self.tx, record.kind, &record.key)?;
            let mut mine = mine.unwrap_or(Kept {
                fields: Fields::new(),
                serial: 0,
                here: false,
            });
            // A download can take minutes. Recheck a row that could be overwritten
            // under the same write transaction as the merge, before any cascades.
            let mut local = false;
            if mine.here
                && theirs.iter().any(|(name, field)| {
                    name != INFO
                        && mine
                            .fields
                            .get(name)
                            .is_none_or(|old| field.rank(old).is_gt())
                })
            {
                local = match tables.find_record(record.kind, &record.key, &mine.fields)? {
                    Some(row) => self.differences(record.kind, &row, &mut mine.fields)?,
                    None => self.missing(&mut tables, record.kind, &record.key, &mut mine)?,
                };
                if local {
                    mine.serial = last_serial(self.tx)? + 1;
                }
            }
            if mine.serial > self.exported {
                self.report(record.kind, &record.key, &mine.fields, &theirs, from)?;
            }
            let changed = merge(&mut mine.fields, &theirs);
            if local || !changed.is_empty() {
                save(self.tx, record.kind, &record.key, &mine)?;
            }
            if !changed.is_empty() {
                if matches!(record.kind, Kind::Manga | Kind::Chapter)
                    && changed.iter().any(|n| n == INFO)
                {
                    touched.descriptions = true;
                }
                news.entry(record.kind)
                    .or_default()
                    .push((record.key, changed));
            }
        }
        for kind in Kind::ALL {
            for (key, changed) in news.remove(&kind).unwrap_or_default() {
                if self.settle(&mut tables, kind, &key, Some(&changed))? {
                    touched.kinds.insert(kind);
                    touched.records += 1;
                }
            }
        }
        Ok(())
    }
    /// Make the tables hold what a record says. Returns whether anything was written.
    fn settle(
        &self,
        tables: &mut Tables<'_>,
        kind: Kind,
        key: &str,
        changed: Option<&[String]>,
    ) -> Result<bool> {
        let Some(mut record) = kept(self.tx, kind, key)? else {
            return Ok(false);
        };
        let row = tables.find_record(kind, key, &record.fields)?;
        let info = record.fields.get(INFO).map(|f| f.value.clone());
        let at = Self::latest(&record.fields);
        let (values, complete) = match &row {
            Some(row) if record.here => {
                let mut owed = self.owed(kind, row, &record.fields);
                // Only what came in: anything else that differs is a change made here
                // that has not been captured yet.
                owed.retain(|n, _| changed.is_none_or(|c| c.contains(n)));
                (owed, true)
            }
            Some(row) => {
                if self.join(kind, row, &mut record.fields)? {
                    record.serial = last_serial(self.tx)? + 1;
                }
                (self.owed(kind, row, &record.fields), true)
            }
            None => {
                let all: Values = record
                    .fields
                    .iter()
                    .filter(|(n, f)| {
                        n.as_str() != INFO && !f.value.is_null() && within(kind, n, self.sections)
                    })
                    .map(|(n, f)| (n.clone(), f.value.clone()))
                    .collect();
                if dead(kind, &record.fields) {
                    // Seeing the deletion counts even if the name never existed
                    // here. Reusing the name is a later edit, not an initial join.
                    if !record.here {
                        record.here = true;
                        save(self.tx, kind, key, &record)?;
                    }
                    return Ok(false);
                }
                if all.is_empty() {
                    return Ok(false);
                }
                if kind == Kind::Chapter
                    && let Some(title) = title_of(kind, key)
                {
                    self.need_title(tables, &title)?;
                }
                (all, false)
            }
        };
        if kind == Kind::Collection {
            for (name, value) in &values {
                if !value.is_null()
                    && let Some(title) = name.strip_prefix("item:")
                {
                    self.need_title(tables, title)?;
                }
            }
        }
        let mut written =
            !values.is_empty() && tables.write(kind, key, &values, info.as_ref(), at)?;
        if !written
            && kind == Kind::Mark
            && values.get("mark").is_some_and(|v| !v.is_null())
            && let Some(title) = title_of(kind, key)
        {
            // A chapter with only marked pages has a description but no
            // progress of its own to bring it here. Files still wait for disk.
            let chapter = Self::chapter_of(key)?;
            if let Some(parent) = kept(self.tx, Kind::Chapter, &chapter)?
                && let Some(description) = parent.fields.get(INFO)
            {
                self.need_title(tables, &title)?;
                if tables.write(
                    Kind::Chapter,
                    &chapter,
                    &Values::new(),
                    Some(&description.value),
                    0,
                )? {
                    self.settle(tables, Kind::Chapter, &chapter, None)?;
                    written = tables.write(kind, key, &values, None, at)?;
                }
            }
        }
        let here = complete && (written || values.is_empty()) || written;
        if here != record.here || row.is_some() {
            record.here = here;
            save(self.tx, kind, key, &record)?;
        }
        if written && row.is_none() && kind == Kind::Manga {
            self.adopt(tables, key)?;
        }
        Ok(written)
    }
    /// Chapters and collections need the title they speak of. One that was read without
    /// ever being added has no field that would bring it here by itself.
    fn need_title(&self, tables: &Tables<'_>, title: &str) -> Result<()> {
        if tables.manga_id(title)?.is_none()
            && let Some(record) = kept(self.tx, Kind::Manga, title)?
            && let Some(info) = record.fields.get(INFO)
            && tables.make_title(title, &info.value)?.is_some()
        {
            let record = Kept {
                here: true,
                ..record
            };
            save(self.tx, Kind::Manga, title, &record)?;
        }
        Ok(())
    }
    /// Chapters may have arrived before their title.
    fn adopt(&self, tables: &mut Tables<'_>, title: &str) -> Result<()> {
        let from = chapters_prefix(title);
        let waiting: Vec<String> = self
            .tx
            .prepare_cached(
                "SELECT key FROM sync_record WHERE kind='chapter' AND NOT here AND key>=?1 AND key<?1||char(1114111)",
            )?
            .query_map([&from], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for key in waiting {
            self.settle(tables, Kind::Chapter, &key, None)?;
        }
        Ok(())
    }
    /// Try again what had no place so far: marks whose chapter has appeared, books that
    /// were copied to this computer.
    pub fn retry(&self, kind: Kind, keys: &[String], touched: &mut Touched) -> Result<()> {
        let mut tables = Tables::new(self.tx, Scope::default());
        for key in keys {
            if self.settle(&mut tables, kind, key, None)? {
                touched.kinds.insert(kind);
                touched.records += 1;
            }
        }
        Ok(())
    }

    /// Write down changes made on both sides without knowing of each other.
    fn report(
        &self,
        kind: Kind,
        key: &str,
        mine: &Fields,
        theirs: &Fields,
        from: &str,
    ) -> Result<()> {
        for (name, there) in theirs {
            let Some(here) = mine.get(name).filter(|f| {
                name != INFO && f.by == self.device && f.value != there.value && there.by != f.by
            }) else {
                continue;
            };
            let mut one: Fields = [(name.clone(), here.clone())].into();
            let ours = merge(&mut one, &[(name.clone(), there.clone())].into()).is_empty();
            self.tx
                .prepare_cached(
                    "INSERT INTO sync_log(at,kind,label,field,device,ours,here,there) VALUES(?,?,?,?,?,?,?,?)",
                )?
                .execute(params![
                    self.now / 1000,
                    kind.as_str(),
                    self.label(kind, key)?,
                    name,
                    from,
                    ours,
                    here.value.to_string(),
                    there.value.to_string()
                ])?;
        }
        self.tx
            .prepare_cached("DELETE FROM sync_log WHERE id<=(SELECT max(id) FROM sync_log)-?")?
            .execute([LOG])?;
        Ok(())
    }
    /// What the reader calls a thing.
    fn label(&self, kind: Kind, key: &str) -> Result<String> {
        let title_name = |key: &str| -> Result<Option<String>> {
            let record = kept(self.tx, Kind::Manga, key)?;
            Ok(record
                .and_then(|r| Some(r.fields.get(INFO)?.value.get("title")?.as_str()?.to_owned())))
        };
        let Some(title) = title_of(kind, key) else {
            return Ok(key.to_owned());
        };
        let mut label = title_name(&title)?.unwrap_or_default();
        if kind == Kind::Chapter
            && let Some(record) = kept(self.tx, kind, key)?
            && let Some(name) = record
                .fields
                .get(INFO)
                .and_then(|f| f.value.get("title")?.as_str())
        {
            label = format!("{label} · {name}");
        }
        Ok(label)
    }

    /// Records of one kind changed here and not sent yet, or everything known, after a
    /// key and in order.
    pub fn outgoing(
        &self,
        kind: Kind,
        everything: bool,
        after: &str,
        limit: usize,
    ) -> Result<Vec<Record>> {
        let least = if everything { -1 } else { self.exported };
        let rows = self
            .tx
            .prepare_cached(
                "SELECT key,fields FROM sync_record WHERE serial>?1 AND kind=?2 AND key>?3 ORDER BY key LIMIT ?4",
            )?
            .query_map(params![least, kind.as_str(), after, limit as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(key, fields)| {
                let mut fields: Fields = serde_json::from_str(&fields)?;
                fields.retain(|n, _| within(kind, n, self.sections));
                Ok(Record { kind, key, fields })
            })
            .collect()
    }
}

/// One change that met another. Values are JSON, as the fields hold them.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct LogEntry {
    pub at: Timestamp,
    pub kind: String,
    /// Name of the title, chapter or category.
    pub label: String,
    pub field: String,
    /// Name of the other device.
    pub device: String,
    /// The change made on this computer was the later one.
    pub kept_here: bool,
    pub here: String,
    pub there: String,
}
pub(crate) fn log(db: &Connection) -> Result<Vec<LogEntry>> {
    let names: HashMap<String, String> = db
        .prepare("SELECT device,name FROM sync_device")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(db
        .prepare(
            "SELECT at,kind,label,field,device,ours,here,there FROM sync_log ORDER BY id DESC",
        )?
        .query_map([], |r| {
            let device: String = r.get(4)?;
            Ok(LogEntry {
                at: Timestamp(r.get(0)?),
                kind: r.get(1)?,
                label: r.get(2)?,
                field: r.get(3)?,
                device: names.get(&device).cloned().unwrap_or(device),
                kept_here: r.get(5)?,
                here: r.get(6)?,
                there: r.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{fill, number, profile, sql, state, text};
    use proptest::prelude::*;
    use sumiya_database::Database;

    struct Side {
        _dir: tempfile::TempDir,
        db: Database,
        name: String,
        /// How wrong the clock of this computer is, in milliseconds.
        skew: i64,
    }
    fn sections() -> BTreeSet<Section> {
        Section::ALL.into()
    }
    impl Side {
        fn new(name: &str, skew: i64) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = profile(dir.path());
            fill(&db);
            Self {
                _dir: dir,
                db,
                name: name.to_owned(),
                skew,
            }
        }
        fn with<T>(&self, exported: i64, f: impl FnOnce(&Engine<'_>) -> Result<T>) -> T {
            let all = sections();
            self.db
                .write(|tx| {
                    f(&Engine {
                        tx,
                        device: &self.name,
                        sections: &all,
                        now: Timestamp::now().0 * 1000 + self.skew,
                        exported,
                        expired: OnceCell::new(),
                    })
                })
                .unwrap()
        }
        fn everything(&self) -> Vec<Record> {
            self.with(0, |e| {
                let mut all = Vec::new();
                for kind in Kind::ALL {
                    all.extend(e.outgoing(kind, true, "", 100_000)?);
                }
                Ok(all)
            })
        }
        fn capture(&self) -> u32 {
            self.with(0, |e| e.capture(None))
        }
        /// Do something the reader could do, with this computer's idea of the time.
        fn act(&self, text: &str) {
            let before = Timestamp::now().0 * 1000 - 5000;
            sql(&self.db, text);
            sql(
                &self.db,
                &format!(
                    "UPDATE manga SET modified=modified+{0} WHERE modified>={before} AND modified<{before}+60000;
                     UPDATE chapter SET modified=modified+{0} WHERE modified>={before} AND modified<{before}+60000;",
                    self.skew
                ),
            );
        }
        fn give(&self, to: &Self) -> u32 {
            self.capture();
            to.capture();
            let all = self.everything();
            to.with(0, |e| {
                let mut touched = Touched::default();
                e.absorb(all, &self.name, &mut touched)?;
                for kind in Kind::ALL {
                    e.retry(kind, &waiting(e.tx, kind)?, &mut touched)?;
                }
                Ok(touched.records)
            })
        }
    }
    /// Pass everything around until nobody has news.
    fn settle(sides: &[Side]) {
        for round in 0.. {
            let mut news = 0;
            for a in sides {
                for b in sides {
                    if a.name != b.name {
                        news += a.give(b);
                    }
                }
            }
            news += sides.iter().map(Side::capture).sum::<u32>();
            if news == 0 {
                return;
            }
            assert!(round < 8, "never comes to rest");
        }
    }

    #[test]
    fn a_new_computer_gets_everything() {
        let a = Side::new("a", 0);
        a.act(
            "INSERT INTO category(name,position,flags) VALUES('Da leggere',2,64); INSERT INTO tag(name,color) VALUES('Bello',255);
             UPDATE manga SET favorite=1,added=1000,state=2,rating=80,notes='mie' WHERE url='/a';
             INSERT INTO membership SELECT id,'Da leggere' FROM manga WHERE url='/a';
             INSERT INTO manga_tag SELECT m.id,t.id FROM manga m,tag t WHERE url='/a';
             INSERT INTO excluded_scanlator SELECT id,'Gruppo X' FROM manga WHERE url='/a';
             INSERT INTO manga_alias SELECT id,'Altro','en' FROM manga WHERE url='/a';
             INSERT INTO tracking(manga,service,remote,title,synced) SELECT id,'anilist','77','T',5 FROM manga WHERE url='/a';
             INSERT INTO manga_override(manga,field,original) SELECT id,'author','{\"author\":\"Autore\"}' FROM manga WHERE url='/a';
             UPDATE manga SET author='Io' WHERE url='/a';
             UPDATE chapter SET progress=7,offset=0.25,visited=5000 WHERE url='1' AND manga=(SELECT id FROM manga WHERE url='/a');
             UPDATE chapter SET finished=1,bookmark=1,visited=6000 WHERE url='2' AND manga=(SELECT id FROM manga WHERE url='/b');
             INSERT INTO page_mark(chapter,page,kind,note,created) SELECT id,3,1,'qui',7000 FROM chapter WHERE url='1' LIMIT 1;
             INSERT INTO collection(name,description,rule) VALUES('Una','',NULL),('Due','d','{\"is\":{\"field\":\"collection\",\"op\":\"is\",\"value\":\"1\"}}');
             INSERT INTO collection_item SELECT 1,id,4 FROM manga WHERE url='/c';
             INSERT INTO session(manga,chapter,title,source,language,started,seconds,pages,completed)
                SELECT m.id,c.id,'Titolo 0',5,'it',4000,300,12,1 FROM manga m JOIN chapter c ON c.manga=m.id WHERE m.url='/a' AND c.url='1';",
        );
        let settings = sumiya_core::Settings {
            language: "it".into(),
            ..Default::default()
        };
        a.db.save_settings(&settings).unwrap();
        let strip = sumiya_core::Preferences {
            layout: sumiya_core::Mode::Strip,
            ..Default::default()
        };
        a.db.save_preferences(
            sumiya_core::PreferenceScope::Manga(sumiya_core::MangaId(1)),
            &strip,
        )
        .unwrap();
        // A computer without the source, where nothing was ever read.
        let dir = tempfile::tempdir().unwrap();
        let b = Side {
            db: Database::open(&dir.path().join("reader.sqlite")).unwrap(),
            _dir: dir,
            name: "b".into(),
            skew: 0,
        };
        let sides = [a, b];
        settle(&sides);
        let [a, b] = &sides;
        assert_eq!(state(&a.db), state(&b.db));
        // What makes a title, not only what the reader did to it.
        assert_eq!(
            text(
                &b.db,
                "SELECT package||' '||title||' '||author||' '||genres FROM manga WHERE url='/a'"
            ),
            "unbound/5 Titolo 0 Io [\"Azione\"]"
        );
        assert_eq!(
            text(&b.db, "SELECT original FROM manga_override"),
            "{\"author\":\"Autore\"}"
        );
        assert_eq!(
            number(&b.db, "SELECT count(*) FROM manga_person WHERE name='Io'"),
            1
        );
        assert_eq!(number(&b.db, "SELECT count(*) FROM manga_alias"), 1);
        assert_eq!(
            number(
                &b.db,
                "SELECT count(*) FROM manga_fts WHERE manga_fts MATCH 'alias:altro'"
            ),
            1,
            "found by its other title too"
        );
        assert_eq!(
            number(
                &b.db,
                "SELECT count(*) FROM manga WHERE url='/c' AND NOT favorite"
            ),
            1
        );
        assert_eq!(
            text(
                &b.db,
                "SELECT number||' '||volume||' '||pages FROM chapter WHERE url='2'"
            ),
            "2.5 1.0 20"
        );
        assert_eq!(
            number(
                &b.db,
                "SELECT count(*) FROM session WHERE manga IS NOT NULL AND chapter IS NOT NULL"
            ),
            1
        );
        assert_eq!(b.db.settings().unwrap().language, "it");
        assert_eq!(
            number(
                &b.db,
                "SELECT count(*) FROM setting s JOIN manga m ON s.key='book/'||m.id WHERE m.url='/a'"
            ),
            1
        );
        assert!(text(&b.db, "SELECT rule FROM collection WHERE name='Due'").contains("Una"));
        // The account of the other computer is no business of this one.
        assert_eq!(
            number(
                &b.db,
                "SELECT count(*) FROM tracking WHERE remote='77' AND synced IS NULL"
            ),
            1
        );
    }

    #[test]
    fn each_field_stands_alone_and_the_later_change_wins() {
        let sides = [Side::new("a", 0), Side::new("b", 0)];
        let [a, b] = &sides;
        a.act("UPDATE manga SET favorite=1,added=9,rating=50 WHERE url='/a';");
        settle(&sides);
        a.act("UPDATE manga SET rating=70 WHERE url='/a';");
        b.act("UPDATE manga SET notes='da b' WHERE url='/a'; UPDATE chapter SET bookmark=1 WHERE url='1' AND manga=1;");
        a.act("UPDATE chapter SET progress=4,visited=10 WHERE url='1' AND manga=1;");
        settle(&sides);
        for s in &sides {
            assert_eq!(number(&s.db, "SELECT rating FROM manga WHERE url='/a'"), 70);
            assert_eq!(
                text(&s.db, "SELECT notes FROM manga WHERE url='/a'"),
                "da b"
            );
            assert_eq!(
                number(&s.db, "SELECT progress*10+bookmark FROM chapter WHERE id=1"),
                41
            );
        }
        // Back to unread is a change like any other, and wins because it came later.
        b.act("UPDATE chapter SET progress=0,visited=NULL WHERE id=1;");
        settle(&sides);
        assert_eq!(number(&a.db, "SELECT progress FROM chapter WHERE id=1"), 0);
        // Removed there while renamed here: both are kept.
        sql(&b.db, "UPDATE manga SET listed=1 WHERE url='/a'");
        a.act("UPDATE manga SET favorite=0,added=NULL WHERE url='/a';");
        b.act("UPDATE manga SET state=5 WHERE url='/a';");
        settle(&sides);
        assert_eq!(
            number(&b.db, "SELECT favorite*10+state FROM manga WHERE url='/a'"),
            5
        );
        assert!(number(&b.db, "SELECT listed FROM manga WHERE url='/a'") > 1);
    }

    #[test]
    fn a_mark_on_an_unread_chapter_brings_the_chapter_too() {
        let [a, b] = [Side::new("a", 0), Side::new("b", 0)];
        sql(&b.db, "DELETE FROM chapter; DELETE FROM manga;");
        a.capture();
        a.act("INSERT INTO page_mark(chapter,page,note) VALUES(1,4,'here');");
        let since = Timestamp::now().0 * 1000 - 1000;
        a.with(0, |e| e.capture(Some(since)));
        let incoming = a.everything();
        b.with(0, |e| e.absorb(incoming, "a", &mut Touched::default()));
        assert_eq!(
            text(
                &b.db,
                "SELECT m.title||' / '||c.title||' / '||p.note
             FROM page_mark p JOIN chapter c ON c.id=p.chapter JOIN manga m ON m.id=c.manga
             WHERE p.page=4 AND NOT c.finished AND c.progress=0"
            ),
            "Titolo 0 / Primo / here"
        );
        assert_eq!(b.capture(), 0);
    }

    #[test]
    fn a_collection_waits_for_the_description_of_its_title() {
        let [a, b] = [Side::new("a", 0), Side::new("b", 0)];
        sql(&b.db, "DELETE FROM chapter; DELETE FROM manga;");
        a.act("INSERT INTO collection(name) VALUES('News'); INSERT INTO collection_item VALUES(1,1,7);");
        a.capture();
        let (lists, titles) = a
            .everything()
            .into_iter()
            .partition(|r| r.kind == Kind::Collection);
        b.with(0, |e| e.absorb(lists, "a", &mut Touched::default()));
        b.capture();
        b.capture();
        b.with(0, |e| {
            let mut touched = Touched::default();
            e.absorb(titles, "a", &mut touched)?;
            e.retry(
                Kind::Collection,
                &waiting(e.tx, Kind::Collection)?,
                &mut touched,
            )
        });
        assert_eq!(
            number(
                &b.db,
                "SELECT x.position FROM collection_item x
            JOIN manga m ON m.id=x.manga WHERE m.url='/a'"
            ),
            7
        );
    }

    #[test]
    fn reading_presets_travel_and_reset_independently() {
        use sumiya_core::{ContentKind, Preferences};

        let sides = [Side::new("a", 0), Side::new("b", 0)];
        let [a, b] = &sides;
        let preset = |kind, gap| Preferences {
            gap,
            ..Preferences::preset(kind)
        };
        let manga = preset(ContentKind::Manga, 12);
        let comic = preset(ContentKind::Comic, 18);
        let save = |side: &Side, p: &Preferences| {
            let map = BTreeMap::from([(p.preset.code(), p)]);
            side.db.set("presets", &map).unwrap();
        };
        let read = |side: &Side| {
            side.db
                .get::<BTreeMap<i64, Preferences>>("presets")
                .unwrap()
                .unwrap_or_default()
        };
        save(a, &manga);
        save(b, &comic);
        settle(&sides);
        assert_eq!(read(a)[&comic.preset.code()], comic);
        assert_eq!(read(b)[&manga.preset.code()], manga);
        save(a, &comic);
        a.give(b);
        assert_eq!(read(b), BTreeMap::from([(comic.preset.code(), comic)]));
        b.db.forget("presets").unwrap();
        b.give(a);
        assert!(read(a).is_empty());
    }

    #[test]
    fn unknown_settings_are_ignored_without_publishing_a_deletion() {
        use crate::restore::{Choice, RestoreReport, restore};

        let side = Side::new("here", 0);
        side.db.set("future 7", "local").unwrap();
        for kind in [Kind::Setting, Kind::Preference] {
            let record = Record {
                kind,
                key: "future 7".to_owned(),
                fields: [(
                    "value".to_owned(),
                    Field {
                        value: serde_json::json!({"gap": 8}),
                        at: 20,
                        by: "away".to_owned(),
                    },
                )]
                .into(),
            };
            side.with(0, |e| {
                let mut tables = Tables::new(
                    e.tx,
                    Scope {
                        files: true,
                        ..Scope::default()
                    },
                );
                let mut report = RestoreReport::default();
                restore(&mut tables, &record, &Choice::default(), e.now, &mut report)?;
                assert_eq!(report.others, 0);
                let mut touched = Touched::default();
                e.absorb(vec![record.clone()], "away", &mut touched)?;
                e.retry(kind, &waiting(e.tx, kind)?, &mut touched)?;
                e.capture(None)?;
                assert_eq!(e.outgoing(kind, true, "", 10)?, [record]);
                Ok(())
            });
        }
        assert_eq!(
            side.db.get::<String>("future 7").unwrap().as_deref(),
            Some("local")
        );
    }

    #[test]
    fn a_newer_rule_and_preferences_are_not_sent_back_stripped_of_unknown_fields() {
        let side = Side::new("here", 0);
        let mut future = serde_json::json!({"all":[]});
        for _ in 0..15 {
            future = serde_json::json!({"not":future});
        }
        let record = |kind, key: &str, values: Vec<(&str, Value)>| Record {
            kind,
            key: key.into(),
            fields: values
                .into_iter()
                .map(|(name, value)| {
                    (
                        name.into(),
                        Field {
                            value,
                            at: 10,
                            by: "away".into(),
                        },
                    )
                })
                .collect(),
        };
        let records = vec![
            record(
                Kind::Preference,
                "reader",
                vec![("value", serde_json::json!({"gap":8,"later":true}))],
            ),
            record(
                Kind::Collection,
                "one",
                vec![
                    ("name", "One".into()),
                    ("rule", serde_json::json!({"later":true})),
                ],
            ),
            record(
                Kind::Collection,
                "two",
                vec![("name", "Two".into()), ("rule", future)],
            ),
        ];
        side.with(0, |e| {
            e.absorb(records, "away", &mut Touched::default())?;
            assert_eq!(e.capture(None)?, 0);
            assert!(
                e.outgoing(Kind::Preference, true, "", 10)?[0].fields["value"].value["later"]
                    == true
            );
            assert!(
                e.outgoing(Kind::Collection, true, "", 10)?[0].fields["rule"].value["later"]
                    == true
            );
            Ok(())
        });
        assert_eq!(
            number(
                &side.db,
                "SELECT count(*) FROM collection WHERE rule IS NOT NULL"
            ),
            0
        );
        side.act(r#"UPDATE collection SET rule='{"all":[]}' WHERE name='One'"#);
        assert_eq!(side.capture(), 1);
        let edits = side.with(0, |e| e.outgoing(Kind::Collection, false, "", 10));
        assert_eq!(edits[0].fields["rule"].value, serde_json::json!({"all":[]}));
    }

    #[test]
    fn only_a_valid_session_is_accepted_from_elsewhere() {
        use crate::tables::SessionData;
        let side = Side::new("here", 0);
        let records = [
            (1, 0, -1),
            (2, 5_000_000_000, 1),
            (-100_000_000_000_000, 1, 2),
            (i64::MAX, 1, 1),
            (10, 4, 3),
            (10, 8, 2),
        ]
        .into_iter()
        .map(|(started, seconds, pages)| {
            let data = SessionData {
                started,
                seconds,
                pages,
                ..SessionData::default()
            };
            Record {
                kind: Kind::Session,
                key: data.key(),
                fields: [(
                    "session".into(),
                    Field {
                        value: serde_json::json!(data),
                        at: 1,
                        by: "away".into(),
                    },
                )]
                .into(),
            }
        })
        .collect::<Vec<_>>();
        side.with(0, |e| {
            for _ in 0..2 {
                e.absorb(records.clone(), "away", &mut Touched::default())?;
            }
            Ok(())
        });
        assert_eq!(number(&side.db, "SELECT count(*) FROM session"), 2);
        assert_eq!(number(&side.db, "SELECT sum(seconds) FROM session"), 12);
    }

    #[test]
    fn settings_from_another_version_are_only_sent_back_after_an_edit() {
        use serde_json::json;

        let side = Side::new("here", 0);
        let incoming = [
            ("ai", json!({"future_option": true})),
            ("shortcuts", json!({"page-next": ["n"]})),
            ("preset 1", json!({"gap": 200, "future_option": true})),
        ]
        .map(|(key, value)| Record {
            kind: Kind::Setting,
            key: key.to_owned(),
            fields: [(
                "value".to_owned(),
                Field {
                    value,
                    at: 10,
                    by: "away".to_owned(),
                },
            )]
            .into(),
        });
        side.with(0, |e| {
            e.absorb(incoming.into(), "away", &mut Touched::default())
        });
        let mut settings = side.db.settings().unwrap();
        assert_eq!(settings.shortcuts.0["reader-next"], ["N"]);
        let presets = side.db.get::<Value>("presets").unwrap().unwrap();
        assert_eq!(presets["1"]["gap"], 64);
        let pending = || {
            side.with(0, |e| {
                e.capture(None)?;
                e.outgoing(Kind::Setting, false, "", 10)
            })
        };
        assert!(pending().is_empty());
        settings.ai.from = "ko".into();
        side.db.save_settings(&settings).unwrap();
        let edits = pending();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].key, "ai");
        assert_eq!(edits[0].fields["value"].value["from"], "ko");
    }

    #[test]
    fn portable_settings_leave_disconnected_drives_alone() {
        let [a, b] = [Side::new("a", 0), Side::new("b", 0)];
        let folder = b._dir.path().join("disconnected");
        let mut local = b.db.settings().unwrap();
        local.downloads.folder = Some(folder.clone());
        local.cache.folder = Some(folder.clone());
        local.backup.folder = Some(folder);
        b.db.save_settings(&local).unwrap();
        a.db.save_settings(&sumiya_core::Settings {
            language: "it".into(),
            ..Default::default()
        })
        .unwrap();
        a.give(&b);
        let received = b.db.settings().unwrap();
        assert_eq!(received.language, "it");
        assert_eq!(received.downloads.folder, local.downloads.folder);
        assert_eq!(received.cache.folder, local.cache.folder);
        assert_eq!(received.backup.folder, local.backup.folder);
    }

    #[test]
    fn expiring_history_does_not_replace_unsent_reading_but_manual_clearing_travels() {
        use sumiya_core::{ChapterId, Paths};
        use sumiya_exec::{Exec, ExecConfig};
        use sumiya_library::Library;

        let [a, b] = [Side::new("a", 0), Side::new("b", 0)];
        let exec = Exec::new(ExecConfig {
            async_threads: 1,
            cpu_threads: 1,
            disk_threads: 1,
        })
        .unwrap();
        let library = Library::new(a.db.clone(), exec, Paths::single(a._dir.path()));
        let mut settings = a.db.settings().unwrap();
        settings.privacy.history_days = Some(7);
        a.db.save_settings(&settings).unwrap();
        sql(
            &a.db,
            "UPDATE chapter SET progress=3,visited=10,modified=100 WHERE id=1;
             UPDATE chapter SET visited=10,modified=100 WHERE id=2;",
        );
        a.give(&b);
        let sent = a.with(0, |e| last_serial(e.tx));
        let recent = Timestamp::now().0;
        sql(
            &b.db,
            &format!("UPDATE chapter SET progress=9,visited={recent},modified=200 WHERE id=1;"),
        );
        assert_eq!(library.prune_history().unwrap(), 2);
        settings.privacy.history_days = None;
        a.db.save_settings(&settings).unwrap();
        for since in [Some(1), None] {
            a.with(sent, |e| {
                e.capture(since)?;
                assert_eq!(last_serial(e.tx)?, sent);
                Ok(())
            });
        }
        a.give(&b);
        assert_eq!(number(&b.db, "SELECT progress FROM chapter WHERE id=1"), 9);
        assert_eq!(number(&b.db, "SELECT visited FROM chapter WHERE id=2"), 10);
        b.give(&a);
        assert_eq!(
            number(&a.db, "SELECT visited FROM chapter WHERE id=1"),
            recent
        );
        library.forget_visits(&[ChapterId(1)]).unwrap();
        a.give(&b);
        assert_eq!(
            number(&b.db, "SELECT visited IS NULL FROM chapter WHERE id=1"),
            1
        );
        assert_eq!(number(&b.db, "SELECT progress FROM chapter WHERE id=1"), 9);

        sql(
            &a.db,
            "UPDATE chapter SET finished=1,modified=300 WHERE id=2;",
        );
        a.give(&b);
        assert_eq!(number(&b.db, "SELECT finished FROM chapter WHERE id=2"), 1);
        assert_eq!(number(&b.db, "SELECT visited FROM chapter WHERE id=2"), 10);
        assert_eq!(
            number(&b.db, "SELECT modified FROM chapter WHERE id=2"),
            300
        );
    }

    #[test]
    fn edits_during_download_compete_before_the_merge() {
        let [a, b] = [Side::new("a", 0), Side::new("b", 0)];
        sql(&a.db, "UPDATE manga SET rating=10,modified=10 WHERE id=1;");
        a.give(&b);
        sql(
            &a.db,
            "UPDATE manga SET rating=20,notes='remote',modified=20 WHERE id=1;",
        );
        a.capture();
        let incoming = a.everything();
        b.capture();
        sql(&b.db, "UPDATE manga SET rating=30,modified=30 WHERE id=1;");
        b.with(0, |e| e.absorb(incoming, "a", &mut Touched::default()));
        assert_eq!(number(&b.db, "SELECT rating FROM manga WHERE id=1"), 30);
        assert_eq!(text(&b.db, "SELECT notes FROM manga WHERE id=1"), "remote");
        b.give(&a);
        assert_eq!(number(&a.db, "SELECT rating FROM manga WHERE id=1"), 30);
    }

    #[test]
    fn a_name_can_be_reused_after_receiving_only_its_deletion() {
        let [a, b] = [Side::new("a", 0), Side::new("b", 0)];
        a.act("INSERT INTO category(name) VALUES('News');");
        a.capture();
        a.act("DELETE FROM category;");
        a.give(&b);
        b.act("INSERT INTO category(name) VALUES('News');");
        b.give(&a);
        assert_eq!(text(&a.db, "SELECT name FROM category"), "News");
    }

    #[test]
    fn case_only_renames_converge_without_losing_membership() {
        let sides = [Side::new("a", 0), Side::new("b", 0)];
        let [a, b] = &sides;
        a.act(
            "INSERT INTO category(name) VALUES('Read');
               INSERT INTO membership VALUES(1,'Read');
               INSERT INTO tag(name) VALUES('Red');
               INSERT INTO manga_tag VALUES(1,1);
               INSERT INTO collection(name) VALUES('Now');
               INSERT INTO collection_item VALUES(1,1,1);",
        );
        a.give(b);
        b.act("UPDATE category SET name='READ'; UPDATE tag SET name='RED'; UPDATE collection SET name='NOW';");
        settle(&sides);
        assert_eq!(state(&a.db), state(&b.db));
        assert_eq!(
            text(
                &a.db,
                "SELECT category.name||tag.name||collection.name
            FROM membership JOIN category USING(name),manga_tag JOIN tag ON tag.id=manga_tag.tag,
            collection_item JOIN collection ON collection.id=collection_item.collection"
            ),
            "READREDNOW"
        );
    }

    #[test]
    fn a_wrong_clock_does_not_hold_changes_back() {
        // One computer lives a year ahead of the other.
        let sides = [Side::new("a", 31_536_000_000), Side::new("b", 0)];
        let [a, b] = &sides;
        a.act("UPDATE manga SET rating=10 WHERE url='/a';");
        settle(&sides);
        b.act("UPDATE manga SET rating=20 WHERE url='/a';");
        settle(&sides);
        assert_eq!(number(&a.db, "SELECT rating FROM manga WHERE url='/a'"), 20);
        assert_eq!(state(&a.db), state(&b.db));
    }

    #[test]
    fn deletions_travel_and_conflicts_are_written_down() {
        let sides = [Side::new("a", 0), Side::new("b", 0)];
        let [a, b] = &sides;
        a.act("INSERT INTO category(name) VALUES('X'); INSERT INTO membership VALUES(1,'X'); INSERT INTO page_mark(chapter,page) VALUES(1,2);");
        settle(&sides);
        assert_eq!(number(&b.db, "SELECT count(*) FROM membership"), 1);
        b.act("DELETE FROM category; DELETE FROM page_mark;");
        settle(&sides);
        assert_eq!(
            number(
                &a.db,
                "SELECT (SELECT count(*) FROM category)+(SELECT count(*) FROM membership)+(SELECT count(*) FROM page_mark)"
            ),
            0
        );
        // The same field on both sides, neither knowing of the other.
        a.act("UPDATE manga SET rating=30 WHERE url='/b';");
        b.act("UPDATE manga SET rating=60 WHERE url='/b';");
        settle(&sides);
        let seen: Vec<LogEntry> = sides
            .iter()
            .flat_map(|s| s.db.read(log).unwrap())
            .filter(|e| e.field == "rating")
            .collect();
        assert!(!seen.is_empty());
        assert_eq!(
            (seen[0].label.as_str(), seen[0].kind.as_str()),
            ("Titolo 1", "manga")
        );
        assert_eq!(
            number(&a.db, "SELECT rating FROM manga WHERE url='/b'"),
            number(&b.db, "SELECT rating FROM manga WHERE url='/b'")
        );
    }

    #[test]
    fn books_on_disk_are_recognised_by_content() {
        let sides = [Side::new("a", 0), Side::new("b", 0)];
        let [a, b] = &sides;
        for (side, path) in [(a, "C:/Users/qualcuno/libro.cbz"), (b, "D:/altro/nome.cbz")] {
            sql(&side.db, &format!(
                "INSERT INTO manga(id,package,source,url,title) VALUES(50,'local',0,'{path}','Libro');
                 INSERT INTO chapter(id,manga,url,title,position,offline,pages) VALUES(500,50,'{path}','Libro',0,1,30);
                 INSERT INTO local_file(path,chapter,size,modified,fingerprint) VALUES('{path}',500,1,1,'impronta');"
            ));
        }
        a.act("UPDATE chapter SET progress=12,visited=99 WHERE id=500; INSERT INTO page_mark(chapter,page,note) VALUES(500,4,'n');");
        a.capture();
        let sent = a.everything();
        let raw = serde_json::to_string(&sent).unwrap();
        assert!(
            raw.contains("impronta") && !raw.contains("qualcuno") && !raw.contains("libro.cbz")
        );
        settle(&sides);
        assert_eq!(
            number(&b.db, "SELECT progress FROM chapter WHERE id=500"),
            12
        );
        assert_eq!(
            number(&b.db, "SELECT count(*) FROM page_mark WHERE chapter=500"),
            1
        );
    }

    #[test]
    fn a_full_comparison_does_not_revert_to_an_older_copy_of_the_same_book() {
        let a = Side::new("a", 0);
        a.act(
            "INSERT INTO manga(id,package,source,url,title) VALUES(50,'local',0,'/books','Books');
            INSERT INTO chapter(id,manga,url,title,position,progress,modified) VALUES
            (500,50,'/one','One',0,4,10),(501,50,'/two','Two',1,12,20);
            INSERT INTO local_file(path,chapter,size,modified,fingerprint) VALUES
            ('/one',500,10,1,'same'),('/two',501,10,1,'same');",
        );
        a.with(0, |e| e.capture(Some(15)));
        assert_eq!(a.capture(), 0);
        let record = a
            .everything()
            .into_iter()
            .find(|r| r.kind == Kind::Chapter)
            .unwrap();
        assert_eq!(record.fields["read"].value["page"], 12);
    }

    #[test]
    fn a_partial_look_sees_recent_changes() {
        let a = Side::new("a", 0);
        a.capture();
        let since = Timestamp::now().0 * 1000 - 1000;
        a.act("UPDATE chapter SET finished=1,visited=9 WHERE id=2; INSERT INTO session(title,source,started,seconds,pages) VALUES('T',5,unixepoch(),60,3);");
        // The chapter, its title, the session.
        assert_eq!(a.with(0, |e| e.capture(Some(since))), 3);
        assert_eq!(a.with(0, |e| e.capture(Some(since))), 0);
        a.act("UPDATE chapter SET finished=0,visited=NULL WHERE id=2;");
        assert_eq!(a.with(0, |e| e.capture(Some(since))), 1);
        assert_eq!(a.capture(), 0);
    }

    const TITLES: [&str; 3] = ["/a", "/b", "/c"];
    fn action() -> impl Strategy<Value = String> {
        let title = proptest::sample::select(TITLES.to_vec());
        let of = |url: &str| format!("(SELECT id FROM manga WHERE url='{url}')");
        prop_oneof![
            (title.clone(), any::<bool>()).prop_map(|(u, f)| format!("UPDATE manga SET favorite={f},added=iif({f},77,NULL) WHERE url='{u}';")),
            (title.clone(), 0..6).prop_map(|(u, s)| format!("UPDATE manga SET state={s} WHERE url='{u}';")),
            (title.clone(), 0..4).prop_map(|(u, s)| format!("UPDATE manga SET rating=nullif({s}*10,0) WHERE url='{u}';")),
            (title.clone(), "[xy]?").prop_map(|(u, s)| format!("UPDATE manga SET notes='{s}' WHERE url='{u}';")),
            (title.clone(), 1..4, 0..21).prop_map(move |(u, c, p)| format!("UPDATE chapter SET progress={p},visited=iif({p}=0,NULL,1000+{p}),finished={p}=20 WHERE url='{c}' AND manga={};", of(u))),
            (title.clone(), 1..4, any::<bool>()).prop_map(move |(u, c, b)| format!("UPDATE chapter SET bookmark={b} WHERE url='{c}' AND manga={};", of(u))),
            "[XY]".prop_map(|n| format!("INSERT OR IGNORE INTO category(name) VALUES('{n}');")),
            "[XY]".prop_map(|n| format!("DELETE FROM category WHERE name='{n}';")),
            ("[XY]", 0..3).prop_map(|(n, p)| format!("UPDATE category SET position={p} WHERE name='{n}';")),
            (title.clone(), "[XY]").prop_map(|(u, n)| format!("INSERT OR IGNORE INTO membership SELECT m.id,c.name FROM manga m,category c WHERE m.url='{u}' AND c.name='{n}';")),
            (title.clone(), "[XY]").prop_map(move |(u, n)| format!("DELETE FROM membership WHERE name='{n}' AND manga={};", of(u))),
            "[TU]".prop_map(|n| format!("INSERT OR IGNORE INTO tag(name) VALUES('{n}');")),
            "[TU]".prop_map(|n| format!("DELETE FROM tag WHERE name='{n}';")),
            (title.clone(), "[TU]").prop_map(|(u, n)| format!("INSERT OR IGNORE INTO manga_tag SELECT m.id,t.id FROM manga m,tag t WHERE m.url='{u}' AND t.name='{n}';")),
            (title.clone(), 1..4, 0..3, "[no]?").prop_map(|(u, c, p, n)| format!("INSERT INTO page_mark(chapter,page,note,created) SELECT c.id,{p},'{n}',5 FROM chapter c JOIN manga m ON m.id=c.manga WHERE m.url='{u}' AND c.url='{c}' ON CONFLICT DO UPDATE SET note=excluded.note;")),
            (0..3).prop_map(|p| format!("DELETE FROM page_mark WHERE page={p};")),
            "[CD]".prop_map(|n| format!("INSERT OR IGNORE INTO collection(name) VALUES('{n}');")),
            "[CD]".prop_map(|n| format!("DELETE FROM collection WHERE name='{n}';")),
            (title.clone(), "[CD]", 0..3).prop_map(|(u, n, p)| format!("INSERT INTO collection_item SELECT c.id,m.id,{p} FROM collection c,manga m WHERE c.name='{n}' AND m.url='{u}' ON CONFLICT DO UPDATE SET position=excluded.position;")),
            (title, "[CD]").prop_map(move |(u, n)| format!("DELETE FROM collection_item WHERE manga={} AND collection=(SELECT id FROM collection WHERE name='{n}');", of(u))),
            (1..500).prop_map(|t| format!("INSERT INTO session(title,source,started,seconds,pages) VALUES('T',5,{t},60,3);")),
        ]
    }
    #[derive(Clone, Debug)]
    enum Step {
        Act(usize, String),
        Give(usize, usize),
    }
    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            4 => (0..3usize, action()).prop_map(|(n, a)| Step::Act(n, a)),
            1 => (0..3usize, 1..3usize).prop_map(|(a, b)| Step::Give(a, (a + b) % 3)),
        ]
    }
    proptest! {
        // Every case makes three databases. PROPTEST_CASES asks for a longer hunt.
        #![proptest_config(ProptestConfig::with_cases(std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(16)))]
        /// Whatever three computers do, and whoever meets whom in between, they agree in
        /// the end and stay in agreement.
        #[test]
        fn three_computers_converge(steps in proptest::collection::vec(step(), 1..30), skew in proptest::array::uniform3(-100_000..100_000i64)) {
            let sides = [Side::new("a", skew[0]), Side::new("b", skew[1]), Side::new("c", skew[2])];
            for step in steps {
                match step {
                    Step::Act(n, text) => sides[n].act(&text),
                    Step::Give(a, b) => { sides[a].give(&sides[b]); }
                }
            }
            settle(&sides);
            let first = state(&sides[0].db);
            prop_assert_eq!(&first, &state(&sides[1].db));
            prop_assert_eq!(&first, &state(&sides[2].db));
        }
    }
}
