//! What reading looks like over time, from the rows of `session`.
use crate::{Library, Zone, row};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use sumiya_core::{ChapterId, Day, Event, MangaId, ReadingState, Result, SourceId, Timestamp};
use sumiya_database::{Connection, params};

/// Pieces of reading closer than this belong to one sitting.
const PAUSE: i64 = 5 * 60;
const TOP: usize = 25;
const GOALS: &str = "goals";

/// Civil days, both included. Open ends reach as far as the data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatsRange {
    pub from: Option<Day>,
    pub to: Option<Day>,
}
impl StatsRange {
    pub fn days(from: Day, to: Day) -> Self {
        Self {
            from: Some(from),
            to: Some(to),
        }
    }
    pub fn year(year: i32) -> Self {
        Self::days(Day::from_civil(year, 1, 1), Day::from_civil(year, 12, 31))
    }
    /// As many days, just before.
    fn before(self) -> Option<Self> {
        let (from, to) = (self.from?, self.to?);
        let length = to.0 - from.0 + 1;
        Some(Self::days(from.plus(-length), from.plus(-1)))
    }
    fn bounds(self, zone: &Zone) -> (i64, i64) {
        (
            self.from.map_or(i64::MIN, |d| zone.start(d).0),
            self.to.map_or(i64::MAX, |d| zone.start(d.plus(1)).0),
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Totals {
    pub seconds: u64,
    /// Pages looked at, each once per stretch of reading.
    pub pages: u64,
    /// Different chapters read to the end.
    pub chapters: u32,
    /// Volumes with every chapter read, the last of them in this period.
    pub volumes: u32,
    pub titles: u32,
    pub sittings: u32,
    /// Seconds.
    pub average_sitting: u32,
    pub longest_sitting: u32,
    pub active_days: u32,
    pub pages_per_minute: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ActivityDay {
    pub day: Day,
    pub seconds: u64,
    pub pages: u32,
    pub chapters: u32,
    /// 0 nothing, 1 to 4 for a quarter each of the days with reading.
    pub intensity: u8,
}
/// A month, or a whole year when `month` is zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Span {
    pub year: i32,
    pub month: u32,
    pub seconds: u64,
    pub pages: u64,
    pub chapters: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TitleTime {
    /// Nothing when the title was removed since.
    pub manga: Option<MangaId>,
    pub title: String,
    pub cover_revision: i64,
    pub seconds: u64,
    pub pages: u64,
    pub chapters: u32,
}
/// Time that went to a genre, a person, a source or a language. A title with three
/// genres gives its whole time to each of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Share {
    /// A name, a source identifier or a language code. Empty for the reader's own books
    /// among sources and for unknown languages.
    pub key: String,
    pub label: String,
    pub seconds: u64,
    pub titles: u32,
}
/// How much of the library has been read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Completion {
    pub titles: u32,
    /// Titles with every chapter read.
    pub finished: u32,
    pub untouched: u32,
    pub chapters: u32,
    pub read: u32,
    /// Titles by [`ReadingState`] code.
    pub states: [u32; 6],
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Streaks {
    /// Days in a row up to today, or up to yesterday while today can still be saved.
    pub current: u32,
    pub longest: u32,
    pub longest_from: Option<Day>,
    pub longest_to: Option<Day>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Statistics {
    pub totals: Totals,
    /// The same number of days just before, to tell a trend.
    pub before: Option<Totals>,
    /// Seconds.
    pub by_hour: [u64; 24],
    /// Seconds, Monday first.
    pub by_weekday: [u64; 7],
    /// Every day of the period from the first one with reading.
    pub by_day: Vec<ActivityDay>,
    pub by_month: Vec<Span>,
    pub by_year: Vec<Span>,
    pub titles: Vec<TitleTime>,
    pub genres: Vec<Share>,
    pub authors: Vec<Share>,
    pub artists: Vec<Share>,
    pub sources: Vec<Share>,
    pub languages: Vec<Share>,
    pub completion: Completion,
    /// Over all time, whatever the period.
    pub streaks: Streaks,
}

/// Reading time of one title.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WorkTime {
    pub totals: Totals,
    /// By volume in order; chapters without one come first, under nothing.
    pub volumes: Vec<(Option<f64>, u64)>,
    pub chapters: Vec<(ChapterId, u64)>,
    pub first: Option<Timestamp>,
    pub last: Option<Timestamp>,
    /// Seconds the unread chapters would take at the usual pace.
    pub left: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalUnit {
    Pages,
    Minutes,
    Chapters,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalPeriod {
    Day,
    /// From Monday.
    Week,
    Year,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    pub unit: GoalUnit,
    pub period: GoalPeriod,
    pub target: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct GoalProgress {
    pub goal: Goal,
    pub done: u32,
    /// Can go past 1.
    pub fraction: f32,
    pub from: Day,
    pub to: Day,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum MilestoneKind {
    Hours,
    Pages,
    Chapters,
    /// Titles read to the end.
    Titles,
    /// Days in a row.
    Streak,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Milestone {
    pub kind: MilestoneKind,
    pub value: u32,
    /// Nothing for the one still ahead, and `current` says how far it is.
    pub reached: Option<Day>,
    pub current: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Sitting {
    pub started: Timestamp,
    pub seconds: u32,
    /// The title that took most of it.
    pub title: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Binge {
    pub day: Day,
    pub title: TitleTime,
}
/// One year told back to the reader.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct YearReview {
    pub year: i32,
    pub totals: Totals,
    /// The year before, all zero when nothing is known of it.
    pub before: Totals,
    /// January to December, always twelve.
    pub months: Vec<Span>,
    /// Every day of the year.
    pub days: Vec<ActivityDay>,
    pub titles: Vec<TitleTime>,
    pub genres: Vec<Share>,
    pub authors: Vec<Share>,
    pub artists: Vec<Share>,
    pub sources: Vec<Share>,
    pub languages: Vec<Share>,
    pub busiest_day: Option<ActivityDay>,
    pub busiest_month: Option<Span>,
    pub favourite_hour: Option<u8>,
    /// Monday is zero.
    pub favourite_weekday: Option<u8>,
    /// Seconds at night (0–6), in the morning, in the afternoon and in the evening.
    pub parts_of_day: [u64; 4],
    pub longest_sitting: Option<Sitting>,
    /// Most chapters of one title in one day.
    pub binge: Option<Binge>,
    /// Within the year.
    pub streaks: Streaks,
    pub first: Option<TitleTime>,
    pub last: Option<TitleTime>,
    /// Titles opened for the first time ever.
    pub discovered: u32,
    /// Titles added to the library.
    pub added: u32,
    /// Titles whose last chapter was read this year.
    pub completed: Vec<TitleTime>,
}

/// Which title a row belongs to. Removed titles are told apart by name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Who {
    Known(MangaId),
    Gone(String),
}
struct Read {
    who: Who,
    chapter: Option<ChapterId>,
    source: SourceId,
    language: Option<String>,
    started: Timestamp,
    seconds: u32,
    pages: u32,
    completed: bool,
}
fn load(db: &Connection, from: i64, to: i64, title: Option<MangaId>) -> Result<Vec<Read>> {
    let sql = |filter: &str| {
        format!(
            "SELECT manga,iif(manga IS NULL,title,NULL),chapter,source,language,started,seconds,pages,completed
             FROM session WHERE {filter} started>=?1 AND started<?2 ORDER BY started,id"
        )
    };
    let read = |r: &sumiya_database::Row<'_>| {
        Ok(Read {
            who: match r.get::<_, Option<i64>>(0)? {
                Some(id) => Who::Known(MangaId(id)),
                None => Who::Gone(r.get::<_, Option<String>>(1)?.unwrap_or_default()),
            },
            chapter: r.get::<_, Option<i64>>(2)?.map(ChapterId),
            source: SourceId(r.get(3)?),
            language: r.get(4)?,
            started: Timestamp(r.get(5)?),
            seconds: r.get(6)?,
            pages: r.get(7)?,
            completed: r.get(8)?,
        })
    };
    match title {
        Some(id) => row::collect(db, &sql("manga=?3 AND"), params![from, to, id.0], read),
        None => row::collect(db, &sql(""), params![from, to], read),
    }
}

/// Chapters read to the end, each once. One without identity counts by itself.
#[derive(Default)]
struct Finished {
    known: HashSet<ChapterId>,
    gone: u32,
}
impl Finished {
    /// Whether this was news.
    fn add(&mut self, r: &Read) -> bool {
        if !r.completed {
            return false;
        }
        match r.chapter {
            Some(id) => self.known.insert(id),
            None => {
                self.gone += 1;
                true
            }
        }
    }
    fn len(&self) -> u32 {
        self.known.len() as u32 + self.gone
    }
}

struct Stay {
    started: Timestamp,
    seconds: u32,
    /// Rows `first..end`.
    first: usize,
    end: usize,
}
fn sittings(rows: &[Read]) -> Vec<Stay> {
    let mut out: Vec<Stay> = Vec::new();
    let mut until = i64::MIN;
    for (i, r) in rows.iter().enumerate() {
        match out.last_mut() {
            Some(last) if r.started.0 - until <= PAUSE => {
                last.seconds += r.seconds;
                last.end = i + 1;
            }
            _ => out.push(Stay {
                started: r.started,
                seconds: r.seconds,
                first: i,
                end: i + 1,
            }),
        }
        until = until.max(r.started.0 + i64::from(r.seconds));
    }
    out
}

fn totals(db: &Connection, rows: &[Read], zone: &Zone) -> Result<Totals> {
    let mut finished = Finished::default();
    let mut titles = HashSet::new();
    let mut days = HashSet::new();
    let (mut seconds, mut pages) = (0u64, 0u64);
    for r in rows {
        finished.add(r);
        titles.insert(&r.who);
        days.insert(zone.day(r.started));
        seconds += u64::from(r.seconds);
        pages += u64::from(r.pages);
    }
    let stays = sittings(rows);
    Ok(Totals {
        seconds,
        pages,
        chapters: finished.len(),
        volumes: volumes(db, &finished.known)?,
        titles: titles.len() as u32,
        sittings: stays.len() as u32,
        average_sitting: (seconds / stays.len().max(1) as u64) as u32,
        longest_sitting: stays.iter().map(|s| s.seconds).max().unwrap_or(0),
        active_days: days.len() as u32,
        pages_per_minute: if seconds == 0 {
            0.
        } else {
            pages as f32 * 60. / seconds as f32
        },
    })
}
fn volumes(db: &Connection, chapters: &HashSet<ChapterId>) -> Result<u32> {
    if chapters.is_empty() {
        return Ok(0);
    }
    row::count(
        db,
        "SELECT count(*) FROM (SELECT DISTINCT manga,volume FROM chapter
           WHERE id IN (SELECT value FROM json_each(?)) AND volume IS NOT NULL) v
         WHERE NOT EXISTS(SELECT 1 FROM chapter x INDEXED BY chapter_volume
           WHERE x.manga=v.manga AND x.volume=v.volume AND x.volume IS NOT NULL AND NOT x.finished)",
        [row::json_ids(chapters.iter().map(|c| c.0))],
    )
}

/// One entry per day from `from` to `to`, quiet ones included.
fn activity(rows: &[Read], zone: &Zone, from: Day, to: Day) -> Vec<ActivityDay> {
    let mut days: Vec<ActivityDay> = (from.0..=to.0)
        .map(|d| ActivityDay {
            day: Day(d),
            seconds: 0,
            pages: 0,
            chapters: 0,
            intensity: 0,
        })
        .collect();
    let mut finished = Finished::default();
    for r in rows {
        let new = finished.add(r);
        let place = usize::try_from(zone.day(r.started).0 - from.0).ok();
        if let Some(d) = place.and_then(|i| days.get_mut(i)) {
            d.seconds += u64::from(r.seconds);
            d.pages += r.pages;
            d.chapters += u32::from(new);
        }
    }
    let mut active: Vec<u64> = days.iter().map(|d| d.seconds).filter(|s| *s > 0).collect();
    active.sort_unstable();
    for d in &mut days {
        if d.seconds > 0 {
            let below = active.partition_point(|s| *s < d.seconds);
            d.intensity = 1 + (below * 4 / active.len()).min(3) as u8;
        }
    }
    days
}
fn spans(rows: &[Read], zone: &Zone, monthly: bool) -> Vec<Span> {
    let mut map: BTreeMap<(i32, u32), Span> = BTreeMap::new();
    let mut finished = Finished::default();
    for r in rows {
        let (year, month, _) = zone.day(r.started).civil();
        let month = if monthly { month } else { 0 };
        let new = finished.add(r);
        let s = map.entry((year, month)).or_insert(Span {
            year,
            month,
            ..Span::default()
        });
        s.seconds += u64::from(r.seconds);
        s.pages += u64::from(r.pages);
        s.chapters += u32::from(new);
    }
    map.into_values().collect()
}
fn streaks(days: &BTreeSet<Day>, today: Day) -> Streaks {
    let mut out = Streaks::default();
    let mut run = 0;
    let mut before: Option<Day> = None;
    for &day in days {
        run = if before == Some(day.plus(-1)) {
            run + 1
        } else {
            1
        };
        before = Some(day);
        if run > out.longest {
            out.longest = run;
            out.longest_from = Some(day.plus(1 - run as i32));
            out.longest_to = Some(day);
        }
    }
    if before.is_some_and(|last| last >= today.plus(-1)) {
        out.current = run;
    }
    out
}
fn reading_days(db: &Connection, zone: &Zone) -> Result<BTreeSet<Day>> {
    Ok(row::collect(db, "SELECT started FROM session", [], |r| {
        r.get(0).map(Timestamp)
    })?
    .into_iter()
    .map(|t| zone.day(t))
    .collect())
}

/// Facts about the titles that appear among the rows.
struct Known {
    titles: HashMap<MangaId, (String, i64)>,
    genres: HashMap<MangaId, Vec<String>>,
    authors: HashMap<MangaId, Vec<String>>,
    artists: HashMap<MangaId, Vec<String>>,
    sources: HashMap<SourceId, String>,
}
impl Known {
    fn load(db: &Connection, rows: &[Read]) -> Result<Self> {
        let ids: HashSet<i64> = rows
            .iter()
            .filter_map(|r| match r.who {
                Who::Known(id) => Some(id.0),
                Who::Gone(_) => None,
            })
            .collect();
        let ids = row::json_ids(ids);
        let names = |sql: &str| -> Result<HashMap<MangaId, Vec<String>>> {
            let mut map: HashMap<MangaId, Vec<String>> = HashMap::new();
            for (id, name) in
                row::collect(db, sql, [&ids], |r| Ok((MangaId(r.get(0)?), r.get(1)?)))?
            {
                map.entry(id).or_default().push(name);
            }
            Ok(map)
        };
        Ok(Self {
            titles: row::collect(
                db,
                "SELECT id,title,cover_revision FROM manga WHERE id IN (SELECT value FROM json_each(?))",
                [&ids],
                |r| Ok((MangaId(r.get(0)?), (r.get(1)?, r.get(2)?))),
            )?
            .into_iter()
            .collect(),
            genres: names("SELECT manga,genre FROM manga_genre WHERE manga IN (SELECT value FROM json_each(?))")?,
            authors: names(
                "SELECT manga,name FROM manga_person WHERE role=0 AND manga IN (SELECT value FROM json_each(?))",
            )?,
            artists: names(
                "SELECT manga,name FROM manga_person WHERE role=1 AND manga IN (SELECT value FROM json_each(?))",
            )?,
            sources: row::collect(db, "SELECT id,name FROM source", [], |r| Ok((SourceId(r.get(0)?), r.get(1)?)))?
                .into_iter()
                .collect(),
        })
    }
    fn blank(&self, who: &Who) -> TitleTime {
        let (manga, title, cover_revision) = match who {
            Who::Known(id) => {
                let (title, revision) = self.titles.get(id).cloned().unwrap_or_default();
                (Some(*id), title, revision)
            }
            Who::Gone(title) => (None, title.clone(), 0),
        };
        TitleTime {
            manga,
            title,
            cover_revision,
            seconds: 0,
            pages: 0,
            chapters: 0,
        }
    }
    /// Time per title, most read first.
    fn titles<'a>(&self, rows: impl Iterator<Item = &'a Read>) -> Vec<TitleTime> {
        let mut map: HashMap<&Who, (TitleTime, Finished)> = HashMap::new();
        for r in rows {
            let (t, finished) = map
                .entry(&r.who)
                .or_insert_with(|| (self.blank(&r.who), Finished::default()));
            t.seconds += u64::from(r.seconds);
            t.pages += u64::from(r.pages);
            t.chapters += u32::from(finished.add(r));
        }
        let mut out: Vec<_> = map.into_values().map(|(t, _)| t).collect();
        out.sort_by(|a, b| {
            b.seconds
                .cmp(&a.seconds)
                .then_with(|| a.title.cmp(&b.title))
                .then(a.manga.cmp(&b.manga))
        });
        out
    }
    fn shares(&self, times: &[TitleTime], names: &HashMap<MangaId, Vec<String>>) -> Vec<Share> {
        let mut map: HashMap<String, Share> = HashMap::new();
        for t in times {
            for name in t.manga.and_then(|id| names.get(&id)).into_iter().flatten() {
                add(&mut map, name, name, t.seconds, 1);
            }
        }
        top(map)
    }
    fn sources(&self, rows: &[Read]) -> Vec<Share> {
        let mut map: HashMap<String, Share> = HashMap::new();
        let mut seen = HashSet::new();
        for r in rows {
            let key = if r.source.is_local() {
                String::new()
            } else {
                r.source.to_string()
            };
            let label = self.sources.get(&r.source).map_or("", String::as_str);
            let new = seen.insert((r.source, &r.who));
            add(&mut map, &key, label, u64::from(r.seconds), u32::from(new));
        }
        top(map)
    }
}
fn languages(rows: &[Read]) -> Vec<Share> {
    let mut map: HashMap<String, Share> = HashMap::new();
    let mut seen = HashSet::new();
    for r in rows {
        let key = r.language.as_deref().unwrap_or_default();
        let new = seen.insert((key, &r.who));
        add(&mut map, key, key, u64::from(r.seconds), u32::from(new));
    }
    top(map)
}
fn add(map: &mut HashMap<String, Share>, key: &str, label: &str, seconds: u64, titles: u32) {
    let share = map.entry(key.to_lowercase()).or_insert_with(|| Share {
        key: key.to_owned(),
        label: label.to_owned(),
        seconds: 0,
        titles: 0,
    });
    share.seconds += seconds;
    share.titles += titles;
}
fn top(map: HashMap<String, Share>) -> Vec<Share> {
    let mut out: Vec<_> = map.into_values().collect();
    out.sort_by(|a, b| b.seconds.cmp(&a.seconds).then_with(|| a.key.cmp(&b.key)));
    out.truncate(TOP);
    out
}

fn completion(db: &Connection) -> Result<Completion> {
    let mut out = Completion::default();
    let rows = row::collect(
        db,
        "SELECT m.state,count(*),sum(t.total>0 AND t.unread=0),sum(t.total=t.unread AND t.visited IS NULL),
           sum(t.total),sum(t.total-t.unread)
         FROM manga m JOIN manga_stat t ON t.manga=m.id WHERE m.favorite=1 GROUP BY m.state",
        [],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                [r.get::<_, u32>(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?],
            ))
        },
    )?;
    for (state, [titles, finished, untouched, chapters, read]) in rows {
        out.titles += titles;
        out.finished += finished;
        out.untouched += untouched;
        out.chapters += chapters;
        out.read += read;
        out.states[ReadingState::from_code(state).code() as usize] += titles;
    }
    Ok(out)
}

fn measure(unit: GoalUnit, rows: &[Read]) -> u32 {
    match unit {
        GoalUnit::Pages => rows.iter().map(|r| r.pages).sum(),
        GoalUnit::Minutes => (rows.iter().map(|r| u64::from(r.seconds)).sum::<u64>() / 60) as u32,
        GoalUnit::Chapters => {
            let mut finished = Finished::default();
            for r in rows {
                finished.add(r);
            }
            finished.len()
        }
    }
}

const STEPS: [(MilestoneKind, &[u32]); 5] = [
    (
        MilestoneKind::Hours,
        &[1, 10, 50, 100, 250, 500, 1000, 2500, 5000, 10_000],
    ),
    (
        MilestoneKind::Pages,
        &[100, 1000, 5000, 10_000, 50_000, 100_000, 500_000, 1_000_000],
    ),
    (
        MilestoneKind::Chapters,
        &[1, 10, 50, 100, 500, 1000, 5000, 10_000, 50_000, 100_000],
    ),
    (
        MilestoneKind::Titles,
        &[1, 5, 10, 25, 50, 100, 250, 500, 1000],
    ),
    (
        MilestoneKind::Streak,
        &[3, 7, 14, 30, 60, 100, 200, 365, 730, 1000],
    ),
];

/// When the last chapter of each title with nothing left was read, oldest first.
fn completions(db: &Connection) -> Result<Vec<(MangaId, Timestamp)>> {
    row::collect(
        db,
        "SELECT s.manga,max(s.started) AS at FROM session s JOIN manga_stat t ON t.manga=s.manga
         WHERE s.completed AND t.total>0 AND t.unread=0 GROUP BY s.manga ORDER BY at",
        [],
        |r| Ok((MangaId(r.get(0)?), Timestamp(r.get(1)?))),
    )
}

impl Library {
    pub fn statistics(&self, range: StatsRange, zone: &Zone) -> Result<Statistics> {
        self.read(|db| {
            let (from, to) = range.bounds(zone);
            let rows = load(db, from, to, None)?;
            let known = Known::load(db, &rows)?;
            let mut by_hour = [0; 24];
            let mut by_weekday = [0; 7];
            for r in &rows {
                by_hour[zone.hour(r.started)] += u64::from(r.seconds);
                by_weekday[zone.day(r.started).weekday() as usize] += u64::from(r.seconds);
            }
            let today = zone.today();
            let by_day = match (rows.first(), rows.last()) {
                (Some(first), Some(last)) => {
                    let last = zone.day(last.started);
                    let end = range.to.map_or(today, |to| to.min(today)).max(last);
                    activity(&rows, zone, zone.day(first.started), end)
                }
                _ => Vec::new(),
            };
            let times = known.titles(rows.iter());
            Ok(Statistics {
                totals: totals(db, &rows, zone)?,
                before: match range.before() {
                    Some(before) => {
                        let (from, to) = before.bounds(zone);
                        Some(totals(db, &load(db, from, to, None)?, zone)?)
                    }
                    None => None,
                },
                by_hour,
                by_weekday,
                by_day,
                by_month: spans(&rows, zone, true),
                by_year: spans(&rows, zone, false),
                genres: known.shares(&times, &known.genres),
                authors: known.shares(&times, &known.authors),
                artists: known.shares(&times, &known.artists),
                sources: known.sources(&rows),
                languages: languages(&rows),
                titles: times.into_iter().take(TOP).collect(),
                completion: completion(db)?,
                streaks: streaks(&reading_days(db, zone)?, today),
            })
        })
    }
    /// The calendar of reading alone, one entry for each day asked for.
    pub fn activity(&self, from: Day, to: Day, zone: &Zone) -> Result<Vec<ActivityDay>> {
        let to = to.min(from.plus(20_000));
        self.read(|db| {
            let (start, end) = StatsRange::days(from, to).bounds(zone);
            Ok(activity(&load(db, start, end, None)?, zone, from, to))
        })
    }
    pub fn title_time(&self, id: MangaId, zone: &Zone) -> Result<WorkTime> {
        self.fresh(|db| {
            let rows = load(db, i64::MIN, i64::MAX, Some(id))?;
            let mut chapters: HashMap<ChapterId, u64> = HashMap::new();
            for r in &rows {
                if let Some(c) = r.chapter {
                    *chapters.entry(c).or_default() += u64::from(r.seconds);
                }
            }
            let list = row::load_chapters(db, id)?;
            let mut volumes: Vec<(Option<f64>, u64)> = Vec::new();
            let mut ordered = Vec::with_capacity(chapters.len());
            for c in list.iter().rev() {
                let Some(seconds) = chapters.get(&c.id) else {
                    continue;
                };
                ordered.push((c.id, *seconds));
                match volumes.iter_mut().find(|(v, _)| *v == c.volume) {
                    Some((_, sum)) => *sum += seconds,
                    None => volumes.push((c.volume, *seconds)),
                }
            }
            volumes.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let read: Vec<u64> = list
                .iter()
                .filter(|c| c.finished)
                .filter_map(|c| chapters.get(&c.id))
                .copied()
                .collect();
            let unread = list.iter().filter(|c| !c.finished).count() as u64;
            Ok(WorkTime {
                totals: totals(db, &rows, zone)?,
                volumes,
                chapters: ordered,
                first: rows.first().map(|r| r.started),
                last: rows.last().map(|r| r.started),
                left: (!read.is_empty() && unread > 0)
                    .then(|| read.iter().sum::<u64>() / read.len() as u64 * unread),
            })
        })
    }

    pub fn goals(&self) -> Result<Vec<Goal>> {
        Ok(self.0.db.get(GOALS)?.unwrap_or_default())
    }
    /// One goal per unit and period; a target of zero takes it away.
    pub fn set_goals(&self, goals: &[Goal]) -> Result<()> {
        let mut kept: Vec<Goal> = Vec::new();
        for goal in goals {
            kept.retain(|g| (g.unit, g.period) != (goal.unit, goal.period));
            if goal.target > 0 {
                kept.push(*goal);
            }
        }
        self.0.db.set(GOALS, &kept)?;
        self.emit(Event::Settings);
        Ok(())
    }
    pub fn goal_progress(&self, zone: &Zone) -> Result<Vec<GoalProgress>> {
        let goals = self.goals()?;
        let today = zone.today();
        self.read(|db| {
            goals
                .into_iter()
                .map(|goal| {
                    let (from, to) = match goal.period {
                        GoalPeriod::Day => (today, today),
                        GoalPeriod::Week => {
                            let monday = today.plus(-(today.weekday() as i32));
                            (monday, monday.plus(6))
                        }
                        GoalPeriod::Year => {
                            let (year, ..) = today.civil();
                            (Day::from_civil(year, 1, 1), Day::from_civil(year, 12, 31))
                        }
                    };
                    let (start, end) = StatsRange::days(from, to).bounds(zone);
                    let done = measure(goal.unit, &load(db, start, end, None)?);
                    Ok(GoalProgress {
                        goal,
                        done,
                        fraction: done as f32 / goal.target.max(1) as f32,
                        from,
                        to,
                    })
                })
                .collect()
        })
    }

    /// Milestones already passed with their day, and the next one of each kind.
    pub fn milestones(&self, zone: &Zone) -> Result<Vec<Milestone>> {
        self.read(|db| {
            let rows = load(db, i64::MIN, i64::MAX, None)?;
            let ends = completions(db)?;
            let mut out = Vec::new();
            for (kind, steps) in STEPS {
                let mut steps = steps.iter().copied().peekable();
                let mut current = 0;
                let mut reach = |value: u32, day: Day| {
                    current = current.max(value);
                    while let Some(step) = steps.next_if(|s| *s <= value) {
                        out.push(Milestone {
                            kind,
                            value: step,
                            reached: Some(day),
                            current: value,
                        });
                    }
                };
                match kind {
                    MilestoneKind::Hours | MilestoneKind::Pages => {
                        let mut sum = 0u64;
                        for r in &rows {
                            sum += u64::from(if kind == MilestoneKind::Hours {
                                r.seconds
                            } else {
                                r.pages
                            });
                            let value = if kind == MilestoneKind::Hours {
                                sum / 3600
                            } else {
                                sum
                            };
                            reach(value.min(u32::MAX.into()) as u32, zone.day(r.started));
                        }
                    }
                    MilestoneKind::Chapters => {
                        let mut finished = Finished::default();
                        for r in &rows {
                            if finished.add(r) {
                                reach(finished.len(), zone.day(r.started));
                            }
                        }
                    }
                    MilestoneKind::Titles => {
                        for (n, (_, at)) in ends.iter().enumerate() {
                            reach(n as u32 + 1, zone.day(*at));
                        }
                    }
                    MilestoneKind::Streak => {
                        let days: BTreeSet<Day> =
                            rows.iter().map(|r| zone.day(r.started)).collect();
                        let mut run = 0;
                        let mut before = None;
                        for day in days {
                            run = if before == Some(day.plus(-1)) {
                                run + 1
                            } else {
                                1
                            };
                            before = Some(day);
                            reach(run, day);
                        }
                    }
                }
                if let Some(next) = steps.next() {
                    out.push(Milestone {
                        kind,
                        value: next,
                        reached: None,
                        current,
                    });
                }
            }
            Ok(out)
        })
    }

    pub fn year_review(&self, year: i32, zone: &Zone) -> Result<YearReview> {
        self.read(|db| {
            let range = StatsRange::year(year);
            let (from, to) = range.bounds(zone);
            let rows = load(db, from, to, None)?;
            let known = Known::load(db, &rows)?;
            let times = known.titles(rows.iter());
            let days = activity(&rows, zone, Day::from_civil(year, 1, 1), Day::from_civil(year, 12, 31));
            let found = spans(&rows, zone, true);
            let months: Vec<Span> = (1..=12)
                .map(|month| {
                    found.iter().find(|s| s.month == month).copied().unwrap_or(Span { year, month, ..Span::default() })
                })
                .collect();
            let mut hours = [0u64; 24];
            let mut weekdays = [0u64; 7];
            let mut binges: HashMap<(Day, &Who), Vec<&Read>> = HashMap::new();
            for r in &rows {
                let day = zone.day(r.started);
                hours[zone.hour(r.started)] += u64::from(r.seconds);
                weekdays[day.weekday() as usize] += u64::from(r.seconds);
                binges.entry((day, &r.who)).or_default().push(r);
            }
            let most = |list: &[u64]| {
                let best = (0..list.len()).rev().max_by_key(|i| list[*i])?;
                (list[best] > 0).then_some(best as u8)
            };
            let binge = binges
                .into_iter()
                .map(|((day, _), rows)| (day, known.titles(rows.into_iter())))
                .filter_map(|(day, mut titles)| Some(Binge { day, title: titles.pop()? }))
                .filter(|b| b.title.chapters > 1)
                .max_by_key(|b| (b.title.chapters, b.title.seconds, std::cmp::Reverse(b.day)));
            let longest = sittings(&rows).into_iter().max_by_key(|s| s.seconds).map(|s| Sitting {
                started: s.started,
                seconds: s.seconds,
                title: known.titles(rows[s.first..s.end].iter()).swap_remove(0).title,
            });
            let before = StatsRange::year(year - 1).bounds(zone);
            let ended: HashSet<MangaId> = completions(db)?
                .into_iter()
                .filter(|(_, at)| (from..to).contains(&at.0))
                .map(|(id, _)| id)
                .collect();
            let whole = |who: &Who| times.iter().find(|t| known.blank(who).title == t.title && match who {
                Who::Known(id) => t.manga == Some(*id),
                Who::Gone(_) => t.manga.is_none(),
            }).cloned();
            Ok(YearReview {
                year,
                totals: totals(db, &rows, zone)?,
                before: totals(db, &load(db, before.0, before.1, None)?, zone)?,
                busiest_day: days.iter().filter(|d| d.seconds > 0).max_by_key(|d| d.seconds).copied(),
                busiest_month: months.iter().filter(|m| m.seconds > 0).max_by_key(|m| m.seconds).copied(),
                favourite_hour: most(&hours),
                favourite_weekday: most(&weekdays),
                parts_of_day: [0, 6, 12, 18].map(|h| hours[h..h + 6].iter().sum()),
                longest_sitting: longest,
                binge,
                streaks: streaks(&rows.iter().map(|r| zone.day(r.started)).collect(), zone.today()),
                first: rows.first().and_then(|r| whole(&r.who)),
                last: rows.last().and_then(|r| whole(&r.who)),
                discovered: row::count(
                    db,
                    "SELECT count(*) FROM (SELECT min(started) AS at FROM session GROUP BY coalesce(manga,title))
                     WHERE at>=? AND at<?",
                    [from, to],
                )?,
                added: row::count(db, "SELECT count(*) FROM manga WHERE added>=? AND added<?", [from, to])?,
                completed: times.iter().filter(|t| t.manga.is_some_and(|id| ended.contains(&id))).cloned().collect(),
                genres: known.shares(&times, &known.genres),
                authors: known.shares(&times, &known.authors),
                artists: known.shares(&times, &known.artists),
                sources: known.sources(&rows),
                languages: languages(&rows),
                titles: times.into_iter().take(TOP).collect(),
                months,
                days,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mark, SessionRecord, testing::*};
    use proptest::prelude::*;

    fn at(day: Day, hour: i64, minute: i64) -> Timestamp {
        Timestamp(day.start(0).0 + hour * 3600 + minute * 60)
    }
    struct Shelf {
        t: Fixture,
        a: MangaId,
        b: MangaId,
        ca: Vec<ChapterId>,
        cb: Vec<ChapterId>,
    }
    fn shelf() -> Shelf {
        let t = Fixture::new();
        let a = t.title_at("/a", "Alpha", &["3", "2", "1"]);
        let b = t.title_at("/b", "Beta", &["2", "1"]);
        t.lib
            .edit(
                a,
                vec![
                    crate::FieldEdit::Genres(vec!["Drama".into(), "Action".into()]),
                    crate::FieldEdit::Author(Some("Anna Uno".into())),
                ],
            )
            .unwrap();
        t.lib
            .edit(b, vec![crate::FieldEdit::Genres(vec!["drama".into()])])
            .unwrap();
        let ids = |m| {
            t.lib
                .chapters(m)
                .unwrap()
                .iter()
                .rev()
                .map(|c| c.id)
                .collect::<Vec<_>>()
        };
        let (ca, cb) = (ids(a), ids(b));
        Shelf { t, a, b, ca, cb }
    }
    impl Shelf {
        fn read(
            &self,
            manga: MangaId,
            chapter: ChapterId,
            started: Timestamp,
            minutes: u32,
            completed: bool,
        ) {
            self.t
                .lib
                .save_session(&SessionRecord {
                    manga,
                    chapter,
                    started,
                    seconds: minutes * 60,
                    pages: minutes * 2,
                    completed,
                })
                .unwrap();
            if completed {
                self.t.lib.mark(&[chapter], Mark::Read).unwrap();
            }
        }
    }

    #[test]
    fn a_week_of_reading() {
        let s = shelf();
        let zone = Zone::fixed(0);
        let monday = Day::from_civil(2026, 3, 2);
        s.read(s.a, s.ca[0], at(monday, 21, 0), 10, true);
        // Two minutes later: the same sitting.
        s.read(s.a, s.ca[1], at(monday, 21, 12), 20, true);
        s.read(s.b, s.cb[0], at(monday.plus(1), 8, 0), 5, false);
        s.read(s.a, s.ca[2], at(monday.plus(3), 21, 0), 25, true);
        // The week before.
        s.read(s.b, s.cb[0], at(monday.plus(-3), 21, 0), 30, false);
        let stats =
            s.t.lib
                .statistics(StatsRange::days(monday, monday.plus(6)), &zone)
                .unwrap();
        assert_eq!(
            stats.totals,
            Totals {
                seconds: 3600,
                pages: 120,
                chapters: 3,
                volumes: 0,
                titles: 2,
                sittings: 3,
                average_sitting: 1200,
                longest_sitting: 1800,
                active_days: 3,
                pages_per_minute: 2.,
            }
        );
        assert_eq!(stats.before.unwrap().seconds, 1800);
        assert_eq!((stats.by_hour[21], stats.by_hour[8]), (3300, 300));
        assert_eq!(stats.by_weekday, [1800, 300, 0, 1500, 0, 0, 0]);
        assert_eq!(stats.by_day.len(), 7);
        assert_eq!(
            stats.by_day.iter().map(|d| d.intensity).collect::<Vec<_>>(),
            [3, 1, 0, 2, 0, 0, 0]
        );
        assert_eq!(
            (
                stats.titles[0].manga,
                stats.titles[0].seconds,
                stats.titles[0].chapters
            ),
            (Some(s.a), 3300, 3)
        );
        assert_eq!(
            (
                stats.genres[0].label.to_lowercase().as_str(),
                stats.genres[0].seconds,
                stats.genres[0].titles
            ),
            ("drama", 3600, 2)
        );
        assert_eq!(
            (stats.genres[1].label.as_str(), stats.genres[1].seconds),
            ("Action", 3300)
        );
        assert_eq!(stats.authors[0].key, "Anna Uno");
        assert_eq!(
            (
                stats.sources[0].key.as_str(),
                stats.sources[0].label.as_str()
            ),
            ("7", "Source 7")
        );
        assert_eq!(stats.languages[0].key, "en");
        assert_eq!(
            (
                stats.completion.titles,
                stats.completion.finished,
                stats.completion.read
            ),
            (2, 1, 3)
        );
        assert_eq!(
            (stats.streaks.longest, stats.streaks.longest_from),
            (2, Some(monday))
        );
        assert_eq!(
            stats.by_month,
            [Span {
                year: 2026,
                month: 3,
                seconds: 3600,
                pages: 120,
                chapters: 3
            }]
        );

        let time = s.t.lib.title_time(s.a, &zone).unwrap();
        assert_eq!(
            time.chapters,
            [(s.ca[0], 600), (s.ca[1], 1200), (s.ca[2], 1500)]
        );
        assert_eq!(
            (time.volumes.clone(), time.left),
            (vec![(None, 3300)], None)
        );
        // Nothing of Beta was finished, so there is no pace to go by.
        assert_eq!(s.t.lib.title_time(s.b, &zone).unwrap().left, None);
    }

    #[test]
    fn removed_titles_stay_in_the_sums() {
        let s = shelf();
        let zone = Zone::fixed(0);
        let day = Day::from_civil(2026, 3, 2);
        s.read(s.a, s.ca[0], at(day, 10, 0), 10, true);
        s.read(s.b, s.cb[0], at(day, 12, 0), 5, true);
        s.t.lib
            .database()
            .write(|tx| crate::titles::delete(tx, s.a))
            .unwrap();
        let stats = s.t.lib.statistics(StatsRange::default(), &zone).unwrap();
        assert_eq!(
            (
                stats.totals.seconds,
                stats.totals.chapters,
                stats.totals.titles
            ),
            (900, 2, 2)
        );
        assert_eq!(
            (stats.titles[0].manga, stats.titles[0].title.as_str()),
            (None, "Alpha")
        );
        assert!(stats.before.is_none());
    }

    #[test]
    fn midnight_depends_on_where_you_are() {
        let s = shelf();
        let day = Day::from_civil(2026, 1, 1);
        s.read(s.a, s.ca[0], Timestamp(day.start(0).0 - 1800), 10, true);
        assert_eq!(
            s.t.lib
                .year_review(2025, &Zone::fixed(0))
                .unwrap()
                .totals
                .chapters,
            1
        );
        assert_eq!(
            s.t.lib
                .year_review(2025, &Zone::fixed(3600))
                .unwrap()
                .totals
                .chapters,
            0
        );
        let review = s.t.lib.year_review(2026, &Zone::fixed(3600)).unwrap();
        assert_eq!(
            (
                review.totals.chapters,
                review.favourite_hour,
                review.days[0].seconds
            ),
            (1, Some(0), 600)
        );
    }

    #[test]
    fn goals_and_milestones() {
        let s = shelf();
        let zone = Zone::fixed(0);
        let today = zone.today();
        let goal = |unit, period, target| Goal {
            unit,
            period,
            target,
        };
        s.t.lib
            .set_goals(&[
                goal(GoalUnit::Minutes, GoalPeriod::Day, 5),
                goal(GoalUnit::Minutes, GoalPeriod::Day, 20),
                goal(GoalUnit::Chapters, GoalPeriod::Week, 4),
                goal(GoalUnit::Pages, GoalPeriod::Year, 0),
            ])
            .unwrap();
        for back in (0..3).rev() {
            s.read(
                s.a,
                s.ca[2 - back as usize],
                at(today.plus(-back), 0, 0),
                10,
                true,
            );
        }
        let progress = s.t.lib.goal_progress(&zone).unwrap();
        assert_eq!(progress.len(), 2);
        assert_eq!((progress[0].done, progress[0].fraction), (10, 0.5));
        assert_eq!(progress[1].done, today.weekday().min(2) + 1);
        assert_eq!(progress[1].from.weekday(), 0);
        let list = s.t.lib.milestones(&zone).unwrap();
        let find = |kind, value| {
            list.iter()
                .find(|m| m.kind == kind && m.value == value)
                .copied()
                .unwrap()
        };
        assert_eq!(
            find(MilestoneKind::Chapters, 1).reached,
            Some(today.plus(-2))
        );
        assert_eq!(find(MilestoneKind::Streak, 3).reached, Some(today));
        assert_eq!(find(MilestoneKind::Titles, 1).reached, Some(today));
        let next = find(MilestoneKind::Chapters, 10);
        assert_eq!((next.reached, next.current), (None, 3));
        assert_eq!(
            s.t.lib
                .statistics(StatsRange::default(), &zone)
                .unwrap()
                .streaks
                .current,
            3
        );
    }

    #[test]
    fn a_year_told_back() {
        let s = shelf();
        let zone = Zone::fixed(0);
        let march = Day::from_civil(2025, 3, 10);
        s.read(
            s.b,
            s.cb[0],
            at(Day::from_civil(2024, 12, 1), 9, 0),
            10,
            true,
        );
        s.read(s.a, s.ca[0], at(march, 22, 0), 30, true);
        s.read(s.a, s.ca[1], at(march, 22, 31), 30, true);
        s.read(s.a, s.ca[2], at(march.plus(40), 7, 0), 10, true);
        s.read(s.b, s.cb[0], at(march.plus(41), 7, 0), 5, false);
        let y = s.t.lib.year_review(2025, &zone).unwrap();
        assert_eq!(
            (y.totals.seconds, y.totals.chapters, y.before.seconds),
            (75 * 60, 3, 600)
        );
        assert_eq!((y.months.len(), y.days.len()), (12, 365));
        assert_eq!(
            (y.busiest_day.unwrap().day, y.busiest_month.unwrap().month),
            (march, 3)
        );
        assert_eq!((y.favourite_hour, y.favourite_weekday), (Some(22), Some(0)));
        assert_eq!(y.parts_of_day, [0, 900, 0, 3600]);
        let sitting = y.longest_sitting.unwrap();
        assert_eq!((sitting.seconds, sitting.title.as_str()), (3600, "Alpha"));
        let binge = y.binge.unwrap();
        assert_eq!(
            (binge.day, binge.title.chapters, binge.title.manga),
            (march, 2, Some(s.a))
        );
        assert_eq!(
            (y.first.unwrap().manga, y.last.unwrap().manga),
            (Some(s.a), Some(s.b))
        );
        assert_eq!((y.discovered, y.streaks.longest), (1, 2));
        assert_eq!(
            y.completed.iter().map(|t| t.manga).collect::<Vec<_>>(),
            [Some(s.a)]
        );
        let empty = s.t.lib.year_review(1999, &zone).unwrap();
        assert_eq!(
            (empty.totals, empty.favourite_hour, empty.busiest_day),
            (Totals::default(), None, None)
        );
    }

    proptest! {
        #[test]
        fn streaks_match_a_plain_count(days in prop::collection::btree_set(0..60i32, 0..40), today in 0..62i32) {
            let set: BTreeSet<Day> = days.iter().copied().map(Day).filter(|d| d.0 <= today).collect();
            let s = streaks(&set, Day(today));
            let run_to = |end: i32| (0..).take_while(|n| set.contains(&Day(end - n))).count() as u32;
            prop_assert_eq!(s.longest, set.iter().map(|d| run_to(d.0)).max().unwrap_or(0));
            prop_assert_eq!(s.current, if set.contains(&Day(today)) { run_to(today) } else { run_to(today - 1) });
        }
    }
}
