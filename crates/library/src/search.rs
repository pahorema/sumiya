//! Searching the library as someone types.
//!
//! The index holds every title and alias in all the forms `text::search_forms` gives:
//! folded, kana also in Latin letters, long vowels also written one way. A query is
//! expanded in the same manner, so spelling, accents, width and script do not matter.
//! Candidates come from words that start with what was typed, then from pieces of words,
//! and only when that finds little from shared groups of three letters, which survive a
//! typing slip. The final order is decided here, by how close the names really are.
use crate::{Library, row, titles};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};
use sumiya_core::{ChapterId, MangaId, MangaSummary, Result, text};
use sumiya_database::{Connection, params};
use sumiya_diagnostics::Metric;

const QUERY_CHARS: usize = 200;
const HISTORY: i64 = 200;

/// Merely listing a title on a source does not put it in search results.
/// An explicit addition to a manual collection does put it on that shelf.
#[derive(Clone, Copy)]
pub(crate) enum Scope {
    Kept,
    Opened,
    Any,
}
impl Scope {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Kept => "m.favorite=1",
            Self::Opened => "(m.favorite OR m.refreshed IS NOT NULL OR t.visited IS NOT NULL)",
            Self::Any => "1",
        }
    }
}

fn bounded(typed: &str) -> &str {
    let end = typed
        .char_indices()
        .nth(QUERY_CHARS)
        .map_or(typed.len(), |(i, _)| i);
    &typed[..end]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MatchField {
    Title,
    Alias,
    /// Author or artist.
    People,
    Genre,
    Notes,
    Description,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TitleHit {
    pub title: MangaSummary,
    /// From 0 to 1.
    pub score: f32,
    pub field: MatchField,
    /// The alias, the person or the genre that matched, when it was not the title.
    pub matched: Option<String>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ChapterHit {
    pub chapter: ChapterId,
    pub manga: MangaId,
    pub title: String,
    pub chapter_title: String,
    pub finished: bool,
    pub offline: bool,
    pub cover_revision: i64,
}
/// Words found in the text recognised on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct PageHit {
    pub manga: MangaId,
    pub chapter: ChapterId,
    /// Counted from zero.
    pub page: u32,
    pub title: String,
    pub chapter_title: String,
    pub snippet: String,
    /// The bytes of `snippet` that match.
    pub marks: Vec<Range<usize>>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchResults {
    /// Best first.
    pub titles: Vec<TitleHit>,
    pub chapters: Vec<ChapterHit>,
    pub pages: Vec<PageHit>,
}
/// Something to offer while typing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHint {
    pub text: String,
    /// Searched before; otherwise it is the name of a title.
    pub past: bool,
}

fn quote(word: &str) -> String {
    format!("\"{}\"", word.replace('"', "\"\""))
}
/// Words that start with each of these, in any order.
fn prefixes(form: &str) -> Option<String> {
    let words: Vec<String> = form
        .split(' ')
        .filter(|w| !w.is_empty())
        .take(12)
        .map(|w| quote(w) + "*")
        .collect();
    (!words.is_empty()).then(|| format!("({})", words.join(" AND ")))
}
fn any_of(parts: impl IntoIterator<Item = String>) -> String {
    parts.into_iter().collect::<Vec<_>>().join(" OR ")
}

/// How well `name` answers `query`. Both are single forms, words separated by a space.
fn closeness(query: &str, name: &str) -> f32 {
    if query == name {
        return 1.;
    }
    let ratio = query.len() as f32 / name.len().max(1) as f32;
    if let Some(rest) = name.strip_prefix(query) {
        let whole = rest.starts_with(' ');
        return if whole { 0.88 } else { 0.84 } + 0.1 * ratio.min(1.);
    }
    let mut names = name.split(' ');
    if query.split(' ').all(|w| names.any(|n| n.starts_with(w))) {
        return 0.74 + 0.1 * ratio.min(1.);
    }
    if query.contains(' ')
        && query
            .split(' ')
            .all(|w| name.split(' ').any(|n| n.starts_with(w)))
    {
        return 0.7 + 0.1 * ratio.min(1.);
    }
    if name.contains(query) {
        return 0.62 + 0.1 * ratio.min(1.);
    }
    // Typing slips, over the whole name or word by word.
    let whole = slip(query, name);
    let mut sum = 0.;
    let mut count = 0;
    for w in query.split(' ') {
        let best = name.split(' ').map(|n| alike(w, n)).fold(0., f32::max);
        if best < 0.55 {
            return whole * 0.72;
        }
        sum += best;
        count += 1;
    }
    let apart = sum / count as f32 * (0.9 + 0.1 * ratio.min(1.));
    whole.max(apart) * 0.72
}
/// Two single words, the first perhaps unfinished.
fn alike(typed: &str, word: &str) -> f32 {
    let length = typed.chars().count();
    if length < 3 {
        return f32::from(u8::from(word.starts_with(typed)));
    }
    let start = word
        .char_indices()
        .nth(length)
        .map_or(word, |(i, _)| &word[..i]);
    let whole = slip(typed, word);
    if start.len() == word.len() {
        whole
    } else {
        whole.max(slip(typed, start) * 0.95)
    }
}
/// How much of a form survives when it becomes the other, from 0 to 1. Forms that
/// cannot be close are not measured at all.
fn slip(a: &str, b: &str) -> f32 {
    let letters = |s: &str| {
        s.chars()
            .filter(|c| *c != ' ')
            .fold(0u64, |bits, c| bits | 1 << (c as u32 % 64))
    };
    let (x, y) = (a.chars().count(), b.chars().count());
    let longest = x.max(y).max(1);
    if x.abs_diff(y) * 2 > longest
        || (letters(a) ^ letters(b)).count_ones() as usize * 2 > longest.max(4)
    {
        return 0.;
    }
    1. - text::edit_distance(a, b) as f32 / longest as f32
}

struct Candidate {
    id: MangaId,
    title: String,
    aliases: Vec<String>,
    people: Vec<String>,
    genres: Vec<String>,
    favorite: bool,
}
struct Scored {
    id: MangaId,
    title: String,
    score: f32,
    field: MatchField,
    matched: Option<String>,
}

fn load(db: &Connection, ids: &[i64], deep: bool) -> Result<Vec<Candidate>> {
    let ids = row::json_ids(ids.iter().copied());
    let mut list = row::collect(
        db,
        "SELECT id,title,author,artist,genres,favorite FROM manga WHERE id IN (SELECT value FROM json_each(?))",
        [&ids],
        |r| {
            let author: Option<String> = r.get(2)?;
            let artist: Option<String> = r.get(3)?;
            let mut people: Vec<String> = Vec::new();
            for name in [&author, &artist]
                .into_iter()
                .flatten()
                .flat_map(|n| row::people(n))
            {
                if !people.iter().any(|p| p == name) {
                    people.push(name.to_owned());
                }
            }
            Ok(Candidate {
                id: MangaId(r.get(0)?),
                title: r.get(1)?,
                aliases: Vec::new(),
                people,
                genres: if deep {
                    serde_json::from_str(r.get_ref(4)?.as_str().unwrap_or("[]")).unwrap_or_default()
                } else {
                    Vec::new()
                },
                favorite: r.get(5)?,
            })
        },
    )?;
    let mut stmt = db.prepare_cached(
        "SELECT manga,title FROM manga_alias WHERE manga IN (SELECT value FROM json_each(?))",
    )?;
    let mut aliases = stmt.query([&ids])?;
    if let Some(first) = aliases.next()? {
        let places: HashMap<i64, usize> =
            list.iter().enumerate().map(|(i, c)| (c.id.0, i)).collect();
        let mut add = |r: &sumiya_database::Row<'_>| -> Result<()> {
            let at = places[&r.get::<_, i64>(0)?];
            list[at].aliases.push(r.get(1)?);
            Ok(())
        };
        add(first)?;
        while let Some(r) = aliases.next()? {
            add(r)?;
        }
    }
    Ok(list)
}

fn score(c: Candidate, query: &[String]) -> Scored {
    let against = |name: &str| {
        let forms = text::search_forms(name);
        query
            .iter()
            .flat_map(|q| forms.iter().map(move |f| closeness(q, f)))
            .fold(0., f32::max)
    };
    let mut best = (against(&c.title), MatchField::Title, None);
    for (names, weight, field) in [
        (&c.aliases, 0.98, MatchField::Alias),
        (&c.people, 0.8, MatchField::People),
        (&c.genres, 0.6, MatchField::Genre),
    ] {
        for name in names {
            if best.0 >= weight {
                break;
            }
            let value = against(name) * weight;
            if value > best.0 {
                best = (value, field, Some(name));
            }
        }
    }
    // "berserk miura": words spread over the title and the people.
    let everything = || {
        let mut all = text::search_forms(&c.title).join(" ");
        for name in c.aliases.iter().chain(&c.people) {
            all.push(' ');
            all.push_str(&text::search_forms(name).join(" "));
        }
        all
    };
    if best.0 < 0.65 && query.iter().any(|q| q.contains(' ')) {
        let all = everything();
        let found = |q: &String| {
            q.split(' ')
                .all(|w| all.split(' ').any(|n| n.starts_with(w)))
        };
        if query.iter().any(found) {
            best = (0.65, MatchField::Title, None);
        }
    }
    Scored {
        id: c.id,
        title: c.title,
        score: if c.favorite {
            (best.0 + 0.02).min(1.)
        } else {
            best.0
        },
        field: best.1,
        matched: best.2.cloned(),
    }
}

struct Finder<'a> {
    db: &'a Connection,
    query: &'a [String],
    scope: Scope,
    /// For a shelf only membership matters, not the order of the matches.
    ranked: bool,
    /// How many candidates one step may bring.
    cap: i64,
    seen: HashSet<i64>,
    found: Vec<Scored>,
    strong: bool,
}
impl<'a> Finder<'a> {
    fn new(db: &'a Connection, query: &'a [String], scope: Scope, cap: i64, ranked: bool) -> Self {
        Self {
            db,
            query,
            scope,
            ranked,
            cap,
            seen: HashSet::new(),
            found: Vec::new(),
            strong: false,
        }
    }
    fn ids(&self, table: &str, query: &str, ranked: bool, cap: i64) -> Result<Vec<i64>> {
        let order = if ranked { "ORDER BY rank" } else { "" };
        row::collect(
            self.db,
            // Unopened listings must not use up the candidate budget.
            &format!(
                "SELECT m.id FROM {table} CROSS JOIN manga m ON m.id={table}.rowid JOIN manga_stat t ON t.manga=m.id
                 WHERE {table} MATCH ? AND {} {order} LIMIT ?",
                self.scope.sql()
            ),
            params![query, cap],
            |r| r.get(0),
        )
    }
    fn take(&mut self, mut ids: Vec<i64>, least: f32, deep: Option<MatchField>) -> Result<()> {
        ids.retain(|id| !self.seen.contains(id));
        if ids.is_empty() {
            return Ok(());
        }
        // Every direct match belongs on the shelf. Only the decision to look
        // for typos needs a score, and the first strong match settles that.
        if !self.ranked && (least == 0. || deep.is_some()) {
            if deep.is_none() && !self.strong && self.has_long_word() {
                for batch in ids.chunks(64) {
                    if load(self.db, batch, false)?
                        .into_iter()
                        .any(|c| score(c, self.query).score >= 0.7)
                    {
                        self.strong = true;
                        break;
                    }
                }
            }
            self.seen.extend(ids);
            return Ok(());
        }
        for c in load(self.db, &ids, deep.is_some())? {
            let mut s = score(c, self.query);
            if s.score < least {
                let Some(field) = deep else { continue };
                s.score = 0.3;
                s.field = field;
                s.matched = None;
            }
            self.strong |= s.score >= 0.7;
            self.seen.insert(s.id.0);
            if self.ranked {
                self.found.push(s);
            }
        }
        Ok(())
    }
    fn has_long_word(&self) -> bool {
        self.query
            .iter()
            .flat_map(|q| q.split(' '))
            .any(|w| w.chars().nth(3).is_some())
    }
    fn run(&mut self, enough: usize) -> Result<()> {
        let words = any_of(self.query.iter().filter_map(|q| prefixes(q)));
        if words.is_empty() {
            return Ok(());
        }
        let longest = self
            .query
            .iter()
            .map(|q| q.chars().count())
            .max()
            .unwrap_or(0);
        let ids = self.ids(
            "manga_fts",
            &format!("{{title alias people}} : ({words})"),
            self.ranked,
            self.cap,
        )?;
        self.take(ids, 0., None)?;
        // Pieces inside words, and languages that do not put spaces between them.
        if self.found.len() < enough
            || self
                .query
                .iter()
                .any(|q| q.chars().any(|c| text::is_cjk(c) || text::is_kana(c)))
        {
            let ids = if longest >= 3 {
                let pieces = self
                    .query
                    .iter()
                    .filter(|q| q.chars().count() >= 3)
                    .map(|q| quote(q));
                self.ids("manga_tri", &any_of(pieces), self.ranked, self.cap)?
            } else if self.query[0].chars().all(|c| !c.is_ascii()) {
                row::collect(
                    self.db,
                    &format!(
                        "SELECT m.id FROM manga m JOIN manga_stat t ON t.manga=m.id
                         WHERE m.id IN (SELECT id FROM manga WHERE instr(sort_key,?1)>0
                         UNION ALL SELECT manga FROM manga_alias WHERE instr(title,?1)>0) AND {} LIMIT ?2",
                        self.scope.sql()
                    ),
                    params![self.query[0], self.cap],
                    |r| r.get(0),
                )?
            } else {
                Vec::new()
            };
            self.take(ids, 0., None)?;
        }
        // Where a name goes on from what was typed, nothing was mistyped.
        if !self.strong {
            let mut pieces: Vec<String> = Vec::new();
            // Short words are in every other title and would only bring those.
            let words = self.query.iter().flat_map(|q| q.split(' '));
            for w in words.filter(|w| w.chars().nth(3).is_some()) {
                let chars: Vec<char> = w.chars().collect();
                for w in chars.windows(3).take(40) {
                    let piece = quote(&w.iter().collect::<String>());
                    if !pieces.contains(&piece) {
                        pieces.push(piece);
                    }
                }
            }
            if !pieces.is_empty() {
                let ids = self.ids("manga_tri", &any_of(pieces), true, 80)?;
                self.take(ids, 0.45, None)?;
            }
        }
        if longest >= 3 {
            for (column, field) in [
                ("genres", MatchField::Genre),
                ("notes", MatchField::Notes),
                ("description", MatchField::Description),
            ] {
                // All of these are worth the same, so there is no order to look for, only
                // enough of them.
                let room = enough.saturating_sub(self.found.len());
                if room == 0 {
                    break;
                }
                let cap = self.cap.min(room.saturating_mul(3).min(100_000) as i64);
                let ids = self.ids("manga_fts", &format!("{column} : ({words})"), false, cap)?;
                self.take(ids, 0.31, Some(field))?;
            }
        }
        Ok(())
    }
}
fn find(
    db: &Connection,
    query: &[String],
    scope: Scope,
    cap: i64,
    enough: usize,
) -> Result<Vec<Scored>> {
    let mut finder = Finder::new(db, query, scope, cap, true);
    finder.run(enough)?;
    finder
        .found
        .sort_by(|a, b| b.score.total_cmp(&a.score).then(a.id.cmp(&b.id)));
    Ok(finder.found)
}
/// Every title a text filter leaves in the library.
pub(crate) fn matching(db: &Connection, typed: &str, scope: Scope) -> Result<String> {
    let query = text::search_forms(bounded(typed));
    let mut finder = Finder::new(db, &query, scope, 100_000, false);
    finder.run(usize::MAX)?;
    Ok(row::json_ids(finder.seen))
}

