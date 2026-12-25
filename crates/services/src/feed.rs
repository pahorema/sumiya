//! What arrived and what was read, page by page, for the news and the history.
use crate::{App, Undo};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use sumiya_core::{
    Category, ChapterId, Day, Event, HistoryEntry, MangaId, Release, Result, SourceId, Timestamp,
    text,
};
use sumiya_database::{
    Row, params,
    rusqlite::{self, Rows},
};
use sumiya_library::{CalendarDay, Library, UpdateReport, UpdateScope, Zone};

const LAST: &str = "update:last";
/// More problems than this say nothing more.
const PROBLEMS: usize = 500;

/// Where the next page of a feed starts: after this one.
pub type Cursor = (Timestamp, ChapterId);

#[derive(Clone, Debug, PartialEq)]
pub struct Arrival {
    pub release: Release,
    pub day: Day,
    pub seen: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Visit {
    pub entry: HistoryEntry,
    pub day: Day,
    /// Seconds spent on the chapter in all. Zero when nobody was counting.
    pub seconds: u64,
}
/// Part of a feed, latest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Set when there is more.
    pub next: Option<Cursor>,
}

/// Which visits to forget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Forget {
    Chapters(Vec<ChapterId>),
    Title(MangaId),
    Day(Day),
    Since(Timestamp),
}

/// A title the last updates could not look at, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub manga: MangaId,
    pub source: SourceId,
    pub title: String,
    /// A message and its values. Nothing when the source is missing or turned off, or was
    /// left alone after too many failures.
    pub why: Option<(String, Vec<(String, String)>)>,
}
impl Problem {
    pub fn text(&self) -> String {
        match &self.why {
            Some((key, args)) => {
                let args: Vec<(&str, &str)> =
                    args.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
                sumiya_i18n::t_args(key, &args)
            }
            None => sumiya_i18n::t("updates-skipped").into_owned(),
        }
    }
}
/// What is remembered of the last update.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastUpdate {
    pub at: Timestamp,
    pub checked: u32,
    pub found: u32,
    pub stopped: bool,
    pub problems: Vec<Problem>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpdateOverview {
    pub last: Option<LastUpdate>,
    /// When the next title comes due, while updates run by themselves.
    pub next: Option<Timestamp>,
    pub running: bool,
    /// Titles an update of the library would look at now.
    pub titles: u32,
    pub categories: Vec<Category>,
}

/// Every word typed has to be in the title or in the name of the chapter. Titles come up
/// again and again, so each is folded once.
struct Matcher {
    words: Vec<String>,
    /// For each title, the words it does not have.
    missing: HashMap<i64, Vec<usize>>,
}
impl Matcher {
    fn new(typed: &str) -> Self {
        let words = text::title_key(typed)
            .split(' ')
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect();
        Self {
            words,
            missing: HashMap::new(),
        }
    }
    fn accepts(&mut self, manga: i64, title: &str, chapter: &str) -> bool {
        if self.words.is_empty() {
            return true;
        }
        let words = &self.words;
        let missing = self.missing.entry(manga).or_insert_with(|| {
            let key = text::title_key(title);
            (0..words.len())
                .filter(|i| !key.contains(&words[*i]))
                .collect()
        });
        if missing.is_empty() {
            return true;
        }
        // Names of chapters are mostly plain, and there are a hundred thousand of them.
        let key = if chapter.is_ascii() && !chapter.contains(['\'', '`']) {
            chapter.to_ascii_lowercase()
        } else {
            text::title_key(chapter)
        };
        missing.iter().all(|i| key.contains(&words[*i]))
    }
}
fn start(after: Option<Cursor>) -> (i64, i64) {
    after.map_or((i64::MAX, 0), |(t, c)| (t.0, c.0))
}
fn page<T>(mut items: Vec<T>, limit: u32, at: impl Fn(&T) -> Cursor) -> Page<T> {
    let more = items.len() > limit as usize;
    items.truncate(limit as usize);
    let next = if more { items.last().map(at) } else { None };
    Page { items, next }
}

