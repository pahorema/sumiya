//! Reading over time, as the statistics page and the review of a year show it. Nothing of
//! this leaves the computer unless the reader saves it to a file.
use crate::App;
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::Write,
    path::{Path, PathBuf},
};
use sumiya_core::{Context, Ctl, Day, ErrorKind, MangaId, Priority, Result, Timestamp};
use sumiya_database::{Connection, params};
use sumiya_library::{
    ActivityDay, Binge, Goal, GoalProgress, Library, Milestone, Share, Span, Statistics,
    StatsRange, Streaks, TitleTime, Totals, Zone,
};

/// Pieces of reading closer than this belong to one sitting, as in the totals.
const PAUSE: i64 = 5 * 60;
/// Chapters of one title in one day that make a binge.
const BINGE: u32 = 4;
const LATEST: usize = 60;

/// A stretch of reading without a real pause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sitting {
    pub started: Timestamp,
    pub seconds: u64,
    pub pages: u32,
    /// Chapters that came to their end.
    pub finished: u32,
    /// The title that took most of it, and how many others there were.
    pub manga: Option<MangaId>,
    pub title: String,
    pub cover_revision: i64,
    pub others: u32,
}

/// Everything on the statistics page for one stretch of time.
#[derive(Clone, Debug)]
pub struct Dashboard {
    pub range: StatsRange,
    /// The first day with any reading at all.
    pub first: Option<Day>,
    pub stats: Statistics,
    /// The year up to the end of the stretch, from a Monday on.
    pub year: Vec<ActivityDay>,
    /// Seconds by day of the week, Monday first, and by hour.
    pub hours: [[u64; 24]; 7],
    /// Latest first.
    pub sittings: Vec<Sitting>,
    pub binges: Vec<Binge>,
    pub goals: Vec<GoalProgress>,
    pub milestones: Vec<Milestone>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Period {
    Year(i32),
    /// Year and month, from 1.
    Month(i32, u32),
}
impl Period {
    pub fn days(self) -> (Day, Day) {
        match self {
            Self::Year(y) => (Day::from_civil(y, 1, 1), Day::from_civil(y, 12, 31)),
            Self::Month(y, m) => {
                let next = if m == 12 {
                    Day::from_civil(y + 1, 1, 1)
                } else {
                    Day::from_civil(y, m + 1, 1)
                };
                (Day::from_civil(y, m, 1), next.plus(-1))
            }
        }
    }
    pub fn previous(self) -> Self {
        match self {
            Self::Year(y) => Self::Year(y - 1),
            Self::Month(y, 1) => Self::Month(y - 1, 12),
            Self::Month(y, m) => Self::Month(y, m - 1),
        }
    }
    fn comparison(self, today: Day) -> (Day, Day) {
        let (from, to) = self.days();
        let (start, end) = self.previous().days();
        if (from..to).contains(&today) {
            (start, end.min(start.plus(today.0 - from.0)))
        } else {
            (start, end)
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Year(y) => Self::Year(y + 1),
            Self::Month(y, 12) => Self::Month(y + 1, 1),
            Self::Month(y, m) => Self::Month(y, m + 1),
        }
    }
    pub fn of(day: Day, monthly: bool) -> Self {
        let (y, m, _) = day.civil();
        if monthly {
            Self::Month(y, m)
        } else {
            Self::Year(y)
        }
    }
}

/// A year or a month told back to the reader.
#[derive(Clone, Debug)]
pub struct Review {
    pub period: Period,
    pub totals: Totals,
    /// The year or the month before.
    pub before: Totals,
    /// Every day of the period.
    pub days: Vec<ActivityDay>,
    /// For a year, always twelve.
    pub months: Vec<Span>,
    pub hours: [u64; 24],
    pub weekdays: [u64; 7],
    pub titles: Vec<TitleTime>,
    pub genres: Vec<Share>,
    pub authors: Vec<Share>,
    pub busiest_day: Option<ActivityDay>,
    pub busiest_month: Option<Span>,
    pub longest: Option<Sitting>,
    pub binge: Option<Binge>,
    /// The longest run of days inside the period.
    pub streak: Streaks,
    /// Titles opened for the first time ever.
    pub discovered: u32,
    /// Titles whose last chapter was read in the period.
    pub completed: Vec<TitleTime>,
}
impl Review {
    /// Too little to tell anything true about someone's reading.
    pub fn is_thin(&self) -> bool {
        self.totals.active_days < 3 || self.totals.seconds < 30 * 60
    }
}

struct Row {
    manga: Option<MangaId>,
    title: String,
    cover_revision: i64,
    chapter: Option<i64>,
    started: i64,
    seconds: u32,
    pages: u32,
    completed: bool,
}
fn rows(db: &Connection, from: i64, to: i64) -> Result<Vec<Row>> {
    let mut stmt = db.prepare_cached(
        "SELECT s.manga,coalesce(m.title,s.title),coalesce(m.cover_revision,0),s.chapter,s.started,s.seconds,s.pages,
           s.completed
         FROM session s LEFT JOIN manga m ON m.id=s.manga WHERE s.started>=? AND s.started<? ORDER BY s.started,s.id",
    )?;
    let rows = stmt.query_map([from, to], |r| {
        Ok(Row {
            manga: r.get::<_, Option<i64>>(0)?.map(MangaId),
            title: r.get(1)?,
            cover_revision: r.get(2)?,
            chapter: r.get(3)?,
            started: r.get(4)?,
            seconds: r.get(5)?,
            pages: r.get(6)?,
            completed: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

fn sittings(rows: &[Row]) -> Vec<Sitting> {
    let mut groups: Vec<&[Row]> = Vec::new();
    let (mut from, mut until) = (0, i64::MIN);
    for (i, r) in rows.iter().enumerate() {
        if i > from && r.started - until > PAUSE {
            groups.push(&rows[from..i]);
            from = i;
        }
        until = until.max(r.started + i64::from(r.seconds));
    }
    if from < rows.len() {
        groups.push(&rows[from..]);
    }
    groups
        .into_iter()
        .map(|part| {
            let mut titles: Vec<(&Row, u64)> = Vec::new();
            for r in part {
                match titles
                    .iter_mut()
                    .find(|(t, _)| (t.manga, &t.title) == (r.manga, &r.title))
                {
                    Some((_, sum)) => *sum += u64::from(r.seconds),
                    None => titles.push((r, u64::from(r.seconds))),
                }
            }
            let lead = titles
                .iter()
                .rev()
                .max_by_key(|(_, s)| *s)
                .map_or(&part[0], |(r, _)| r);
            Sitting {
                started: Timestamp(part[0].started),
                seconds: part.iter().map(|r| u64::from(r.seconds)).sum(),
                pages: part.iter().map(|r| r.pages).sum(),
                finished: part.iter().filter(|r| r.completed).count() as u32,
                manga: lead.manga,
                title: lead.title.clone(),
                cover_revision: lead.cover_revision,
                others: titles.len() as u32 - 1,
            }
        })
        .collect()
}

/// Days on which many chapters of one title were read, the most first.
fn binges(rows: &[Row], zone: &Zone) -> Vec<Binge> {
    /// A title on a day, with the chapters already counted.
    type Days<'a> = HashMap<(Day, Option<MangaId>, &'a str), (TitleTime, HashSet<i64>)>;
    let mut days = Days::new();
    for r in rows {
        let day = zone.day(Timestamp(r.started));
        let (t, seen) = days.entry((day, r.manga, &r.title)).or_insert_with(|| {
            let blank = TitleTime {
                manga: r.manga,
                title: r.title.clone(),
                cover_revision: r.cover_revision,
                seconds: 0,
                pages: 0,
                chapters: 0,
            };
            (blank, HashSet::new())
        });
        t.seconds += u64::from(r.seconds);
        t.pages += u64::from(r.pages);
        if r.completed && r.chapter.is_none_or(|c| seen.insert(c)) {
            t.chapters += 1;
        }
    }
    let mut out: Vec<Binge> = days
        .into_iter()
        .filter(|(_, (t, _))| t.chapters >= BINGE)
        .map(|((day, ..), (title, _))| Binge { day, title })
        .collect();
    out.sort_by(|a, b| {
        (b.title.chapters, b.title.seconds, b.day)
            .cmp(&(a.title.chapters, a.title.seconds, a.day))
            .then_with(|| a.title.title.cmp(&b.title.title))
    });
    out
}
fn longest_run(days: &[ActivityDay]) -> Streaks {
    let mut best = Streaks::default();
    let mut run = 0;
    for d in days {
        run = if d.seconds > 0 { run + 1 } else { 0 };
        if run > best.longest {
            best.longest = run;
            best.longest_from = Some(d.day.plus(1 - run as i32));
            best.longest_to = Some(d.day);
        }
    }
    best.current = run;
    best
}

fn dashboard(library: &Library, range: StatsRange) -> Result<Dashboard> {
    let zone = Zone::local();
    let today = zone.today();
    let stats = library.statistics(range, &zone)?;
    let end = range.to.map_or(today, |to| to.min(today));
    let monday = end.plus(-(end.weekday() as i32));
    let from = range.from.map_or(i64::MIN, |d| zone.start(d).0);
    let to = range.to.map_or(i64::MAX, |d| zone.start(d.plus(1)).0);
    let (first, rows) = library.database().read(|db| {
        let first: Option<i64> =
            db.query_row("SELECT min(started) FROM session", [], |r| r.get(0))?;
        Ok((first, rows(db, from, to)?))
    })?;
    let mut hours = [[0; 24]; 7];
    for r in &rows {
        let at = Timestamp(r.started);
        hours[zone.day(at).weekday() as usize][zone.hour(at)] += u64::from(r.seconds);
    }
    let mut latest = sittings(&rows);
    latest.reverse();
    latest.truncate(LATEST);
    let mut binges = binges(&rows, &zone);
    binges.truncate(6);
    Ok(Dashboard {
        range,
        first: first.map(|t| zone.day(Timestamp(t))),
        year: library.activity(monday.plus(-52 * 7), end, &zone)?,
        hours,
        sittings: latest,
        binges,
        goals: library.goal_progress(&zone)?,
        milestones: library.milestones(&zone)?,
        stats,
    })
}

fn review(library: &Library, period: Period) -> Result<Review> {
    let zone = Zone::local();
    let (from, to) = period.days();
    let stats = library.statistics(StatsRange::days(from, to), &zone)?;
    let (a, b) = period.comparison(zone.today());
    let before = library.statistics(StatsRange::days(a, b), &zone)?.totals;
    let days = library.activity(from, to, &zone)?;
    let (start, end) = (zone.start(from).0, zone.start(to.plus(1)).0);
    let (rows, discovered, ended) = library.database().read(|db| {
        let discovered: u32 = db.query_row(
            "SELECT count(*) FROM (SELECT min(started) AS at FROM session GROUP BY coalesce(manga,title))
             WHERE at>=? AND at<?",
            params![start, end],
            |r| r.get(0),
        )?;
        let mut stmt = db.prepare_cached(
            "SELECT s.manga FROM session s JOIN manga_stat t ON t.manga=s.manga
             WHERE s.completed AND t.total>0 AND t.unread=0 GROUP BY s.manga
             HAVING max(s.started)>=? AND max(s.started)<? ORDER BY max(s.started)",
        )?;
        let ended = stmt.query_map(params![start, end], |r| r.get(0).map(MangaId))?;
        Ok((rows(db, start, end)?, discovered, ended.collect::<std::result::Result<Vec<MangaId>, _>>()?))
    })?;
    let mut times: BTreeMap<MangaId, TitleTime> = BTreeMap::new();
    for r in &rows {
        let Some(id) = r.manga.filter(|id| ended.contains(id)) else {
            continue;
        };
        let t = times.entry(id).or_insert_with(|| TitleTime {
            manga: Some(id),
            title: r.title.clone(),
            cover_revision: r.cover_revision,
            seconds: 0,
            pages: 0,
            chapters: 0,
        });
        t.seconds += u64::from(r.seconds);
        t.pages += u64::from(r.pages);
        t.chapters += u32::from(r.completed);
    }
    let mut completed: Vec<TitleTime> = times.into_values().collect();
    completed.sort_by(|a, b| {
        b.seconds
            .cmp(&a.seconds)
            .then_with(|| a.title.cmp(&b.title))
    });
    let months = match period {
        Period::Month(..) => Vec::new(),
        Period::Year(year) => (1..=12)
            .map(|month| {
                let found = stats.by_month.iter().find(|s| s.month == month).copied();
                found.unwrap_or(Span {
                    year,
                    month,
                    ..Span::default()
                })
            })
            .collect(),
    };
    Ok(Review {
        period,
        totals: stats.totals,
        before,
        busiest_day: days
            .iter()
            .filter(|d| d.seconds > 0)
            .max_by_key(|d| d.seconds)
            .copied(),
        busiest_month: months
            .iter()
            .filter(|m: &&Span| m.seconds > 0)
            .max_by_key(|m| m.seconds)
            .copied(),
        streak: longest_run(&days),
        days,
        months,
        hours: stats.by_hour,
        weekdays: stats.by_weekday,
        titles: stats.titles,
        genres: stats.genres,
        authors: stats.authors,
        longest: sittings(&rows).into_iter().max_by_key(|s| s.seconds),
        binge: binges(&rows, &zone).into_iter().next(),
        discovered,
        completed,
    })
}

/// One line of the raw data, for spreadsheets and scripts.
#[derive(Serialize)]
struct Raw {
    /// Local time with its distance from UTC.
    started: String,
    title: String,
    chapter: Option<String>,
    source: Option<String>,
    language: Option<String>,
    seconds: u32,
    pages: u32,
    completed: bool,
}
#[derive(Serialize)]
struct Everything {
    application: &'static str,
    format: u32,
    exported: String,
    sessions: Vec<Raw>,
    days: Vec<RawDay>,
    goals: Vec<Goal>,
}
#[derive(Serialize)]
struct RawDay {
    date: String,
    seconds: u64,
    pages: u32,
    chapters: u32,
}
fn iso_day(day: Day) -> String {
    let (y, m, d) = day.civil();
    format!("{y:04}-{m:02}-{d:02}")
}
fn iso(at: Timestamp, zone: &Zone) -> String {
    let offset = zone.offset(at);
    let day = at.day(offset);
    let second = (at.0 + i64::from(offset)).rem_euclid(86_400);
    let (sign, away) = if offset < 0 {
        ('-', -offset)
    } else {
        ('+', offset)
    };
    format!(
        "{}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
        iso_day(day),
        second / 3600,
        second / 60 % 60,
        second % 60,
        away / 3600,
        away / 60 % 60
    )
}
fn raw(library: &Library, zone: &Zone) -> Result<Vec<Raw>> {
    library.database().read(|db| {
        let mut stmt = db.prepare(
            "SELECT s.started,coalesce(m.title,s.title),c.title,o.name,s.language,s.seconds,s.pages,s.completed
             FROM session s LEFT JOIN manga m ON m.id=s.manga LEFT JOIN chapter c ON c.id=s.chapter
             LEFT JOIN source o ON o.id=s.source ORDER BY s.started,s.id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Raw {
                started: iso(Timestamp(r.get(0)?), zone),
                title: r.get(1)?,
                chapter: r.get(2)?,
                source: r.get(3)?,
                language: r.get(4)?,
                seconds: r.get(5)?,
                pages: r.get(6)?,
                completed: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    })
}
/// A field of a CSV file. Text a spreadsheet would run as a formula is defused.
fn cell(text: &str) -> String {
    let risky = text.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let text = if risky {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}
fn csv(rows: &[Raw]) -> String {
    // Without the mark at the start Excel misreads accents.
    let mut out =
        String::from("\u{feff}started,title,chapter,source,language,seconds,pages,completed\r\n");
    for r in rows {
        let text = |t: &Option<String>| cell(t.as_deref().unwrap_or_default());
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{}\r\n",
            r.started,
            cell(&r.title),
            text(&r.chapter),
            text(&r.source),
            text(&r.language),
            r.seconds,
            r.pages,
            r.completed
        ));
    }
    out
}
/// Write a file whole or not at all, in place of what the reader chose to replace.
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path
        .file_name()
        .or_kind(ErrorKind::Invalid, "a file without a name")?;
    let part = path.with_file_name(format!("{}.part", name.to_string_lossy()));
    let mut file = std::fs::File::create(&part)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written.and_then(|()| std::fs::rename(&part, path)) {
        let _ = std::fs::remove_file(&part);
        return Err(e.into());
    }
    Ok(())
}

impl App {
    pub async fn dashboard(&self, range: StatsRange) -> Result<Dashboard> {
        self.query(move |library| dashboard(library, range)).await
    }
    pub async fn review(&self, period: Period) -> Result<Review> {
        self.query(move |library| review(library, period)).await
    }
    /// Every stretch of reading: a table when the file ends in `.csv`, JSON with the days
    /// and the goals otherwise.
    pub async fn export_statistics(&self, path: PathBuf) -> Result<()> {
        self.query(move |library| {
            let zone = Zone::local();
            let sessions = raw(library, &zone)?;
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
            {
                return write_file(&path, csv(&sessions).as_bytes());
            }
            let days = library.statistics(StatsRange::default(), &zone)?.by_day;
            let all = Everything {
                application: "Sumiya",
                format: 1,
                exported: iso(Timestamp::now(), &zone),
                sessions,
                days: days
                    .into_iter()
                    .filter(|d| d.seconds > 0)
                    .map(|d| RawDay {
                        date: iso_day(d.day),
                        seconds: d.seconds,
                        pages: d.pages,
                        chapters: d.chapters,
                    })
                    .collect(),
                goals: library.goals()?,
            };
            let text = serde_json::to_vec_pretty(&all)
                .or_kind(ErrorKind::Internal, "statistics as JSON")?;
            write_file(&path, &text)
        })
        .await
    }
    /// Save a drawing as PNG. `pixels` are RGBA rows from the top.
    pub async fn save_picture(
        &self,
        path: PathBuf,
        size: (u32, u32),
        pixels: Vec<u8>,
    ) -> Result<()> {
        let ctl = Ctl::new(Priority::Adjacent);
        let png = self
            .exec()
            .cpu(&ctl, move || {
                let mut png = Vec::new();
                let encoder = image::codecs::png::PngEncoder::new(&mut png);
                image::ImageEncoder::write_image(
                    encoder,
                    &pixels,
                    size.0,
                    size.1,
                    image::ExtendedColorType::Rgba8,
                )
                .or_kind(ErrorKind::Internal, "writing a picture")?;
                Ok(png)
            })
            .await?;
        self.exec()
            .disk(&ctl, move || write_file(&path, &png))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;
    use sumiya_library::SessionRecord;

    fn read(
        b: &Bench,
        title: usize,
        chapter: usize,
        day: Day,
        minute: i64,
        minutes: u32,
        completed: bool,
    ) {
        let library = b.app.library();
        let chapters = library.chapters(b.titles[title]).unwrap();
        library
            .save_session(&SessionRecord {
                manga: b.titles[title],
                chapter: chapters[5 - chapter].id,
                started: Timestamp(Zone::local().start(day).0 + minute * 60),
                seconds: minutes * 60,
                pages: minutes * 2,
                completed,
            })
            .unwrap();
    }

    #[test]
    fn periods_follow_the_calendar() {
        assert_eq!(
            Period::Month(2028, 2).days(),
            (Day::from_civil(2028, 2, 1), Day::from_civil(2028, 2, 29))
        );
        assert_eq!(Period::Month(2026, 12).next(), Period::Month(2027, 1));
        assert_eq!(Period::Month(2026, 1).previous(), Period::Month(2025, 12));
        assert_eq!(
            Period::of(Day::from_civil(2026, 7, 31), true),
            Period::Month(2026, 7)
        );
    }

    #[test]
    fn unfinished_reviews_compare_the_same_number_of_days() {
        let today = Day::from_civil(2026, 1, 10);
        assert_eq!(
            Period::Year(2026).comparison(today).1,
            Day::from_civil(2025, 1, 10)
        );
        assert_eq!(
            Period::Month(2026, 1).comparison(today).1,
            Day::from_civil(2025, 12, 10)
        );
        assert_eq!(
            Period::Month(2025, 2).comparison(today).1,
            Day::from_civil(2025, 1, 31)
        );
        assert_eq!(
            Period::Month(2026, 3)
                .comparison(Day::from_civil(2026, 3, 30))
                .1,
            Day::from_civil(2026, 2, 28)
        );
    }

    #[test]
    fn a_page_and_a_review_of_the_same_days() {
        let b = Bench::new(2);
        let monday = Day::from_civil(2026, 3, 2);
        for n in 0..4 {
            read(&b, 0, n, monday, 21 * 60 + 11 * n as i64, 10, true);
        }
        read(&b, 1, 0, monday.plus(1), 8 * 60, 5, false);
        // Four minutes later: still the same sitting, now with the other title in front.
        read(&b, 0, 4, monday.plus(1), 8 * 60 + 9, 20, true);
        read(&b, 0, 5, monday.plus(3), 21 * 60, 30, true);
        let d = b
            .run(b.app.dashboard(StatsRange::days(monday, monday.plus(6))))
            .unwrap();
        assert_eq!(d.hours[0][21], 40 * 60);
        assert_eq!(d.hours[1][8], 25 * 60);
        assert_eq!(d.first, Some(monday));
        assert_eq!((d.year.len(), d.year[0].day.weekday()), (52 * 7 + 7, 0));
        let shape: Vec<_> = d
            .sittings
            .iter()
            .map(|s| (s.seconds / 60, s.finished, s.title.as_str(), s.others))
            .collect();
        assert_eq!(
            shape,
            [
                (30, 1, "Title 0", 0),
                (25, 1, "Title 0", 1),
                (40, 4, "Title 0", 0)
            ]
        );
        assert_eq!(
            d.binges
                .iter()
                .map(|x| (x.day, x.title.chapters))
                .collect::<Vec<_>>(),
            [(monday, 4)]
        );

        let r = b.run(b.app.review(Period::Month(2026, 3))).unwrap();
        assert_eq!(
            (r.totals.seconds, r.days.len(), r.before.seconds),
            (95 * 60, 31, 0)
        );
        assert!(r.months.is_empty() && !r.is_thin());
        assert_eq!((r.streak.longest, r.streak.longest_from), (2, Some(monday)));
        assert_eq!(r.binge.unwrap().title.chapters, 4);
        assert_eq!((r.discovered, r.longest.unwrap().seconds), (2, 40 * 60));
        let year = b.run(b.app.review(Period::Year(2026))).unwrap();
        assert_eq!(
            (year.months.len(), year.busiest_month.unwrap().month),
            (12, 3)
        );
        assert!(b.run(b.app.review(Period::Year(2019))).unwrap().is_thin());
    }

    #[test]
    fn raw_data_can_be_read_elsewhere() {
        let b = Bench::new(1);
        read(&b, 0, 0, Day::from_civil(2026, 7, 1), 600, 10, true);
        b.app
            .database()
            .write(|tx| {
                tx.execute("UPDATE manga SET title='=1+1, \"quoted\"'", [])?;
                Ok(())
            })
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (table, whole) = (dir.path().join("a.csv"), dir.path().join("a.json"));
        b.run(b.app.export_statistics(table.clone())).unwrap();
        b.run(b.app.export_statistics(whole.clone())).unwrap();
        let text = std::fs::read_to_string(table).unwrap();
        assert!(text.contains("2026-07-01T10:00:00"), "{text}");
        assert!(
            text.contains(",\"'=1+1, \"\"quoted\"\"\",Ch. 1,Source,"),
            "{text}"
        );
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(whole).unwrap()).unwrap();
        assert_eq!(
            (
                json["sessions"][0]["seconds"].as_u64(),
                json["days"][0]["pages"].as_u64()
            ),
            (Some(600), Some(20))
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        assert_eq!(
            iso(Timestamp(0), &Zone::fixed(-3 * 3600 - 1800)),
            "1969-12-31T20:30:00-03:30"
        );
    }
}
