//! A Japanese dictionary that works without a network: which word is under the pointer,
//! what it means and how it is read.
mod build;
mod deinflect;
mod segment;

pub use build::build;
pub use deinflect::{Change, Class};
pub use segment::Segment;

use deinflect::candidates;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use sumiya_core::{Context, ErrorKind, Result, text::is_kana};
use sumiya_database::{Connection, OptionalExtension, rusqlite::OpenFlags};

/// Longest word looked for, in characters.
const LONGEST: usize = 16;

fn no(value: &bool) -> bool {
    !value
}
/// A way to write or to read a word.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordForm {
    pub text: String,
    #[serde(default, skip_serializing_if = "no")]
    pub common: bool,
    #[serde(default, skip_serializing_if = "no")]
    pub rare: bool,
    /// A reading that belongs only to these spellings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordSense {
    /// Codes of the word list, such as `n`, `v5k`, `adj-i`.
    pub class: Vec<String>,
    /// Spellings or readings this meaning is limited to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
    /// Codes for register, field and dialect, such as `col`, `sl`, `hon`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub info: Vec<String>,
    /// In English.
    pub meanings: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spellings: Vec<WordForm>,
    pub readings: Vec<WordForm>,
    pub senses: Vec<WordSense>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kanji {
    pub strokes: u8,
    /// School year in which it is taught; 8 for the rest of the common ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jlpt: Option<u8>,
    /// Place among the most used characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency: Option<u32>,
    pub on: Vec<String>,
    pub kun: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    pub meanings: Vec<String>,
}
/// A word of the dictionary found in a sentence.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    /// The part of the sentence it covers, in characters.
    pub from: usize,
    pub length: usize,
    pub word: Word,
    /// How the sentence changed it, the last change first.
    pub changes: Vec<Change>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lookup {
    /// Longest and most likely first.
    pub words: Vec<Match>,
    /// The characters of the first word.
    pub kanji: Vec<(char, Kanji)>,
}

/// An entry of the index.
#[derive(Clone, Copy, Debug)]
struct Hit {
    word: i64,
    class: Class,
    /// Lower is more usual. See the builder for its parts.
    rank: u16,
}
struct Shared {
    db: Mutex<Connection>,
}
/// Cheap to clone. Every method blocks for a moment on the disk.
#[derive(Clone)]
pub struct Dictionary(Arc<Shared>);

/// Names of the parts as installed.
const WORDS: &str = "jmdict.zip";
const CHARACTERS: &str = "kanjidic.zip";
const FILE: &str = "japanese.sqlite";