/// The rows that match, one more than asked for. Columns 0, 2 and 3 are the title, its
/// name and the name of the chapter.
fn collect<T>(
    mut rows: Rows<'_>,
    typed: &str,
    limit: u32,
    mut read: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut matcher = Matcher::new(typed);
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let name = |i: usize| {
            r.get_ref(i)
                .ok()
                .and_then(|v| v.as_str().ok())
                .unwrap_or_default()
        };
        if matcher.accepts(r.get(0)?, name(2), name(3)) {
            out.push(read(r)?);
            if out.len() > limit as usize {
                break;
            }
        }
    }
    Ok(out)
}

fn arrivals(
    library: &Library,
    typed: &str,
    unseen: bool,
    after: Option<Cursor>,
    limit: u32,
) -> Result<Page<Arrival>> {
    library.flush_progress()?;
    let zone = Zone::local();
    let (at, id) = start(after);
    let items = library.database().read(|db| {
        let mut stmt = db.prepare_cached(
            "SELECT c.manga,c.id,m.title,c.title,r.detected,c.uploaded,c.finished,c.offline,m.cover_revision,r.seen
             FROM release r JOIN chapter c ON c.id=r.chapter JOIN manga m ON m.id=r.manga
             WHERE r.detected<=?1 AND (r.detected<?1 OR r.chapter>?2) AND m.favorite AND NOT c.hidden AND (NOT ?3 OR NOT r.seen)
             ORDER BY r.detected DESC,r.chapter",
        )?;
        collect(stmt.query(params![at, id, unseen])?, typed, limit, |r| {
            let release = Release {
                manga: MangaId(r.get(0)?),
                chapter: ChapterId(r.get(1)?),
                title: r.get(2)?,
                chapter_title: r.get(3)?,
                detected: Timestamp(r.get(4)?),
                uploaded: r.get::<_, Option<i64>>(5)?.map(Timestamp),
                finished: r.get(6)?,
                offline: r.get(7)?,
                cover_revision: r.get(8)?,
            };
            Ok(Arrival { day: zone.day(release.detected), release, seen: r.get(9)? })
        })
    })?;
    Ok(page(items, limit, |a| {
        (a.release.detected, a.release.chapter)
    }))
}

fn visits(
    library: &Library,
    typed: &str,
    after: Option<Cursor>,
    limit: u32,
) -> Result<Page<Visit>> {
    library.flush_progress()?;
    let zone = Zone::local();
    let (at, id) = start(after);
    let items = library.database().read(|db| {
        let mut stmt = db.prepare_cached(
            "SELECT c.manga,c.id,m.title,c.title,c.progress,c.pages,c.finished,c.offline,c.visited,m.cover_revision,
               iif(m.source=0,m.url,NULL)
             FROM chapter c CROSS JOIN manga m ON m.id=c.manga
             WHERE c.visited<=?1 AND (c.visited<?1 OR c.id>?2) ORDER BY c.visited DESC,c.id",
        )?;
        let mut spent = db.prepare_cached("SELECT coalesce(sum(seconds),0) FROM session WHERE chapter=?")?;
        collect(stmt.query(params![at, id])?, typed, limit, |r| {
            let entry = HistoryEntry {
                manga: MangaId(r.get(0)?),
                chapter: ChapterId(r.get(1)?),
                title: r.get(2)?,
                chapter_title: r.get(3)?,
                progress: r.get(4)?,
                pages: r.get(5)?,
                finished: r.get(6)?,
                offline: r.get(7)?,
                visited: Timestamp(r.get(8)?),
                cover_revision: r.get(9)?,
                path: r.get::<_, Option<String>>(10)?.map(Into::into),
            };
            let seconds: i64 = spent.query_row([entry.chapter.0], |r| r.get(0))?;
            Ok(Visit { day: zone.day(entry.visited), entry, seconds: seconds.max(0) as u64 })
        })
    })?;
    Ok(page(items, limit, |v| (v.entry.visited, v.entry.chapter)))
}

