//! New chapters: the feed, the calendar, and a guess at what comes next.
use crate::{Library, Zone, row};
use std::collections::BTreeMap;
use sumiya_core::{
    ChapterId, Day, Event, MangaId, Publication, ReadingState, Release, Result, Timestamp, text,
};
use sumiya_database::{Row, params};

#[derive(Clone, Debug, PartialEq)]
pub struct ReleaseDay {
    pub day: Day,
    /// Latest first.
    pub releases: Vec<Release>,
}
/// When the next chapter of a title is likely to come.
#[derive(Clone, Debug, PartialEq)]
pub struct Prediction {
    pub manga: MangaId,
    pub title: String,
    pub cover_revision: i64,
    pub day: Day,
    /// The usual number of days between two releases.
    pub every: u32,
    /// From 0 to 1: how regular the title has been.
    pub confidence: f32,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarDay {
    pub day: Day,
    pub releases: Vec<Release>,
    pub expected: Vec<Prediction>,
}

pub(crate) const FEED: &str = "SELECT c.manga,c.id,m.title,c.title,r.detected,c.uploaded,c.finished,c.offline,m.cover_revision
     FROM release r JOIN chapter c ON c.id=r.chapter JOIN manga m ON m.id=r.manga
     WHERE r.detected<=?1 AND (r.detected<?1 OR r.chapter>?2) AND m.favorite AND NOT c.hidden
     ORDER BY r.detected DESC,r.chapter LIMIT ?3";
pub(crate) const CALENDAR: &str = "SELECT c.manga,c.id,m.title,c.title,c.fetched,c.uploaded,c.finished,c.offline,m.cover_revision FROM chapter c CROSS JOIN manga m ON m.id=c.manga
     WHERE coalesce(c.uploaded,c.fetched)>=?1 AND coalesce(c.uploaded,c.fetched)<?2
     AND m.favorite=1 AND m.source!=0 AND NOT c.hidden
     ORDER BY coalesce(c.uploaded,c.fetched) DESC,m.sort_key,c.position LIMIT 5000";
fn release(r: &Row<'_>) -> sumiya_database::rusqlite::Result<Release> {
    Ok(Release {
        manga: MangaId(r.get(0)?),
        chapter: ChapterId(r.get(1)?),
        title: r.get(2)?,
        chapter_title: r.get(3)?,
        detected: Timestamp(r.get::<_, Option<i64>>(4)?.unwrap_or_default()),
        uploaded: row::time(r, 5)?,
        finished: r.get(6)?,
        offline: r.get(7)?,
        cover_revision: r.get(8)?,
    })
}

/// The usual distance between release days and how much to trust it. Days come latest
/// first, without repetitions.
pub(crate) fn cadence(days: &[Day]) -> Option<(u32, f32)> {
    if days.len() < 4 {
        return None;
    }
    let mut gaps: Vec<i32> = days
        .windows(2)
        .map(|w| w[0].0 - w[1].0)
        .filter(|g| *g > 0)
        .collect();
    gaps.sort_unstable();
    let middle = *gaps.get(gaps.len() / 2)?;
    if !(1..=95).contains(&middle) {
        return None;
    }
    // A break or a double release now and then does not spoil a regular title.
    let regular = gaps
        .iter()
        .filter(|g| (*g - middle).abs() * 5 <= middle.max(5))
        .count();
    let trust = regular as f32 / gaps.len() as f32;
    let enough = (gaps.len() as f32 / 8.).min(1.);
    (trust >= 0.5).then_some((middle as u32, trust * (0.6 + 0.4 * enough)))
}
/// The first day from `today` on that fits the rhythm. A title silent for more than
/// three turns has stopped being predictable.
pub(crate) fn expected(days: &[Day], today: Day) -> Option<(Day, u32, f32)> {
    let (every, confidence) = cadence(days)?;
    let last = days[0].0;
    let late = (today.0 - last).max(0) / every as i32;
    if late > 3 {
        return None;
    }
    let mut next = last + every as i32;
    let mut trust = confidence;
    while next < today.0 {
        next += every as i32;
        trust *= 0.6;
    }
    Some((Day(next), every, trust))
}

impl Library {
    /// Chapters that arrived while the title was in the library, day by day, latest
    /// first. The next page continues after the last chapter of this one.
    pub fn releases(
        &self,
        after: Option<(Timestamp, ChapterId)>,
        limit: u32,
        zone: &Zone,
    ) -> Result<Vec<ReleaseDay>> {
        let (at, id) = after.map_or((i64::MAX, 0), |(t, c)| (t.0, c.0));
        let list = self.fresh(|db| row::collect(db, FEED, params![at, id, limit], release))?;
        let mut days: Vec<ReleaseDay> = Vec::new();
        for r in list {
            let day = zone.day(r.detected);
            match days.last_mut().filter(|d| d.day == day) {
                Some(d) => d.releases.push(r),
                None => days.push(ReleaseDay {
                    day,
                    releases: vec![r],
                }),
            }
        }
        Ok(days)
    }
    /// How many arrived since the reader last looked.
    pub fn unseen_releases(&self) -> Result<u32> {
        self.read(|db| {
            row::count(
                db,
                "SELECT count(*) FROM release r JOIN manga m ON m.id=r.manga JOIN chapter c ON c.id=r.chapter
                 WHERE NOT r.seen AND m.favorite AND NOT c.hidden",
                [],
            )
        })
    }
    /// The reader looked at these, or at all of them.
    pub fn mark_releases_seen(&self, chapters: Option<&[ChapterId]>) -> Result<()> {
        let changed = self.write(|tx| match chapters {
            Some(ids) => row::execute(
                tx,
                "UPDATE release SET seen=1 WHERE chapter IN (SELECT value FROM json_each(?)) AND seen=0",
                &[&row::chapter_ids(ids)],
            ),
            None => row::execute(tx, "UPDATE release SET seen=1 WHERE NOT seen", &[]),
        })?;
        if changed > 0 {
            self.emit(Event::Library);
        }
        Ok(())
    }
    /// Drop news older than this many days.
    pub fn prune_releases(&self, days: u32) -> Result<usize> {
        self.write(|tx| {
            row::execute(
                tx,
                "DELETE FROM release WHERE detected<unixepoch()-?*86400",
                &[&days],
            )
        })
    }