/// Words that say "chapter" rather than which one.
fn is_generic(word: &str) -> bool {
    matches!(
        word,
        "chapter"
            | "chap"
            | "ch"
            | "capitolo"
            | "cap"
            | "volume"
            | "vol"
            | "tomo"
            | "episode"
            | "episodio"
            | "ep"
    )
}
fn is_number(word: &str) -> bool {
    word.chars().all(|c| c.is_ascii_digit())
}
/// A title followed by a chapter number. The title key split `12.5` into
/// two words; check the original separator so `Area 51 3` stays chapter 3.
fn numbered<'a>(names: &'a [&'a str], folded: &str) -> Option<(&'a [&'a str], f64)> {
    let (&last, title) = names.split_last()?;
    if title.is_empty() || !is_number(last) {
        return None;
    }
    if let Some((&whole, name)) = title.split_last()
        && !name.is_empty()
        && is_number(whole)
    {
        let decimal = format!("{whole}.{last}");
        if folded.trim_end().ends_with(&decimal) {
            return Some((name, decimal.parse().ok()?));
        }
    }
    Some((title, last.parse().ok()?))
}
fn chapter_hits(db: &Connection, key: &str, folded: &str, limit: usize) -> Result<Vec<ChapterHit>> {
    const HIT: &str =
        "SELECT c.id,c.manga,m.title,c.title,c.finished,c.offline,m.cover_revision FROM";
    let hit = |r: &sumiya_database::Row<'_>| {
        Ok(ChapterHit {
            chapter: ChapterId(r.get(0)?),
            manga: MangaId(r.get(1)?),
            title: r.get(2)?,
            chapter_title: r.get(3)?,
            finished: r.get(4)?,
            offline: r.get(5)?,
            cover_revision: r.get(6)?,
        })
    };
    let names: Vec<&str> = key
        .split(' ')
        .filter(|w| !w.is_empty() && !is_generic(w))
        .collect();
    let mut out: Vec<ChapterHit> = Vec::new();
    // "berserk 12" means chapter 12 of Berserk.
    if let Some((title, number)) = numbered(&names, folded) {
        let title = text::search_forms(&title.join(" "));
        let best = find(db, &title, Scope::Opened, 60, 3)?;
        for title in best.iter().filter(|t| t.score >= 0.75).take(3) {
            out.extend(row::collect(
                db,
                &format!(
                    "{HIT} chapter c JOIN manga m ON m.id=c.manga WHERE c.manga=? AND c.number=? AND NOT c.hidden ORDER BY c.position LIMIT 3"
                ),
                params![title.id.0, number],
                hit,
            )?);
        }
    }
    let words: Vec<String> = names
        .iter()
        .filter(|w| !is_number(w) && (w.chars().count() >= 3 || !w.is_ascii()))
        .map(|w| quote(w) + "*")
        .collect();
    if !words.is_empty() && out.len() < limit {
        let more = row::collect(
            db,
            &format!(
                "{HIT} chapter_fts f JOIN chapter c ON c.id=f.rowid JOIN manga m ON m.id=c.manga
                 WHERE chapter_fts MATCH ? AND NOT c.hidden AND (m.favorite OR c.visited IS NOT NULL) LIMIT ?"
            ),
            params![words.join(" AND "), limit as i64],
            hit,
        )?;
        for h in more {
            if !out.iter().any(|o| o.chapter == h.chapter) {
                out.push(h);
            }
        }
    }
    out.truncate(limit);
    Ok(out)
}