/// Forget some visits. The way back knows when each of them was.
fn forget(library: &Library, what: &Forget) -> Result<(u32, Undo)> {
    library.flush_progress()?;
    let zone = Zone::local();
    let (list, from, to) = match what {
        Forget::Chapters(ids) => {
            let ids: Vec<String> = ids.iter().map(ToString::to_string).collect();
            (Some(format!("[{}]", ids.join(","))), i64::MIN, i64::MAX)
        }
        Forget::Title(_) => (None, i64::MIN, i64::MAX),
        Forget::Day(day) => (None, zone.start(*day).0, zone.start(day.plus(1)).0),
        Forget::Since(t) => (None, t.0, i64::MAX),
    };
    let title = if let Forget::Title(id) = what {
        Some(id.0)
    } else {
        None
    };
    let old: Vec<(ChapterId, i64)> = library.database().read(|db| {
        let mut stmt = db.prepare_cached(
            "SELECT id,visited FROM chapter WHERE visited>=?1 AND visited<?2 AND (?3 IS NULL OR manga=?3)
               AND (?4 IS NULL OR id IN (SELECT value FROM json_each(?4)))",
        )?;
        let rows = stmt.query_map(params![from, to, title, list], |r| Ok((ChapterId(r.get(0)?), r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    })?;
    let ids: Vec<ChapterId> = old.iter().map(|(id, _)| *id).collect();
    library.forget_visits(&ids)?;
    let undo = Undo::new(move |library| {
        library.database().write(|tx| {
            // A chapter opened again in the meantime keeps its new date.
            let mut stmt =
                tx.prepare_cached("UPDATE chapter SET visited=? WHERE id=? AND visited IS NULL")?;
            for (id, at) in &old {
                stmt.execute([*at, id.0])?;
            }
            Ok(())
        })?;
        library.exec().emit(Event::Library);
        Ok(())
    });
    Ok((ids.len() as u32, undo))
}

impl App {
    /// New chapters, latest first. `typed` narrows by title and chapter.
    pub async fn arrivals(
        &self,
        typed: String,
        unseen: bool,
        after: Option<Cursor>,
        limit: u32,
    ) -> Result<Page<Arrival>> {
        self.query(move |library| arrivals(library, &typed, unseen, after, limit))
            .await
    }
    /// Chapters that were open, latest first.
    pub async fn visits(
        &self,
        typed: String,
        after: Option<Cursor>,
        limit: u32,
    ) -> Result<Page<Visit>> {
        self.query(move |library| visits(library, &typed, after, limit))
            .await
    }
    pub async fn forget_visits(&self, what: Forget) -> Result<(u32, Undo)> {
        self.query(move |library| forget(library, &what)).await
    }
    /// Releases and guesses from day to day, both included, and which day is today.
    pub async fn calendar(&self, from: Day, to: Day) -> Result<(Day, Vec<CalendarDay>)> {
        self.query(move |library| {
            let zone = Zone::local();
            let today = zone.today();
            // A week at a time: one question only answers so many releases.
            let mut days = Vec::new();
            let mut start = from;
            while start <= to && start < today {
                let end = start.plus(6).min(to).min(today.plus(-1));
                days.extend(library.calendar(start, end, &zone)?);
                start = end.plus(1);
            }
            if start <= to {
                days.extend(library.calendar(start, to, &zone)?);
            }
            Ok((today, days))
        })
        .await
    }

    /// Remember how an update went. Problems of titles it did not look at stay.
    pub(crate) async fn keep_report(&self, report: UpdateReport) -> Result<UpdateReport> {
        let failed = report.failed.iter().map(|(title, e)| Problem {
            manga: title.manga,
            source: title.source,
            title: title.title.clone(),
            why: Some((
                e.message_key().to_owned(),
                e.args()
                    .iter()
                    .map(|(n, v)| ((*n).to_owned(), v.clone()))
                    .collect(),
            )),
        });
        let skipped = report.skipped.iter().map(|title| Problem {
            manga: title.manga,
            source: title.source,
            title: title.title.clone(),
            why: None,
        });
        let new: Vec<Problem> = failed.chain(skipped).collect();
        let mut last = LastUpdate {
            at: Timestamp::now(),
            checked: report.checked,
            found: report.found(),
            stopped: report.cancelled,
            problems: Vec::new(),
        };
        self.query(move |library| {
            let db = library.database();
            let old = db.get::<LastUpdate>(LAST)?.unwrap_or_default();
            last.problems = new;
            if !old.problems.is_empty() {
                // The old list is bounded, the number of successful titles is not.
                let mut unresolved: HashSet<_> = old.problems.iter().map(|p| p.manga).collect();
                for id in report
                    .checked_titles
                    .iter()
                    .chain(last.problems.iter().map(|p| &p.manga))
                {
                    unresolved.remove(id);
                    if unresolved.is_empty() {
                        break;
                    }
                }
                last.problems.extend(
                    old.problems
                        .into_iter()
                        .filter(|p| unresolved.contains(&p.manga)),
                );
            }
            last.problems.truncate(PROBLEMS);
            db.set(LAST, &last)?;
            Ok(report)
        })
        .await
    }
    pub async fn update_overview(&self) -> Result<UpdateOverview> {
        let settings = self.settings();
        self.query(move |library| {
            let db = library.database();
            let plan = library.update_plan(&UpdateScope::Library, &settings.updates)?;
            let mut last = db.get::<LastUpdate>(LAST)?;
            if let Some(last) = &mut last {
                // Titles taken out of the library since have no problems any more.
                let ids: Vec<MangaId> = last.problems.iter().map(|p| p.manga).collect();
                let kept: HashMap<MangaId, String> = library
                    .summaries_of(&ids)?
                    .into_iter()
                    .filter(|m| m.favorite)
                    .map(|m| (m.id, m.title))
                    .collect();
                last.problems
                    .retain_mut(|p| kept.get(&p.manga).map(|t| p.title.clone_from(t)).is_some());
            }
            let hours = i64::from(settings.updates.library_hours);
            let mut next = None;
            if hours > 0
                && let Some(first) = plan.first()
            {
                let refreshed = library.manga(first.manga)?.refreshed.unwrap_or_default().0;
                let looked = db.get::<i64>("job:updates")?.unwrap_or_default();
                // The scheduler looks once an hour, ten minutes early if need be.
                let due = (refreshed + hours * 3600 - 600).max(looked + 3600);
                next = Some(Timestamp(due.max(Timestamp::now().0)));
            }
            Ok(UpdateOverview {
                last,
                next,
                running: library.is_updating(),
                titles: plan.len() as u32,
                categories: library.categories()?,
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;
    use sumiya_core::{Error, ErrorKind};
    use sumiya_library::DueTitle;

    fn visit(b: &Bench, chapter: ChapterId, at: i64) {
        b.app
            .database()
            .write(|tx| {
                tx.execute("UPDATE chapter SET visited=? WHERE id=?", [at, chapter.0])?;
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn history_is_paged_searched_and_forgotten() {
        let b = Bench::new(3);
        let library = b.app.library();
        let zone = Zone::local();
        let today = zone.start(Day::from_civil(2026, 5, 10)).0;
        let chapters: Vec<_> = b
            .titles
            .iter()
            .map(|t| library.chapters(*t).unwrap())
            .collect();
        // Six chapters of the first title today, one of each other the day before.
        for (n, c) in chapters[0].iter().enumerate() {
            visit(&b, c.id, today + 60 * n as i64);
        }
        visit(&b, chapters[1][0].id, today - 60);
        visit(&b, chapters[2][0].id, today - 60);
        let all = |typed: &str, limit| {
            let (mut out, mut after) = (Vec::new(), None);
            loop {
                let page = b.run(b.app.visits(typed.into(), after, limit)).unwrap();
                out.extend(page.items);
                after = page.next;
                if after.is_none() {
                    return out;
                }
            }
        };
        assert_eq!(all("", 3), all("", 100));
        assert_eq!(all("", 3).len(), 8);
        // The other one is the first chapter of the first title.
        assert_eq!(all("TITLE 1", 3).len(), 2);
        assert_eq!(all("0 ch 6", 3).len(), 1);
        assert!(all("nothing", 3).is_empty());
        let before = all("", 100);
        for (what, count) in [
            (Forget::Chapters(vec![chapters[0][0].id]), 1),
            (Forget::Title(b.titles[0]), 6),
            (Forget::Day(Day::from_civil(2026, 5, 9)), 2),
            (Forget::Since(Timestamp(today + 180)), 3),
        ] {
            let (gone, undo) = b.run(b.app.forget_visits(what.clone())).unwrap();
            assert_eq!(gone, count, "{what:?}");
            assert_eq!(all("", 100).len(), 8 - count as usize);
            b.run(b.app.undo(undo)).unwrap();
            assert_eq!(all("", 100), before);
        }
    }

    #[test]
    fn news_know_what_was_seen() {
        let b = Bench::new(2);
        let library = b.app.library();
        let chapters = library.chapters(b.titles[0]).unwrap();
        b.app
            .database()
            .write(|tx| {
                for (n, c) in chapters.iter().enumerate() {
                    tx.execute(
                        "INSERT INTO release VALUES(?,?,?,?)",
                        [c.id.0, b.titles[0].0, 1_000_000, i64::from(n > 3)],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        let first = b
            .run(b.app.arrivals(String::new(), false, None, 4))
            .unwrap();
        assert_eq!(first.items.iter().filter(|a| !a.seen).count(), 4);
        let rest = b
            .run(b.app.arrivals(String::new(), false, first.next, 4))
            .unwrap();
        assert_eq!((rest.items.len(), rest.next), (2, None));
        assert!(rest.items.iter().all(|a| a.seen));
        assert_eq!(
            b.run(b.app.arrivals(String::new(), true, None, 50))
                .unwrap()
                .items
                .len(),
            4
        );
        assert_eq!(
            b.run(b.app.arrivals("ch 3".into(), false, None, 50))
                .unwrap()
                .items
                .len(),
            1
        );
    }

    #[test]
    fn problems_stay_until_the_title_is_looked_at_again() {
        let b = Bench::new(3);
        let due = |n: usize| DueTitle {
            manga: b.titles[n],
            source: SourceId(7),
            title: format!("Title {n}"),
        };
        let bad = |n: usize| (due(n), Error::new(ErrorKind::Timeout, "late"));
        let problems = || {
            let last = b.run(b.app.update_overview()).unwrap().last.unwrap();
            last.problems
                .into_iter()
                .map(|p| (p.title, p.why.is_some()))
                .collect::<Vec<_>>()
        };
        assert_eq!(b.run(b.app.update_overview()).unwrap().last, None);
        b.run(b.app.keep_report(UpdateReport {
            failed: vec![bad(0), bad(1)],
            skipped: vec![due(2)],
            ..UpdateReport::default()
        }))
        .unwrap();
        assert_eq!(
            problems(),
            [
                ("Title 0".into(), true),
                ("Title 1".into(), true),
                ("Title 2".into(), false)
            ]
        );
        // A whole-library update stopped after the second title answered with
        // no new chapters. The other two errors must survive cancellation.
        b.run(b.app.keep_report(UpdateReport {
            checked: 1,
            checked_titles: vec![b.titles[1]],
            cancelled: true,
            ..UpdateReport::default()
        }))
        .unwrap();
        assert!(
            b.run(b.app.update_overview())
                .unwrap()
                .last
                .unwrap()
                .stopped
        );
        assert_eq!(
            problems(),
            [("Title 0".into(), true), ("Title 2".into(), false)]
        );
        b.app.library().set_favorite(&b.titles[..1], false).unwrap();
        assert_eq!(problems(), [("Title 2".into(), false)]);
    }
}