    /// Releases of the titles in the library from day to day, both included, with what
    /// is expected from today on.
    pub fn calendar(&self, from: Day, to: Day, zone: &Zone) -> Result<Vec<CalendarDay>> {
        let today = zone.today();
        let (start, end) = (zone.start(from), zone.start(to.plus(1)));
        let (releases, predictions) = self.fresh(|db| {
            let releases = row::collect(db, CALENDAR, params![start.0, end.0], release)?;
            let predictions = if to < today {
                Vec::new()
            } else {
                predict(db, zone, today)?
            };
            Ok((releases, predictions))
        })?;
        let mut days: BTreeMap<Day, CalendarDay> = BTreeMap::new();
        let empty = |day| CalendarDay {
            day,
            releases: Vec::new(),
            expected: Vec::new(),
        };
        for r in releases {
            let day = zone.day(r.uploaded.unwrap_or(r.detected));
            days.entry(day)
                .or_insert_with(|| empty(day))
                .releases
                .push(r);
        }
        for p in predictions {
            let mut day = p.day;
            while day <= to {
                if day >= from {
                    let slot = days.entry(day).or_insert_with(|| empty(day));
                    slot.expected.push(Prediction { day, ..p.clone() });
                }
                day = day.plus(p.every as i32);
            }
        }
        Ok(days.into_values().collect())
    }
    /// When the next chapter of one title is likely to come.
    pub fn next_release(&self, id: MangaId, zone: &Zone) -> Result<Option<Prediction>> {
        Ok(self
            .read(|db| predict_some(db, zone, zone.today(), Some(id)))?
            .pop())
    }
}

fn predict(db: &sumiya_database::Connection, zone: &Zone, today: Day) -> Result<Vec<Prediction>> {
    predict_some(db, zone, today, None)
}
fn predict_some(
    db: &sumiya_database::Connection,
    zone: &Zone,
    today: Day,
    only: Option<MangaId>,
) -> Result<Vec<Prediction>> {
    // Anything older than this cannot pass the test of being at most three turns late.
    let alive = zone.start(today.plus(-400)).0;
    let (column, value) = only.map_or(("favorite", 1), |id| ("id", id.0));
    let titles = row::collect(
        db,
        &format!(
            "SELECT m.id,m.title,m.cover_revision FROM manga m JOIN manga_stat t ON t.manga=m.id
         WHERE m.{column}=?1 AND m.source!=0 AND t.latest>=?2 AND t.total>=4
           AND m.publication IN (?3,?4,?5) AND m.state!=?6 ORDER BY m.sort_key"
        ),
        params![
            value,
            alive,
            Publication::Ongoing.code(),
            Publication::Unknown.code(),
            Publication::Finished.code(),
            ReadingState::Dropped.code()
        ],
        |r| {
            Ok((
                MangaId(r.get(0)?),
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        },
    )?;
    let mut stmt = db.prepare_cached(
        "SELECT coalesce(uploaded,fetched),scanlator FROM chapter WHERE manga=? AND NOT hidden ORDER BY position LIMIT 40",
    )?;
    let mut out = Vec::new();
    for (manga, title, cover_revision) in titles {
        let mut rows = stmt.query([manga.0])?;
        let mut dates: Vec<(Day, Option<String>)> = Vec::with_capacity(40);
        while let Some(r) = rows.next()? {
            if let Some(at) = row::time(r, 0)? {
                dates.push((zone.day(at), r.get(1)?));
            }
        }
        // Several groups release the same chapters on their own days: follow the one
        // that released last.
        let lead = dates
            .iter()
            .max_by_key(|d| d.0)
            .and_then(|d| d.1.as_deref())
            .map(text::fold);
        let mut days: Vec<Day> = dates
            .iter()
            .filter(|d| lead.is_none() || d.1.as_deref().map(text::fold) == lead)
            .map(|d| d.0)
            .collect();
        days.sort_unstable_by(|a, b| b.cmp(a));
        days.dedup();
        days.truncate(16);
        if let Some((day, every, confidence)) = expected(&days, today) {
            out.push(Prediction {
                manga,
                title,
                cover_revision,
                day,
                every,
                confidence,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use sumiya_core::SourceDetails;

    fn days(list: &[i32]) -> Vec<Day> {
        list.iter().map(|d| Day(*d)).collect()
    }

    #[test]
    fn rhythm() {
        let weekly = days(&[1000, 993, 986, 979, 965, 958]);
        let (every, trust) = cadence(&weekly).unwrap();
        assert!(every == 7 && trust > 0.6);
        assert_eq!(expected(&weekly, Day(1001)).unwrap().0, Day(1007));
        // Late by a few days, then by a week, then given up.
        assert_eq!(expected(&weekly, Day(1007)).unwrap().0, Day(1007));
        let late = expected(&weekly, Day(1010)).unwrap();
        assert!(late.0 == Day(1014) && late.2 < trust);
        assert_eq!(expected(&weekly, Day(1040)), None);
        assert_eq!(cadence(&days(&[1000, 999, 950, 700, 698])), None);
        assert_eq!(cadence(&days(&[1000, 993, 986])), None);
    }

    #[test]
    fn hidden_groups_do_not_add_to_the_unseen_count() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        let mut next = chapter("/2", "Ch. 2", 2.);
        next.scanlator = Some("Other".into());
        let details = SourceDetails {
            manga: item("/t", "T"),
            chapters: vec![next, chapter("/1", "Ch. 1", 1.)],
        };
        t.lib.upsert_details(id, &details).unwrap();
        t.lib.hide_group(id, "Other", true).unwrap();
        assert_eq!(t.lib.unseen_releases().unwrap(), 0);
        t.lib.hide_group(id, "Other", false).unwrap();
        assert_eq!(t.lib.unseen_releases().unwrap(), 1);
    }

    #[test]
    fn feed_calendar_and_guess() {
        let t = Fixture::new();
        let zone = Zone::fixed(0);
        let today = zone.today();
        let id = t.title(&["1"]);
        let list = |last: i32| SourceDetails {
            manga: item("/t", "T"),
            chapters: (0..6)
                .map(|n| {
                    let mut c = chapter(
                        &format!("/{}", last - n),
                        &format!("Ch. {}", last - n),
                        (last - n).into(),
                    );
                    c.uploaded = (today.plus(-2 - 7 * n + 7 * (last - 6)).start(0).0 + 3600) * 1000;
                    c
                })
                .collect(),
        };
        let change = t.lib.upsert_details(id, &list(6)).unwrap();
        assert_eq!(change.released.len(), 5);
        assert_eq!(t.lib.unseen_releases().unwrap(), 5);
        let feed = t.lib.releases(None, 100, &zone).unwrap();
        assert_eq!((feed.len(), feed[0].releases.len()), (1, 5));
        assert_eq!(feed[0].releases[0].chapter_title, "Ch. 6");
        // All five arrived in the same second, and paging still finds each once.
        let last = &t.lib.releases(None, 3, &zone).unwrap()[0].releases[2];
        let rest = t
            .lib
            .releases(Some((last.detected, last.chapter)), 10, &zone)
            .unwrap();
        assert_eq!(rest[0].releases, feed[0].releases[3..]);
        t.lib
            .mark_releases_seen(Some(&change.released[..2]))
            .unwrap();
        assert_eq!(t.lib.unseen_releases().unwrap(), 3);
        t.lib.mark_releases_seen(None).unwrap();
        assert_eq!(t.lib.unseen_releases().unwrap(), 0);

        let next = t.lib.next_release(id, &zone).unwrap().unwrap();
        assert_eq!((next.day, next.every), (today.plus(5), 7));
        let month = t
            .lib
            .calendar(today.plus(-10), today.plus(20), &zone)
            .unwrap();
        let shape: Vec<_> = month
            .iter()
            .map(|d| (d.day.0 - today.0, d.releases.len(), d.expected.len()))
            .collect();
        assert_eq!(
            shape,
            [(-9, 1, 0), (-2, 1, 0), (5, 0, 1), (12, 0, 1), (19, 0, 1)]
        );
        let mut late = list(6);
        let mut other = chapter("/7", "Ch. 7", 7.);
        other.scanlator = Some("Other".into());
        other.uploaded = today.plus(-1).start(0).0 * 1000;
        late.chapters.insert(0, other);
        t.lib.upsert_details(id, &late).unwrap();
        t.lib.hide_group(id, "Other", true).unwrap();
        assert_eq!(
            t.lib.next_release(id, &zone).unwrap().unwrap().day,
            today.plus(5)
        );
        t.lib.set_favorite(&[id], false).unwrap();
        assert!(
            t.lib
                .calendar(today.plus(-10), today.plus(20), &zone)
                .unwrap()
                .is_empty()
        );
        assert_eq!(t.lib.prune_releases(1).unwrap(), 0);
    }
}
