//! Putting records from a backup into a profile that may already hold something.
use crate::{
    record::{Kind, Record, Section},
    tables::{Reading, Tables, Values, manga_key, reads, title_of, within},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
use sumiya_core::Result;

/// Who wins when the profile and the backup both have something to say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rule {
    /// The furthest reading and every bookmark of both. For the rest, what is here
    /// stays and the backup fills the gaps.
    #[default]
    Combine,
    /// What the backup says replaces what is here. Things it does not mention stay.
    Replace,
    /// Only add what is missing altogether.
    KeepHere,
}

/// What to restore and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub sections: BTreeSet<Section>,
    pub rule: Rule,
    /// Only these titles, by the key an inspection gives them. `None` means all.
    pub titles: Option<HashSet<String>>,
}
impl Default for Choice {
    fn default() -> Self {
        Self {
            sections: Section::ALL.into(),
            rule: Rule::Combine,
            titles: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct RestoreReport {
    pub titles_added: u32,
    pub titles_changed: u32,
    pub chapters: u32,
    pub sessions: u32,
    /// Other things written: categories, tags, collections, marks, settings.
    pub others: u32,
    /// Titles whose source is not installed. They open once it is.
    pub without_source: u32,
    /// New library folders waiting for the reader to enable them.
    pub folders: u32,
    pub covers: u32,
    pub saved_chapters: u32,
}

/// Write one record. `now` becomes the moment of the change, so that a restored value
/// counts as something the reader has just done.
pub(crate) fn restore(
    tables: &mut Tables<'_>,
    record: &Record,
    choice: &Choice,
    now: i64,
    report: &mut RestoreReport,
) -> Result<()> {
    if !reads(record.kind, &choice.sections) {
        return Ok(());
    }
    let info = record.fields.get(crate::record::INFO).map(|f| &f.value);
    if let Some(chosen) = &choice.titles {
        // A session's key identifies the visit, not the book. Unattributed
        // visits cannot be matched to any of the chosen titles.
        let title = if record.kind == Kind::Session {
            let Some([source, url, _]) = info.and_then(Value::as_array).map(Vec::as_slice) else {
                return Ok(());
            };
            let (Some(source), Some(url)) = (source.as_i64(), url.as_str()) else {
                return Ok(());
            };
            Some(manga_key(source, url))
        } else {
            title_of(record.kind, &record.key)
        };
        if title.is_some_and(|key| !chosen.contains(&key)) {
            return Ok(());
        }
    }
    let selected = |name: &str| {
        if record.kind == Kind::Collection
            && let Some(chosen) = &choice.titles
            && let Some(item) = name.strip_prefix("item:")
            && !chosen.contains(item)
        {
            return false;
        }
        name != crate::record::INFO && within(record.kind, name, &choice.sections)
    };
    let ours = tables.find_record(record.kind, &record.key, &record.fields)?;
    let mut theirs: Values = record
        .fields
        .iter()
        .filter(|(name, field)| !field.value.is_null() && selected(name))
        .map(|(name, field)| (name.clone(), field.value.clone()))
        .collect();
    if let Some(row) = &ours
        && choice.rule == Rule::Replace
    {
        // Native records omit default values. Mihon does not know all the
        // fields of a title, so only reset things it can actually describe.
        for name in row.fields.keys() {
            if selected(name)
                && !theirs.contains_key(name)
                && (tables.scope.files
                    || record.kind == Kind::Chapter
                    || record.kind == Kind::Manga
                        && (matches!(name.as_str(), "library" | "notes")
                            || name.starts_with("cat:")
                            || name.starts_with("hide:")))
            {
                theirs.insert(name.clone(), Value::Null);
            }
        }
    }
    let values: Values = match (&ours, choice.rule) {
        (None, _) => theirs,
        (Some(_), Rule::KeepHere) => return Ok(()),
        (Some(row), rule) => theirs
            .into_iter()
            .filter_map(|(name, there)| {
                let here = row.fields.get(&name);
                let next = match (here, rule) {
                    (None, _) | (_, Rule::Replace) => there,
                    (Some(here), _) if record.kind == Kind::Chapter && name == "read" => {
                        furthest(here, &there)
                    }
                    (Some(here), _) => here.clone(),
                };
                (here != Some(&next)).then_some((name, next))
            })
            .collect(),
    };
    let new = ours.is_none();
    if values.is_empty() && !new {
        return Ok(());
    }
    let done = if new && values.is_empty() {
        // A chapter never opened, or a title kept only for its chapters.
        match (record.kind, info) {
            (Kind::Manga, Some(info)) => tables.make_title(&record.key, info)?.is_some(),
            (Kind::Chapter, Some(_)) => tables.write(record.kind, &record.key, &values, info, 0)?,
            _ => false,
        }
    } else {
        tables.write(record.kind, &record.key, &values, info, now)?
    };
    if done {
        match record.kind {
            Kind::Manga if new => report.titles_added += 1,
            Kind::Manga => report.titles_changed += 1,
            Kind::Chapter => report.chapters += 1,
            Kind::Session => report.sessions += 1,
            _ => report.others += 1,
        }
    }
    Ok(())
}

/// Reading only ever moves forward.
pub(crate) fn furthest(a: &Value, b: &Value) -> Value {
    let read = |v: &Value| serde_json::from_value::<Reading>(v.clone()).unwrap_or_default();
    let (a, b) = (read(a), read(b));
    let ahead = if (b.page, b.offset) > (a.page, a.offset) {
        b
    } else {
        a
    };
    json!(Reading {
        finished: a.finished || b.finished,
        visited: a.visited.max(b.visited),
        ..ahead
    })
}
