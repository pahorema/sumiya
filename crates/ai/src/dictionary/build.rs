//! Makes the dictionary file from the published lists of words and characters. The same
//! lists always give the same dictionary.
use super::{Kanji, Word, WordForm, WordSense};
use serde::{
    Deserialize, Deserializer, de::DeserializeSeed, de::IgnoredAny, de::MapAccess, de::SeqAccess,
    de::Visitor,
};
use std::{fmt, fs::File, io::BufReader, path::Path};
use sumiya_core::{Context, Ctl, Error, ErrorKind, Result, ensure};
use sumiya_database::{Connection, params};

/// Changes when the file is made differently.
pub const FORMAT: &str = "5";
/// Old spellings of a greeting that today are a noun and a particle.
const MISTAKEN: &[&str] = &["今日は", "今晩は"];
/// Spellings shared by several everyday words, with the one meant most often.
const USUAL: &[(&str, &str)] = &[
    ("今日", "きょう"),
    ("明日", "あした"),
    ("昨日", "きのう"),
    ("人", "ひと"),
    ("一人", "ひとり"),
    ("二人", "ふたり"),
    ("私", "わたし"),
    ("日", "ひ"),
    ("家", "いえ"),
    ("方", "ほう"),
    ("後", "あと"),
    ("上", "うえ"),
    ("下", "した"),
    ("前", "まえ"),
    ("中", "なか"),
    ("外", "そと"),
    ("間", "あいだ"),
    ("時", "とき"),
    ("所", "ところ"),
    ("物", "もの"),
    ("他", "ほか"),
    ("何", "なに"),
    ("空", "そら"),
    ("風", "かぜ"),
    ("金", "かね"),
    ("大人", "おとな"),
    ("角", "かど"),
    ("一日", "いちにち"),
    ("今", "いま"),
    ("夜", "よる"),
    ("朝", "あさ"),
    ("力", "ちから"),
    ("血", "ち"),
    ("命", "いのち"),
];
/// Larger than any list so far, unpacked.
const LIMIT: u64 = 1 << 30;

#[derive(Deserialize)]
struct RawWord {
    id: String,
    kanji: Vec<RawForm>,
    kana: Vec<RawForm>,
    sense: Vec<RawSense>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawForm {
    common: bool,
    text: String,
    tags: Vec<String>,
    #[serde(default)]
    applies_to_kanji: Vec<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSense {
    part_of_speech: Vec<String>,
    applies_to_kanji: Vec<String>,
    applies_to_kana: Vec<String>,
    field: Vec<String>,
    dialect: Vec<String>,
    misc: Vec<String>,
    info: Vec<String>,
    gloss: Vec<RawText>,
}
#[derive(Deserialize)]
struct RawText {
    text: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawKanji {
    literal: String,
    misc: RawMisc,
    reading_meaning: Option<RawReadings>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMisc {
    grade: Option<u8>,
    stroke_counts: Vec<u8>,
    frequency: Option<u32>,
    jlpt_level: Option<u8>,
}
#[derive(Deserialize)]
struct RawReadings {
    groups: Vec<RawGroup>,
    nanori: Vec<String>,
}
#[derive(Deserialize)]
struct RawGroup {
    readings: Vec<RawReading>,
    meanings: Vec<RawMeaning>,
}
#[derive(Deserialize)]
struct RawReading {
    #[serde(rename = "type")]
    kind: String,
    value: String,
}
#[derive(Deserialize)]
struct RawMeaning {
    lang: String,
    value: String,
}

/// Hands over the items of one list of a large object one by one.
struct Items<'a, T> {
    key: &'a str,
    take: &'a mut dyn FnMut(T) -> Result<()>,
    failed: &'a mut Option<Error>,
}
impl<'de, T: Deserialize<'de>> DeserializeSeed<'de> for Items<'_, T> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_map(self)
    }
}
impl<'de, T: Deserialize<'de>> Visitor<'de> for Items<'_, T> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "an object with {}", self.key)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            if key == self.key {
                map.next_value_seed(List(Items {
                    key: self.key,
                    take: self.take,
                    failed: self.failed,
                }))?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}