const OPEN: char = '\u{e000}';
const CLOSE: char = '\u{e001}';
/// Take the marks out of a snippet and say where they were.
fn unmark(raw: &str) -> (String, Vec<Range<usize>>) {
    let mut out = String::with_capacity(raw.len());
    let mut marks: Vec<Range<usize>> = Vec::new();
    let mut from = None;
    for c in raw.chars() {
        match c {
            OPEN => from = Some(out.len()),
            CLOSE => marks.extend(from.take().map(|f| f..out.len())),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    (out, marks)
}
fn page_hits(db: &Connection, folded: &str, limit: usize) -> Result<Vec<PageHit>> {
    let clean: String = folded
        .chars()
        .filter(|c| !c.is_control())
        .take(QUERY_CHARS)
        .collect();
    let clean = clean.trim();
    let words: Vec<&str> = clean.split_whitespace().collect();
    let long = |w: &&str| w.chars().count() >= 3;
    let from = "JOIN chapter c ON c.id=o.chapter AND NOT c.hidden JOIN manga m ON m.id=c.manga";
    let hit = |r: &sumiya_database::Row<'_>| {
        let (snippet, marks) = unmark(&r.get::<_, String>(5)?);
        Ok(PageHit {
            manga: MangaId(r.get(0)?),
            chapter: ChapterId(r.get(1)?),
            page: r.get(2)?,
            title: r.get(3)?,
            chapter_title: r.get(4)?,
            snippet,
            marks,
        })
    };
    if words.iter().any(long) {
        let query = words
            .iter()
            .copied()
            .filter(long)
            .map(quote)
            .collect::<Vec<_>>()
            .join(" AND ");
        return row::collect(
            db,
            &format!(
                "SELECT c.manga,c.id,o.page,m.title,c.title,snippet(ocr_fts,-1,char(0xE000),char(0xE001),'…',48)
                 FROM ocr_fts JOIN ocr_region o ON o.id=ocr_fts.rowid {from}
                 WHERE ocr_fts MATCH ? ORDER BY ocr_fts.rowid DESC LIMIT ?"
            ),
            params![query, limit as i64],
            hit,
        );
    }
    // Two characters are a whole word in Japanese, and too short for the index.
    if clean.is_ascii() || clean.chars().count() < 2 {
        return Ok(Vec::new());
    }
    // Three characters that start with them are in it; where they end a line, only
    // reading helps, and that is done for the pages recognised last.
    let pieces: Vec<String> = row::collect(
        db,
        "SELECT term FROM ocr_terms WHERE term>=?1 AND term<?1||char(0x10FFFF) LIMIT 200",
        [clean],
        |r| r.get(0),
    )?;
    let columns = "SELECT c.manga,c.id,o.page,m.title,c.title,replace(o.text,?1,char(0xE000)||?1||char(0xE001)),o.id";
    let mut ids: HashSet<i64> = HashSet::new();
    let mut out = Vec::new();
    let mut take = |sql: String, query: &str| -> Result<bool> {
        let rows = row::collect(db, &sql, params![clean, limit as i64, query], |r| {
            Ok((hit(r)?, r.get::<_, i64>(6)?))
        })?;
        out.extend(
            rows.into_iter()
                .filter(|(_, id)| ids.insert(*id))
                .map(|(h, _)| h),
        );
        Ok(out.len() >= limit)
    };
    if !pieces.is_empty()
        && take(
            format!(
                "{columns} FROM ocr_fts JOIN ocr_region o ON o.id=ocr_fts.rowid {from}
                 WHERE ocr_fts MATCH ?3 ORDER BY ocr_fts.rowid DESC LIMIT ?2"
            ),
            &format!("text : ({})", any_of(pieces.iter().map(|p| quote(p)))),
        )?
    {
        return Ok(out);
    }
    take(
        format!(
            "{columns} FROM ocr_region o {from}
             WHERE o.id>(SELECT coalesce(max(id),0)-8000 FROM ocr_region) AND ?3='' AND instr(o.text,?1)>0
             ORDER BY o.id DESC LIMIT ?2"
        ),
        "",
    )?;
    out.truncate(limit);
    Ok(out)
}

impl Library {
    /// Titles, chapters and recognised text that answer what was typed so far. `limit`
    /// applies to each of the three.
    pub fn search(&self, typed: &str, limit: usize) -> Result<SearchResults> {
        self.search_in(typed, limit, Scope::Opened)
    }

    /// Like [`Self::search`], but only titles kept in the library compete for
    /// the first places. Chapter and page results still include reading history.
    pub fn search_kept(&self, typed: &str, limit: usize) -> Result<SearchResults> {
        self.search_in(typed, limit, Scope::Kept)
    }

    fn search_in(&self, typed: &str, limit: usize, scope: Scope) -> Result<SearchResults> {
        let _timer = Metric::Search.timer();
        let typed = bounded(typed);
        let query = text::search_forms(typed);
        let Some(key) = query.first() else {
            return Ok(SearchResults::default());
        };
        let limit = limit.clamp(1, 500);
        self.read(|db| {
            let mut found = find(db, &query, scope, (limit as i64 * 4).clamp(80, 400), limit)?;
            found.truncate(limit);
            let ids: Vec<MangaId> = found.iter().map(|s| s.id).collect();
            let titles = titles::summaries_of(db, &ids)?
                .into_iter()
                .zip(found)
                .map(|(title, s)| TitleHit {
                    title,
                    score: s.score,
                    field: s.field,
                    matched: s.matched,
                })
                .collect();
            let folded = text::fold(typed);
            Ok(SearchResults {
                titles,
                chapters: chapter_hits(db, key, &folded, limit)?,
                pages: page_hits(db, &folded, limit)?,
            })
        })
    }

    /// Remember a search the reader really made, when the settings allow it.
    pub fn record_search(&self, typed: &str) -> Result<()> {
        let policy = self.policy();
        let Some(query) = row::clip(typed, QUERY_CHARS) else {
            return Ok(());
        };
        if policy.incognito || !policy.search_history {
            return Ok(());
        }
        self.write(|tx| {
            row::execute(
                tx,
                "INSERT INTO search_history(query,used) VALUES(?,unixepoch('subsec')*1000) ON CONFLICT(query)
                 DO UPDATE SET used=excluded.used,times=times+1",
                &[&query],
            )?;
            row::execute(
                tx,
                "DELETE FROM search_history WHERE query NOT IN (SELECT query FROM search_history ORDER BY used DESC LIMIT ?)",
                &[&HISTORY],
            )?;
            Ok(())
        })
    }
    /// Latest first.
    pub fn recent_searches(&self, limit: u32) -> Result<Vec<String>> {
        self.read(|db| {
            row::collect(
                db,
                "SELECT query FROM search_history ORDER BY used DESC LIMIT ?",
                [limit],
                |r| r.get(0),
            )
        })
    }
    /// Forget one search, or all of them.
    pub fn forget_searches(&self, query: Option<&str>) -> Result<()> {
        self.write(|tx| {
            row::execute(
                tx,
                "DELETE FROM search_history WHERE ?1 IS NULL OR query=?1",
                &[&query],
            )?;
            Ok(())
        })
    }
    /// Past searches and names of titles that go on from what was typed.
    pub fn search_hints(&self, typed: &str, limit: usize) -> Result<Vec<SearchHint>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let query = text::search_forms(bounded(typed));
        let key = query.first().map_or("", String::as_str);
        self.read(|db| {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            let within = format!(" {key}");
            let past = if key.is_empty() {
                limit
            } else {
                limit.div_ceil(2)
            };
            let mut stmt = db.prepare_cached(
                "SELECT query FROM search_history ORDER BY times>2 DESC,used DESC",
            )?;
            let mut rows = stmt.query([])?;
            while out.len() < past {
                let Some(r) = rows.next()? else { break };
                let text: String = r.get(0)?;
                let q = text::title_key(&text);
                if (key.is_empty() || (q != key && (q.starts_with(key) || q.contains(&within))))
                    && seen.insert(q)
                {
                    out.push(SearchHint { text, past: true });
                }
            }
            if key.is_empty() || out.len() == limit {
                return Ok(out);
            }
            // Ranking already loaded the titles. Hints need no summaries, categories or tags.
            for hit in find(db, &query, Scope::Opened, 60, limit)? {
                if hit.score < 0.7 || out.len() == limit {
                    break;
                }
                if seen.insert(text::title_key(&hit.title)) {
                    out.push(SearchHint {
                        text: hit.title,
                        past: false,
                    });
                }
            }
            Ok(out)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FieldEdit, testing::*};
    use proptest::prelude::*;
    use sumiya_core::{Alias, LibraryQuery};

    fn library() -> Fixture {
        let t = Fixture::new();
        for (n, title) in [
            "Berserk",
            "Berserk of Gluttony",
            "Fullmetal Alchemist",
            "One Piece",
            "One Punch Man",
            "ナルト",
            "進撃の巨人",
            "Shoujo Kakumei Utena",
            "Città Vuota",
            "Don't Toy With Me, Miss Nagatoro",
            "Vinland Saga",
            "ＡＫＩＲＡ",
            "Yotsuba&!",
        ]
        .iter()
        .enumerate()
        {
            t.title_at(&format!("/{n}"), title, &["12", "2", "1"]);
        }
        let ids = t.all();
        t.lib
            .edit(
                ids[0],
                vec![FieldEdit::Author(Some("Miura Kentarou".into()))],
            )
            .unwrap();
        t.lib
            .edit(ids[2], vec![FieldEdit::Genres(vec!["Steampunk".into()])])
            .unwrap();
        t.lib.set_notes(ids[3], "borrowed from Giulia").unwrap();
        t.lib
            .add_aliases(
                ids[6],
                &[
                    Alias {
                        title: "Attack on Titan".into(),
                        language: Some("en".into()),
                    },
                    Alias {
                        title: "Shingeki no Kyojin".into(),
                        language: None,
                    },
                ],
            )
            .unwrap();
        t
    }
    fn best(t: &Fixture, q: &str) -> (String, MatchField) {
        let r = t.lib.search(q, 10).unwrap();
        r.titles
            .first()
            .map(|h| (h.title.title.clone(), h.field))
            .unwrap_or_else(|| (String::new(), MatchField::Title))
    }

    #[test]
    fn finds_what_was_meant() {
        let t = library();
        use MatchField::*;
        for (typed, title, field) in [
            ("berserk", "Berserk", Title),
            ("ber", "Berserk", Title),
            ("bersrek", "Berserk", Title),
            ("full metal alchemist", "Fullmetal Alchemist", Title),
            ("fulmetal alchmist", "Fullmetal Alchemist", Title),
            ("metal", "Fullmetal Alchemist", Title),
            ("alchemist fullm", "Fullmetal Alchemist", Title),
            ("naruto", "ナルト", Title),
            ("なると", "ナルト", Title),
            ("ＮＡＲＵ", "ナルト", Title),
            ("titan", "進撃の巨人", Alias),
            ("shingeki", "進撃の巨人", Alias),
            ("進撃", "進撃の巨人", Title),
            ("巨人", "進撃の巨人", Title),
            ("shojo kakumei", "Shoujo Kakumei Utena", Title),
            ("shōjo", "Shoujo Kakumei Utena", Title),
            ("CITTA", "Città Vuota", Title),
            ("akira", "ＡＫＩＲＡ", Title),
            ("dont toy", "Don't Toy With Me, Miss Nagatoro", Title),
            ("nagatoro", "Don't Toy With Me, Miss Nagatoro", Title),
            ("yotsuba", "Yotsuba&!", Title),
            ("miura", "Berserk", People),
            ("kentarou", "Berserk", People),
            ("berserk miura", "Berserk", Title),
            ("steampunk", "Fullmetal Alchemist", Genre),
            ("giulia", "One Piece", Notes),
        ] {
            assert_eq!(best(&t, typed), (title.to_owned(), field), "{typed}");
        }
        assert!(t.lib.search("zzqx", 10).unwrap().titles.is_empty());
        assert_eq!(t.lib.search("  !? ", 10).unwrap(), SearchResults::default());
        let filter = |text: &str| {
            t.lib
                .summaries(&LibraryQuery {
                    text: text.into(),
                    ..LibraryQuery::default()
                })
                .unwrap()
                .len()
        };
        assert_eq!((filter("one"), filter("berserk"), filter("???")), (2, 2, 0));
    }

    #[test]
    fn scores_are_ordered_and_strangers_stay_out() {
        let t = library();
        let r = t.lib.search("berserk", 10).unwrap();
        assert_eq!(r.titles[0].score, 1.);
        assert!(r.titles.windows(2).all(|w| w[0].score >= w[1].score));
        t.lib
            .upsert_listing(&info(7, "en"), &[item("/listed", "Berserk Listed")])
            .unwrap();
        assert_eq!(t.lib.search("berserk", 10).unwrap().titles.len(), 2);
    }

    #[test]
    fn source_listings_and_unsaved_titles_do_not_use_up_the_limit() {
        let t = Fixture::new();
        let listed: Vec<_> = (0..100)
            .map(|i| item(&format!("/listed-{i}"), "Moon"))
            .collect();
        t.lib.upsert_listing(&info(7, "en"), &listed).unwrap();
        let kept = t.title_at("/kept", "Moon Garden", &["1"]);
        assert_eq!(t.lib.search("moon", 1).unwrap().titles[0].title.id, kept);
        assert_eq!(
            t.lib.search_hints("moon", 1).unwrap()[0].text,
            "Moon Garden"
        );

        let opened = t.title_at("/opened", "Moon", &["1"]);
        t.lib.set_favorite(&[opened], false).unwrap();
        assert_eq!(t.lib.search("moon", 1).unwrap().titles[0].title.id, opened);
        assert_eq!(
            t.lib.search_kept("moon", 1).unwrap().titles[0].title.id,
            kept
        );
    }

    #[test]
    fn hidden_chapters_leave_search_and_return_when_shown() {
        let t = Fixture::new();
        let manga = t.title_at("/story", "Moon Garden", &["12"]);
        let chapter = t.lib.chapters(manga).unwrap()[0].id;
        t.lib.database().write(|tx| {
            row::execute(tx, "UPDATE chapter SET scanlator='Night',title='The Golden Age' WHERE id=?", &[&chapter.0])?;
            row::execute(tx, "INSERT INTO ocr_page VALUES(?,0,'test','ja',1)", &[&chapter.0])?;
            row::execute(
                tx,
                "INSERT INTO ocr_region(chapter,page,position,x,y,w,h,text) VALUES(?,0,0,0,0,1,1,'rainbow 魔法が')",
                &[&chapter.0],
            )?;
            Ok(())
        }).unwrap();
        for hidden in [true, false] {
            t.lib.hide_group(manga, "Night", hidden).unwrap();
            for text in ["moon garden 12", "golden"] {
                let found = t.lib.search(text, 1).unwrap();
                assert_eq!(
                    found.chapters.first().map(|h| h.chapter),
                    (!hidden).then_some(chapter),
                    "{text}"
                );
            }
            for text in ["rainbow", "魔法"] {
                let found = t.lib.search(text, 1).unwrap();
                assert_eq!(
                    found.pages.first().map(|h| h.chapter),
                    (!hidden).then_some(chapter),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn chapters_by_number_and_by_name() {
        let t = library();
        for q in ["berserk 12", "Berserk ch. 12", "berserk chapter 12"] {
            let hit = &t.lib.search(q, 5).unwrap().chapters[0];
            assert_eq!(
                (hit.title.as_str(), hit.chapter_title.as_str()),
                ("Berserk", "Ch. 12"),
                "{q}"
            );
        }
        t.title_at("/area", "Area 51", &["12.5", "5"]);
        for (q, title) in [("Area 51 ch. １２．５", "Ch. 12.5"), ("Area 51 5", "Ch. 5")] {
            assert_eq!(t.lib.search(q, 1).unwrap().chapters[0].chapter_title, title);
        }
        let id = t.title_at("/named", "Named", &["1"]);
        t.lib
            .database()
            .write(|tx| {
                row::execute(
                    tx,
                    "UPDATE chapter SET title='The Golden Age' WHERE manga=?",
                    &[&id.0],
                )
            })
            .unwrap();
        let hits = t.lib.search("golden", 5).unwrap().chapters;
        assert_eq!(
            (hits.len(), hits[0].chapter_title.as_str()),
            (1, "The Golden Age")
        );
        assert!(t.lib.search("chapter", 5).unwrap().chapters.is_empty());
    }

    #[test]
    fn text_on_pages() {
        let t = library();
        let c = t.lib.chapters(t.all()[0]).unwrap()[0].id;
        t.lib
            .database()
            .write(|tx| {
                row::execute(tx, "INSERT INTO ocr_page VALUES(?,4,'test','ja',1)", &[&c.0])?;
                for (n, text) in ["お前は\n魔法が使えるのか", "The \"Black\" Swordsman is here"].iter().enumerate() {
                    row::execute(
                        tx,
                        "INSERT INTO ocr_region(chapter,page,position,x,y,w,h,text) VALUES(?,4,?,0,0,1,1,?)",
                        &[&c.0, &(n as i64), text],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        for (typed, marked) in [
            ("swordsman", "Swordsman"),
            ("魔法", "魔法"),
            ("使える", "使える"),
            ("\"black\"", "\"Black\""),
        ] {
            let hits = t.lib.search(typed, 5).unwrap().pages;
            assert_eq!(hits.len(), 1, "{typed}");
            assert_eq!(
                (hits[0].page, &hits[0].snippet[hits[0].marks[0].clone()]),
                (4, marked),
                "{typed}"
            );
            assert!(!hits[0].snippet.contains([OPEN, CLOSE, '\n']));
        }
    }

    #[test]
    fn duplicate_editions_do_not_crowd_out_distinct_hints() {
        let t = Fixture::new();
        t.title_at("/a", "Città", &["1"]);
        t.title_at("/b", "Citta", &["1"]);
        t.title_at("/c", "Città Vuota", &["1"]);
        let hints = t.lib.search_hints("cit", 2).unwrap();
        assert_eq!(
            hints.iter().map(|h| h.text.as_str()).collect::<Vec<_>>(),
            ["Città", "Città Vuota"]
        );
    }

    #[test]
    fn past_searches() {
        let t = library();
        for q in ["one piece", "Berserk", "one punch", " BERSERK "] {
            t.lib.record_search(q).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            t.lib.recent_searches(10).unwrap(),
            ["Berserk", "one punch", "one piece"]
        );
        assert_eq!(t.lib.search_hints("one p", 1).unwrap()[0].text, "one punch");
        let hints = t.lib.search_hints("one", 5).unwrap();
        assert_eq!(
            hints
                .iter()
                .map(|h| (h.text.as_str(), h.past))
                .collect::<Vec<_>>(),
            [
                ("one punch", true),
                ("one piece", true),
                ("One Punch Man", false)
            ]
        );
        t.lib.forget_searches(Some("one punch")).unwrap();
        assert_eq!(t.lib.recent_searches(10).unwrap().len(), 2);
        t.lib.forget_searches(None).unwrap();
        t.settings(|s| s.privacy.search_history = false);
        t.lib.record_search("secret").unwrap();
        assert!(t.lib.recent_searches(10).unwrap().is_empty());
    }

    #[test]
    fn nothing_typed_breaks_the_index() {
        let t = library();
        for q in [
            "\"",
            "*",
            "a* OR",
            "NEAR(",
            "title:x",
            "-",
            "^a",
            "{a b}:c",
            "'; DROP TABLE manga;--",
            "\0a\0b",
            "ー",
            "ーーーー",
        ] {
            t.lib.search(q, 5).unwrap();
            t.lib
                .summaries(&LibraryQuery {
                    text: q.into(),
                    ..LibraryQuery::default()
                })
                .unwrap();
        }
        let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
            failure_persistence: None,
            ..ProptestConfig::with_cases(250)
        });
        let strategy = prop_oneof![
            ".{0,24}",
            "[\"*(){}:^+ANDORNOT -]{0,16}",
            "[ァ-ヶぁ-ゖー一-龥a-z ]{0,10}",
            prop::collection::vec(any::<char>(), 0..12).prop_map(String::from_iter),
        ];
        runner
            .run(&strategy, |q| {
                let r = t.lib.search(&q, 5);
                prop_assert!(r.is_ok(), "{:?}: {:?}", q, r.err());
                for h in &r.unwrap().titles {
                    prop_assert!((0. ..=1.).contains(&h.score));
                }
                prop_assert!(t.lib.search_hints(&q, 5).is_ok());
                Ok(())
            })
            .unwrap();
    }
}