impl Dictionary {
    /// Open the dictionary of an installed part. The first time it is made from the
    /// lists, which takes some seconds.
    pub fn open(folder: &Path, ctl: &sumiya_core::Ctl) -> Result<Self> {
        let file = folder.join(FILE);
        if let Ok(ready) = Self::file(&file) {
            return Ok(ready);
        }
        build(&folder.join(WORDS), &folder.join(CHARACTERS), &file, ctl)?;
        Self::file(&file)
    }
    pub fn file(file: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(
            file,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.pragma_update(None, "mmap_size", 1_i64 << 28)?;
        db.set_prepared_statement_cache_capacity(8);
        let format: String =
            db.query_row("SELECT value FROM meta WHERE key='format'", [], |r| {
                r.get(0)
            })?;
        sumiya_core::ensure!(
            format == build::FORMAT,
            Unsupported,
            "dictionary of format {format}"
        );
        Ok(Self(Arc::new(Shared { db: Mutex::new(db) })))
    }
    fn db(&self) -> MutexGuard<'_, Connection> {
        self.0.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hits(db: &Connection, text: &str) -> Result<Vec<Hit>> {
        let mut query = db.prepare_cached(
            "SELECT word,class,rank FROM form WHERE text=? ORDER BY rank LIMIT 24",
        )?;
        let rows = query.query_map([text], |r| {
            Ok(Hit {
                word: r.get(0)?,
                class: Class(r.get(1)?),
                rank: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
    fn word(db: &Connection, id: i64) -> Result<Word> {
        let raw: String = db
            .prepare_cached("SELECT data FROM word WHERE id=?")?
            .query_row([id], |r| r.get(0))
            .optional()?
            .or_kind(ErrorKind::Corrupt, "a word without its entry")?;
        Ok(serde_json::from_str(&raw)?)
    }
    /// Entries for a piece of a sentence, with the changes that lead to them.
    fn entries(
        db: &Connection,
        piece: &str,
        known: &mut HashMap<String, Vec<Hit>>,
    ) -> Result<Vec<(Hit, Vec<Change>)>> {
        let mut out = Vec::new();
        for candidate in candidates(piece) {
            for text in spellings(&candidate.base) {
                let hits = match known.entry(text) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        let hits = Self::hits(db, e.key())?;
                        e.insert(hits)
                    }
                };
                for &hit in hits.iter() {
                    let fits = candidate.class.is_none_or(|c| c.meets(hit.class));
                    if fits && !out.iter().any(|(h, _): &(Hit, _)| h.word == hit.word) {
                        out.push((hit, candidate.changes.clone()));
                    }
                }
            }
        }
        Ok(out)
    }

    /// The words at a character of a sentence, counted from zero. The whole word is found
    /// even when the character is in the middle of it.
    pub fn look_up(&self, sentence: &str, at: usize) -> Result<Lookup> {
        let letters: Vec<char> = sentence.chars().collect();
        if at >= letters.len() {
            return Ok(Lookup::default());
        }
        let db = self.db();
        let mut known = HashMap::new();
        let segments = Self::cut(&db, &letters, &mut known)?;
        let words = Self::at(&db, &letters, &segments, at, &mut known, 12)?;
        let covered = words
            .first()
            .map_or(at..at + 1, |w| w.from..w.from + w.length);
        let mut kanji = Vec::new();
        for c in &letters[covered] {
            if sumiya_core::text::is_cjk(*c)
                && !kanji.iter().any(|(k, _)| k == c)
                && let Some(found) = Self::character(&db, *c)?
            {
                kanji.push((*c, found));
            }
        }
        Ok(Lookup { words, kanji })
    }
    /// Walk a balloon with the same choices as successive pointer lookups.
    pub fn words(&self, sentence: &str, limit: usize) -> Result<Vec<Match>> {
        let letters: Vec<_> = sentence.chars().collect();
        let db = self.db();
        let mut known = HashMap::new();
        let segments = Self::cut(&db, &letters, &mut known)?;
        let mut words = Vec::new();
        let mut at = 0;
        while at < letters.len() && words.len() < limit {
            if let Some(word) = Self::at(&db, &letters, &segments, at, &mut known, 1)?.pop() {
                at = word.from + word.length;
                words.push(word);
            } else {
                at += 1;
            }
        }
        Ok(words)
    }
    fn at(
        db: &Connection,
        letters: &[char],
        segments: &[Segment],
        at: usize,
        known: &mut HashMap<String, Vec<Hit>>,
        limit: usize,
    ) -> Result<Vec<Match>> {
        let i = segments.partition_point(|s| s.from + s.length <= at);
        let start = segments.get(i).map_or(at, |s| s.from);
        let mut words = Vec::new();
        let mut seen = Vec::new();
        // From the start of the word, then from the pointer itself.
        for from in [start, at] {
            let most = LONGEST.min(letters.len() - from);
            for length in (1..=most).rev().filter(|l| from + l > at) {
                let piece: String = letters[from..from + length].iter().collect();
                let mut found = Self::entries(db, &piece, known)?;
                found.sort_by_key(|(hit, changes)| (hit.rank, changes.len()));
                for (hit, changes) in found {
                    if !seen.contains(&hit.word) {
                        seen.push(hit.word);
                        words.push(Match {
                            from,
                            length,
                            word: Self::word(db, hit.word)?,
                            changes,
                        });
                        if words.len() == limit {
                            return Ok(words);
                        }
                    }
                }
            }
            if from == at {
                break;
            }
        }
        Ok(words)
    }
    fn character(db: &Connection, c: char) -> Result<Option<Kanji>> {
        let raw: Option<String> = db
            .prepare_cached("SELECT data FROM kanji WHERE literal=?")?
            .query_row([c.to_string()], |r| r.get(0))
            .optional()?;
        Ok(raw.map(|r| serde_json::from_str(&r)).transpose()?)
    }
    pub fn kanji(&self, c: char) -> Result<Option<Kanji>> {
        Self::character(&self.db(), c)
    }
    /// Words written or read as typed, for a search field.
    pub fn search(&self, typed: &str, limit: usize) -> Result<Vec<Word>> {
        let typed: String = typed.trim().chars().take(LONGEST * 2).collect();
        let db = self.db();
        let mut ids: Vec<i64> = Vec::new();
        let found = Self::entries(&db, &typed, &mut HashMap::new())?;
        ids.extend(found.into_iter().map(|f| f.0.word));
        let mut query = db.prepare_cached("SELECT DISTINCT word FROM form WHERE text>?1 AND text<?1||char(0x10FFFF) ORDER BY rank LIMIT ?2")?;
        if !typed.is_empty() {
            for id in query.query_map((&typed, limit as i64 * 2), |r| r.get::<_, i64>(0))? {
                let id = id?;
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        ids.into_iter()
            .take(limit)
            .map(|id| Self::word(&db, id))
            .collect()
    }
}

/// The word itself, and with katakana read as hiragana when it is written in kana only.
fn spellings(base: &str) -> Vec<String> {
    let mut out = vec![base.to_owned()];
    if base.chars().any(|c| matches!(c, 'ァ'..='ヶ')) && base.chars().all(is_kana) {
        out.push(hiragana(base));
    }
    out
}
fn hiragana(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}