struct List<'a, T>(Items<'a, T>);
impl<'de, T: Deserialize<'de>> DeserializeSeed<'de> for List<'_, T> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_seq(self)
    }
}
impl<'de, T: Deserialize<'de>> Visitor<'de> for List<'_, T> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(item) = seq.next_element::<T>()? {
            if let Err(e) = (self.0.take)(item) {
                *self.0.failed = Some(e);
                return Err(serde::de::Error::custom("stopped"));
            }
        }
        Ok(())
    }
}
fn each<T: for<'de> Deserialize<'de>>(
    file: &Path,
    key: &str,
    take: &mut dyn FnMut(T) -> Result<()>,
) -> Result<()> {
    let damaged = |e: zip::result::ZipError| {
        Error::from_cause(ErrorKind::Corrupt, e).context(file.display().to_string())
    };
    let mut archive = zip::ZipArchive::new(BufReader::new(File::open(file)?)).map_err(damaged)?;
    ensure!(
        archive.len() == 1,
        Corrupt,
        "{} holds {} files",
        file.display(),
        archive.len()
    );
    let member = archive.by_index(0).map_err(damaged)?;
    ensure!(
        member.size() <= LIMIT,
        Unsupported,
        "a list of {} bytes",
        member.size()
    );
    let mut failed = None;
    let mut json = serde_json::Deserializer::from_reader(BufReader::with_capacity(
        1 << 18,
        std::io::Read::take(member, LIMIT),
    ));
    let read = Items {
        key,
        take,
        failed: &mut failed,
    }
    .deserialize(&mut json);
    match (failed, read) {
        (Some(e), _) => Err(e),
        (None, read) => Ok(read?),
    }
}

fn word(raw: RawWord) -> Option<(i64, Word)> {
    let form = |f: &RawForm| WordForm {
        text: f.text.clone(),
        common: f.common,
        // Search-only spellings are found but not shown as the way to write the word.
        rare: f.tags.iter().any(|t| {
            matches!(
                t.as_str(),
                "rK" | "sK" | "oK" | "iK" | "rk" | "sk" | "ok" | "ik"
            )
        }),
        only: if f.applies_to_kanji.iter().any(|k| k == "*") {
            Vec::new()
        } else {
            f.applies_to_kanji.clone()
        },
    };
    let limits = |list: &[String]| {
        if list.iter().any(|k| k == "*") {
            Vec::new()
        } else {
            list.to_vec()
        }
    };
    let senses = raw
        .sense
        .into_iter()
        .filter(|s| !s.gloss.is_empty())
        .map(|s| WordSense {
            class: s.part_of_speech,
            only: limits(&s.applies_to_kanji)
                .into_iter()
                .chain(limits(&s.applies_to_kana))
                .collect(),
            notes: s.misc.into_iter().chain(s.field).chain(s.dialect).collect(),
            info: s.info,
            meanings: s.gloss.into_iter().map(|g| g.text).collect(),
        })
        .collect::<Vec<_>>();
    let word = Word {
        spellings: raw.kanji.iter().map(form).collect(),
        readings: raw.kana.iter().map(form).collect(),
        senses,
    };
    (!word.senses.is_empty() && !word.readings.is_empty()).then_some((raw.id.parse().ok()?, word))
}
fn kanji(raw: RawKanji) -> (String, Kanji) {
    let mut out = Kanji {
        strokes: raw.misc.stroke_counts.first().copied().unwrap_or_default(),
        grade: raw.misc.grade,
        jlpt: raw.misc.jlpt_level,
        frequency: raw.misc.frequency,
        ..Kanji::default()
    };
    if let Some(all) = raw.reading_meaning {
        out.names = all.nanori;
        for group in all.groups {
            for r in group.readings {
                match r.kind.as_str() {
                    "ja_on" => out.on.push(r.value),
                    "ja_kun" => out.kun.push(r.value),
                    _ => {}
                }
            }
            out.meanings.extend(
                group
                    .meanings
                    .into_iter()
                    .filter(|m| m.lang == "en")
                    .map(|m| m.value),
            );
        }
    }
    (raw.literal, out)
}

/// Write the dictionary to `to`, which appears complete or not at all.
pub fn build(words: &Path, characters: &Path, to: &Path, ctl: &Ctl) -> Result<()> {
    let part = to.with_extension("part");
    if part.exists() {
        std::fs::remove_file(&part)?;
    }
    let mut db = Connection::open(&part)?;
    db.execute_batch(
        "PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA page_size=4096;
         CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
         CREATE TABLE word(id INTEGER PRIMARY KEY, data TEXT NOT NULL);
         CREATE TABLE form(text TEXT NOT NULL, word INTEGER NOT NULL, class INTEGER NOT NULL, rank INTEGER NOT NULL,
             PRIMARY KEY(text,word)) WITHOUT ROWID;
         CREATE TABLE kanji(literal TEXT PRIMARY KEY, data TEXT NOT NULL) WITHOUT ROWID;",
    )?;
    let tx = db.transaction()?;
    {
        let mut add = tx.prepare("INSERT INTO word(id,data) VALUES(?,?)")?;
        let mut index =
            tx.prepare("INSERT OR IGNORE INTO form(text,word,class,rank) VALUES(?,?,?,?)")?;
        let mut count = 0;
        each::<RawWord>(words, "words", &mut |raw| {
            count += 1;
            if count % 4096 == 0 {
                ctl.check()?;
            }
            let Some((id, word)) = word(raw) else {
                return Ok(());
            };
            let class = super::deinflect::class_of(
                word.senses
                    .iter()
                    .flat_map(|s| s.class.iter().map(String::as_str)),
            );
            let kana = word
                .senses
                .iter()
                .any(|s| s.notes.iter().any(|n| n == "uk"))
                || word.spellings.is_empty();
            // Something that only stands before or after other words is less often meant.
            let part =
                |c: &String| matches!(c.as_str(), "pref" | "suf" | "n-pref" | "n-suf" | "ctr");
            let bound = word.senses.iter().all(|s| s.class.iter().any(part));
            // Between equals, the word with more meanings is the more usual one.
            let reads = |r: &str| word.readings.first().is_some_and(|f| f.text == r);
            let usual = USUAL
                .iter()
                .any(|(s, r)| reads(r) && word.spellings.iter().any(|f| f.text == *s));
            let senses = word
                .senses
                .iter()
                .map(|s| 1 + s.meanings.len())
                .sum::<usize>()
                .min(62) as i64;
            let weight = if usual { 63 } else { senses };
            for (form, spelled) in word
                .spellings
                .iter()
                .map(|f| (f, true))
                .chain(word.readings.iter().map(|f| (f, false)))
            {
                if MISTAKEN.contains(&form.text.as_str()) {
                    continue;
                }
                // 0 is a usual way to write a usual word, 7 the opposite.
                let rank = i64::from(!form.common || bound)
                    | i64::from(form.rare) << 1
                    | i64::from(!spelled && !kana) << 2;
                index.execute(params![form.text, id, class.0, rank * 64 + 63 - weight])?;
            }
            add.execute(params![id, serde_json::to_string(&word)?])?;
            Ok(())
        })?;
        ensure!(count > 1000, Corrupt, "a list of {count} words");
        let mut add = tx.prepare("INSERT OR REPLACE INTO kanji(literal,data) VALUES(?,?)")?;
        each::<RawKanji>(characters, "characters", &mut |raw| {
            let (literal, kanji) = kanji(raw);
            add.execute(params![literal, serde_json::to_string(&kanji)?])?;
            Ok(())
        })?;
        tx.execute("INSERT INTO meta VALUES('format',?)", [FORMAT])?;
    }
    tx.commit()?;
    db.execute_batch("PRAGMA optimize; VACUUM;")?;
    db.close()
        .map_err(|(_, e)| e)
        .or_kind(ErrorKind::Storage, "closing the dictionary")?;
    std::fs::rename(part, to)?;
    Ok(())
}
