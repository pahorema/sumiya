//! Chapters: marking them, and finding the one to read next.
use crate::{Library, row};
use std::cmp::Ordering;
use sumiya_core::{
    Chapter, ChapterId, Event, MangaId, MangaSummary, Publication, ReadingState, Result, text,
};
use sumiya_database::{Connection, Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Read,
    /// Not read, and nothing remembered about where the reader was.
    Unread,
    /// Everything that comes before is read; the chapter itself does not change.
    Previous,
    Bookmark,
    Unbookmark,
}

/// Where reading goes on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resume {
    pub chapter: ChapterId,
    /// Counted from zero.
    pub page: u32,
    /// How far into the page, 0 to 1.
    pub offset: f32,
    /// The chapter was already open before; otherwise it is the next one to read.
    pub started: bool,
}

fn same_group(a: &Chapter, b: &Chapter) -> bool {
    match (&a.scanlator, &b.scanlator) {
        (Some(a), Some(b)) => text::fold(a) == text::fold(b),
        (a, b) => a.is_none() && b.is_none(),
    }
}
fn same_volume(a: &Chapter, b: &Chapter) -> bool {
    a.volume.is_none() || b.volume.is_none() || a.volume == b.volume
}
/// The same chapter released twice, by two groups or listed twice.
pub(crate) fn duplicates(a: &Chapter, b: &Chapter) -> bool {
    a.number.is_some()
        && a.number == b.number
        && same_volume(a, b)
        && (!same_group(a, b) || text::title_key(&a.title) == text::title_key(&b.title))
}

/// Put chapters in the order they are read, oldest first. Numbers decide when they can
/// be trusted: some sites list one group after the other. When chapters lack a number,
/// or numbering starts again with each volume or season, the order of the site stays.
pub(crate) fn reading_order(list: &mut [Chapter]) {
    list.sort_by_key(|c| std::cmp::Reverse((c.position, std::cmp::Reverse(c.id))));
    let mut by_number: Vec<&Chapter> = list.iter().filter(|c| c.number.is_some()).collect();
    if by_number.len() < list.len() {
        return;
    }
    by_number.sort_by(|a, b| compare(a, b));
    let restarts = by_number.chunk_by(|a, b| a.number == b.number).any(|same| {
        same.iter()
            .enumerate()
            .any(|(i, a)| same[i + 1..].iter().any(|b| !duplicates(a, b)))
    });
    if !restarts {
        list.sort_by(compare);
    }
}
fn compare(a: &Chapter, b: &Chapter) -> Ordering {
    a.number.partial_cmp(&b.number).unwrap_or(Ordering::Equal)
}

/// Of several releases of one chapter, the one to read after `from`: by the same
/// group, else one that is on disk, else the first.
fn choose<'a>(releases: &[&'a Chapter], from: Option<&Chapter>) -> Option<&'a Chapter> {
    let group = |c: &&&Chapter| from.is_some_and(|f| f.scanlator.is_some() && same_group(f, c));
    releases
        .iter()
        .find(group)
        .or_else(|| releases.iter().find(|c| c.offline))
        .or_else(|| releases.first())
        .copied()
}
/// The releases of the chapter next to `at`, walking forwards or backwards.
fn step(order: &[Chapter], at: usize, forward: bool) -> Vec<&Chapter> {
    let mut path: Vec<&Chapter> = if forward {
        order[at + 1..].iter().collect()
    } else {
        order[..at].iter().rev().collect()
    };
    let skip = path
        .iter()
        .take_while(|c| duplicates(c, &order[at]))
        .count();
    path.drain(..skip);
    let Some(first) = path.first().copied() else {
        return path;
    };
    let len = path
        .iter()
        .skip(1)
        .take_while(|c| duplicates(c, first))
        .count();
    path.truncate(len + 1);
    if !forward {
        path.reverse();
    }
    path
}
pub(crate) fn neighbour(order: &[Chapter], id: ChapterId, forward: bool) -> Option<ChapterId> {
    let at = order.iter().position(|c| c.id == id)?;
    choose(&step(order, at, forward), Some(&order[at])).map(|c| c.id)
}

pub(crate) fn resume(order: &[Chapter]) -> Option<Resume> {
    let start = |c: &Chapter| Resume {
        chapter: c.id,
        page: 0,
        offset: 0.,
        started: false,
    };
    let last = (0..order.len())
        .filter(|i| order[*i].visited.is_some())
        .max_by_key(|i| order[*i].visited);
    let Some(mut at) = last else {
        let mut first = 0;
        while first < order.len() {
            let len = 1 + order[first + 1..]
                .iter()
                .take_while(|c| duplicates(c, &order[first]))
                .count();
            let releases: Vec<&Chapter> = order[first..first + len].iter().collect();
            if releases.iter().all(|c| !c.finished) {
                return choose(&releases, None).map(start);
            }
            first += len;
        }
        return None;
    };
    let open = &order[at];
    if !open.finished {
        return Some(Resume {
            chapter: open.id,
            page: open.progress.saturating_sub(1),
            offset: open.offset,
            started: true,
        });
    }
    loop {
        let releases = step(order, at, true);
        let next = choose(&releases, Some(&order[at]))?;
        if releases.iter().all(|c| !c.finished) {
            return Some(start(next));
        }
        at = order.iter().position(|c| c.id == next.id)?;
    }
}

/// States the reader would otherwise set by hand.
pub(crate) fn auto_state(tx: &Transaction<'_>, id: MangaId, opened: bool) -> Result<bool> {
    let mut done = 0;
    if opened {
        done += row::execute(
            tx,
            "UPDATE manga SET state=?2 WHERE id=?1 AND (state IN (?3,?4) OR
             (state=?5 AND EXISTS(SELECT 1 FROM manga_stat WHERE manga=?1 AND unread>0)))",
            &[
                &id.0,
                &ReadingState::Reading.code(),
                &ReadingState::Unset.code(),
                &ReadingState::Planned.code(),
                &ReadingState::Completed.code(),
            ],
        )?;
    }
    done += row::execute(
        tx,
        "UPDATE manga SET state=?2 WHERE id=?1 AND state IN (?3,?4,?5) AND publication IN (?6,?7)
         AND EXISTS(SELECT 1 FROM manga_stat WHERE manga=?1 AND total>0 AND unread=0)",
        &[
            &id.0,
            &ReadingState::Completed.code(),
            &ReadingState::Unset.code(),
            &ReadingState::Planned.code(),
            &ReadingState::Reading.code(),
            &Publication::Completed.code(),
            &Publication::Cancelled.code(),
        ],
    )?;
    Ok(done > 0)
}

pub(crate) fn owners(db: &Connection, ids: &[ChapterId]) -> Result<Vec<MangaId>> {
    row::collect(
        db,
        "SELECT DISTINCT manga FROM chapter WHERE id IN (SELECT value FROM json_each(?))",
        [row::chapter_ids(ids)],
        |r| r.get(0).map(MangaId),
    )
}

impl Library {
    /// In the order of the source, newest first.
    pub fn chapters(&self, id: MangaId) -> Result<Vec<Chapter>> {
        self.fresh(|db| row::load_chapters(db, id))
    }
    pub fn chapter(&self, id: ChapterId) -> Result<Chapter> {
        self.fresh(|db| load_chapter(db, id))
    }
    fn ordered(&self, id: ChapterId) -> Result<Vec<Chapter>> {
        self.fresh(|db| {
            let manga = load_chapter(db, id)?.manga;
            let mut list = row::load_shown(db, manga, Some(id))?;
            reading_order(&mut list);
            Ok(list)
        })
    }
    /// The chapter to read after this one: the same group when it goes on, never the
    /// same chapter by someone else.
    pub fn next_chapter(&self, id: ChapterId) -> Result<Option<ChapterId>> {
        Ok(neighbour(&self.ordered(id)?, id, true))
    }
    pub fn previous_chapter(&self, id: ChapterId) -> Result<Option<ChapterId>> {
        Ok(neighbour(&self.ordered(id)?, id, false))
    }
    /// Where to go on with a title. Nothing when everything has been read.
    pub fn resume(&self, id: MangaId) -> Result<Option<Resume>> {
        let mut list = self.fresh(|db| row::load_shown(db, id, None))?;
        reading_order(&mut list);
        Ok(resume(&list))
    }
    /// Groups whose chapters are not shown for a title.
    pub fn hidden_groups(&self, id: MangaId) -> Result<Vec<String>> {
        self.database().read(|db| {
            row::collect(
                db,
                "SELECT name FROM excluded_scanlator WHERE manga=? ORDER BY name",
                [id.0],
                |r| r.get(0),
            )
        })
    }
    pub fn hide_group(&self, id: MangaId, name: &str, hide: bool) -> Result<()> {
        let done = self.write(|tx| {
            let sql = if hide {
                "INSERT OR IGNORE INTO excluded_scanlator(manga,name) VALUES(?,?)"
            } else {
                "DELETE FROM excluded_scanlator WHERE manga=? AND name=?"
            };
            let done = row::execute(tx, sql, &[&id.0, &name])?;
            if done > 0 {
                row::execute(
                    tx,
                    "UPDATE manga SET modified=CAST(unixepoch('subsec')*1000 AS INTEGER) WHERE id=?",
                    &[&id.0],
                )?;
            }
            Ok(done)
        })?;
        if done > 0 {
            self.emit(Event::Chapters(id, Vec::new()));
        }
        Ok(())
    }
    /// Titles left half way, the last one read first.
    pub fn continue_reading(&self, limit: usize) -> Result<Vec<(MangaSummary, Resume)>> {
        self.fresh(|db| {
            // A few more than asked: those with nothing left to read are skipped.
            let recent = row::collect(
                db,
                "SELECT t.manga FROM manga_stat t JOIN manga m ON m.id=t.manga WHERE t.visited IS NOT NULL AND t.unread>0
                 AND m.state NOT IN (?,?) ORDER BY t.visited DESC LIMIT ?",
                [ReadingState::Dropped.code(), ReadingState::Completed.code(), (limit * 2 + 8) as i64],
                |r| r.get(0).map(MangaId),
            )?;
            let mut out = Vec::with_capacity(limit);
            for id in recent {
                let mut list = row::load_shown(db, id, None)?;
                reading_order(&mut list);
                if let Some(resume) = resume(&list) {
                    out.push((id, resume));
                }
                if out.len() == limit {
                    break;
                }
            }
            let ids: Vec<_> = out.iter().map(|(id, _)| *id).collect();
            let titles = crate::titles::summaries_of(db, &ids)?;
            Ok(titles.into_iter().zip(out).map(|(m, (_, r))| (m, r)).collect())
        })
    }

    /// Change many chapters at once. Returns those that actually changed.
    pub fn mark(&self, ids: &[ChapterId], mark: Mark) -> Result<Vec<ChapterId>> {
        self.flush_progress()?;
        let auto = self.policy().auto_state;
        let mut titles = Vec::new();
        let changed = self.write(|tx| {
            titles = owners(tx, ids)?;
            let mut targets = ids.to_vec();
            if mark == Mark::Previous {
                targets.clear();
                for manga in &titles {
                    let mut list = row::load_chapters(tx, *manga)?;
                    reading_order(&mut list);
                    let last = list.iter().rposition(|c| ids.contains(&c.id)).unwrap_or(0);
                    targets.extend(
                        list[..last].iter().filter(|c| !duplicates(c, &list[last]) && !ids.contains(&c.id)).map(|c| c.id),
                    );
                }
            }
            let (set, unless) = match mark {
                Mark::Read | Mark::Previous => ("finished=1", "NOT finished"),
                Mark::Unread => ("finished=0,progress=0,offset=0", "(finished OR progress!=0)"),
                Mark::Bookmark => ("bookmark=1", "NOT bookmark"),
                Mark::Unbookmark => ("bookmark=0", "bookmark"),
            };
            let changed = row::collect(
                tx,
                &format!(
                    "UPDATE chapter SET {set} WHERE id IN (SELECT value FROM json_each(?)) AND {unless} RETURNING id"
                ),
                [row::chapter_ids(&targets)],
                |r| r.get(0).map(ChapterId),
            )?;
            if auto && matches!(mark, Mark::Read | Mark::Previous) {
                for manga in &titles {
                    auto_state(tx, *manga, false)?;
                }
            }
            Ok(changed)
        })?;
        self.announce(&titles, &changed)?;
        Ok(changed)
    }
    /// Mark every chapter of these titles.
    pub fn mark_titles(&self, ids: &[MangaId], read: bool) -> Result<()> {
        self.flush_progress()?;
        let auto = self.policy().auto_state;
        self.write(|tx| {
            row::execute(
                tx,
                if read {
                    "UPDATE chapter SET finished=1 WHERE manga IN (SELECT value FROM json_each(?)) AND NOT finished"
                } else {
                    "UPDATE chapter SET finished=0,progress=0,offset=0 WHERE manga IN (SELECT value FROM json_each(?))
                     AND (finished OR progress!=0)"
                },
                &[&row::manga_ids(ids)],
            )?;
            if read && auto {
                for id in ids {
                    auto_state(tx, *id, false)?;
                }
            }
            Ok(())
        })?;
        for id in ids {
            self.emit(Event::Chapters(*id, Vec::new()));
        }
        self.changed(ids.to_vec());
        Ok(())
    }

    /// Tell who listens which chapters of which titles changed.
    pub(crate) fn announce(&self, titles: &[MangaId], chapters: &[ChapterId]) -> Result<()> {
        if chapters.is_empty() {
            return Ok(());
        }
        match titles {
            [one] => self.emit(Event::Chapters(*one, chapters.to_vec())),
            _ => {
                let owners = self.0.db.read(|db| {
                    row::collect(
                        db,
                        "SELECT manga,id FROM chapter WHERE id IN (SELECT value FROM json_each(?)) ORDER BY manga",
                        [row::chapter_ids(chapters)],
                        |r| Ok((MangaId(r.get(0)?), ChapterId(r.get(1)?))),
                    )
                })?;
                for same in owners.chunk_by(|a, b| a.0 == b.0) {
                    self.emit(Event::Chapters(
                        same[0].0,
                        same.iter().map(|c| c.1).collect(),
                    ));
                }
            }
        }
        self.changed(titles.to_vec());
        Ok(())
    }
}
pub(crate) fn load_chapter(db: &Connection, id: ChapterId) -> Result<Chapter> {
    Ok(db
        .prepare_cached(&format!(
            "SELECT {} FROM chapter c WHERE c.id=?",
            row::CHAPTER
        ))?
        .query_row([id.0], row::chapter)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Progress, testing::*};
    use proptest::prelude::*;
    use sumiya_core::{SourceChapter, SourceDetails, Timestamp};

    fn make(id: i64, number: Option<f64>, volume: Option<f64>, group: Option<&str>) -> Chapter {
        Chapter {
            id: ChapterId(id),
            number,
            volume,
            scanlator: group.map(str::to_owned),
            title: number.map_or_else(|| format!("Extra {id}"), |n| format!("Ch. {n}")),
            position: 1000 - id,
            ..Chapter::default()
        }
    }
    fn walk(mut list: Vec<Chapter>, from: i64) -> Vec<i64> {
        reading_order(&mut list);
        let mut at = ChapterId(from);
        let mut path = vec![from];
        while let Some(next) = neighbour(&list, at, true) {
            path.push(next.0);
            at = next;
            assert!(path.len() <= list.len());
        }
        path
    }

    #[test]
    fn the_same_group_goes_on_and_duplicates_are_skipped() {
        let (a, b) = (Some("A"), Some("B"));
        let mixed = vec![
            make(1, Some(1.), None, a),
            make(2, Some(1.), None, b),
            make(3, Some(2.), None, b),
            make(4, Some(2.), None, a),
            make(5, Some(3.), None, b),
            make(6, Some(4.), None, a),
            make(7, Some(4.), None, b),
        ];
        assert_eq!(walk(mixed.clone(), 1), [1, 4, 5, 7]);
        assert_eq!(walk(mixed.clone(), 2), [2, 3, 5, 7]);
        let mut order = mixed;
        reading_order(&mut order);
        assert_eq!(neighbour(&order, ChapterId(6), false), Some(ChapterId(5)));
        assert_eq!(neighbour(&order, ChapterId(5), false), Some(ChapterId(3)));
        assert_eq!(neighbour(&order, ChapterId(1), false), None);
        // One group listed after the other.
        let apart = vec![
            make(1, Some(1.), None, a),
            make(2, Some(2.), None, a),
            make(3, Some(1.), None, b),
            make(4, Some(2.), None, b),
            make(5, Some(3.), None, b),
        ];
        assert_eq!(walk(apart, 1), [1, 2, 5]);
    }
    #[test]
    fn numbering_that_starts_again_keeps_the_order_of_the_site() {
        let volumes = vec![
            make(1, Some(1.), Some(1.), None),
            make(2, Some(2.), Some(1.), None),
            make(3, Some(1.), Some(2.), None),
            make(4, Some(2.), Some(2.), None),
        ];
        assert_eq!(walk(volumes, 1), [1, 2, 3, 4]);
        let mut seasons = vec![
            make(1, Some(1.), None, Some("A")),
            make(2, Some(2.), None, Some("A")),
            make(3, Some(1.), None, Some("A")),
        ];
        seasons[2].title = "Season 2 Ch. 1".into();
        assert_eq!(walk(seasons, 1), [1, 2, 3]);
        let extras = vec![
            make(1, Some(1.), None, None),
            make(2, None, None, None),
            make(3, Some(2.), None, None),
        ];
        assert_eq!(walk(extras, 1), [1, 2, 3]);
    }
    proptest! {
        #[test]
        fn walking_visits_every_number_once(
            list in prop::collection::vec((0..12u8, prop::option::of(prop::sample::select(vec!["A", "B", "C"]))), 1..30)
        ) {
            let mut seen = std::collections::HashSet::new();
            let list: Vec<_> = list
                .into_iter()
                .filter(|c| seen.insert(*c))
                .enumerate()
                .map(|(i, (n, g))| make(i as i64 + 1, Some(n.into()), None, g))
                .collect();
            let mut order = list.clone();
            reading_order(&mut order);
            let path = walk(list.clone(), order[0].id.0);
            let numbers: Vec<_> = path
                .iter()
                .map(|id| list.iter().find(|c| c.id.0 == *id).unwrap().number.unwrap() as u8)
                .collect();
            let mut all: Vec<_> = seen.iter().map(|(n, _)| *n).collect();
            all.sort_unstable();
            all.dedup();
            prop_assert_eq!(numbers, all);
        }
    }

    #[test]
    fn resuming() {
        let mut list: Vec<_> = (1..=4)
            .map(|n| make(n, Some(n as f64), None, None))
            .collect();
        let at = |list: &[Chapter]| resume(list).map(|r| (r.chapter.0, r.page, r.started));
        assert_eq!(at(&list), Some((1, 0, false)));
        list[0].finished = true;
        assert_eq!(at(&list), Some((2, 0, false)));
        list[2].visited = Some(Timestamp(50));
        list[2].progress = 7;
        assert_eq!(at(&list), Some((3, 6, true)));
        list[2].finished = true;
        assert_eq!(at(&list), Some((4, 0, false)));
        list[3].finished = true;
        assert_eq!(at(&list), None);
        assert_eq!(resume(&[]), None);
        // Read in another group's version: it counts.
        let mut two = vec![
            make(1, Some(1.), None, Some("A")),
            make(2, Some(2.), None, Some("A")),
            make(3, Some(2.), None, Some("B")),
            make(4, Some(3.), None, Some("B")),
        ];
        two[0].visited = Some(Timestamp(1));
        two[0].finished = true;
        two[2].finished = true;
        assert_eq!(at(&two), Some((4, 0, false)));
    }

    #[test]
    fn marking_in_bulk() {
        let t = Fixture::new();
        let id = t.title(&["4", "3", "2", "1"]);
        let other = t.title_at("/o", "Other", &["1"]);
        let c = t.lib.chapters(id).unwrap();
        t.events();
        let done = t.lib.mark(&[c[1].id], Mark::Previous).unwrap();
        assert_eq!(done.len(), 2);
        assert_eq!(
            t.events(),
            [Event::Chapters(id, done), Event::Manga(vec![id])]
        );
        assert!(t.lib.mark(&[c[1].id], Mark::Previous).unwrap().is_empty());
        assert!(t.events().is_empty());
        let o = t.lib.chapters(other).unwrap()[0].id;
        t.lib.mark(&[c[0].id, o], Mark::Bookmark).unwrap();
        assert_eq!(t.lib.summary(other).unwrap().unwrap().counts.bookmarks, 1);
        t.lib.mark(&[c[3].id], Mark::Unread).unwrap();
        assert_eq!(t.lib.summary(id).unwrap().unwrap().counts.unread, 3);
        t.lib.mark_titles(&[id, other], true).unwrap();
        assert_eq!(t.lib.summary(id).unwrap().unwrap().counts.unread, 0);
    }

    #[test]
    fn hidden_groups_are_neither_listed_nor_counted() {
        let t = Fixture::new();
        let id = t.title(&["3", "2", "1"]);
        let c = t.lib.chapters(id).unwrap();
        let named = |id: ChapterId, group: &str| {
            t.lib
                .write(|tx| {
                    row::execute(
                        tx,
                        "UPDATE chapter SET scanlator=? WHERE id=?",
                        &[&group, &id.0],
                    )
                })
                .unwrap();
        };
        named(c[0].id, "A");
        named(c[1].id, "B");
        named(c[2].id, "A");
        let counts = || {
            let n = t.lib.summary(id).unwrap().unwrap().counts;
            (n.total, n.unread)
        };
        assert_eq!(counts(), (3, 3));
        t.lib
            .write(|tx| row::execute(tx, "UPDATE manga SET modified=0 WHERE id=?", &[&id.0]))
            .unwrap();
        t.events();
        t.lib.hide_group(id, "B", true).unwrap();
        let modified: i64 = t
            .lib
            .read(|db| {
                Ok(
                    db.query_row("SELECT modified FROM manga WHERE id=?", [id.0], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert!(modified > 0);
        t.lib.hide_group(id, "B", true).unwrap();
        assert_eq!(t.events(), [Event::Chapters(id, Vec::new())]);
        assert_eq!(t.lib.hidden_groups(id).unwrap(), ["B"]);
        assert_eq!(counts(), (2, 2));
        // Reading goes past it, and still starts from it when it was opened anyway.
        assert_eq!(t.lib.next_chapter(c[2].id).unwrap(), Some(c[0].id));
        assert_eq!(t.lib.next_chapter(c[1].id).unwrap(), Some(c[0].id));
        t.lib.mark(&[c[1].id], Mark::Read).unwrap();
        assert_eq!(counts(), (2, 2));
        // A chapter that changes hands follows its new group.
        named(c[2].id, "B");
        assert_eq!(counts(), (1, 1));
        t.lib.hide_group(id, "B", false).unwrap();
        assert_eq!(counts(), (3, 2));
    }

    #[test]
    fn states_follow_reading() {
        let t = Fixture::new();
        let id = t.title(&["2", "1"]);
        let c = t.lib.chapters(id).unwrap();
        let state = || t.lib.manga(id).unwrap().state;
        t.lib.progress(Progress {
            chapter: c[1].id,
            page: 0,
            offset: 0.,
            pages: 10,
        });
        t.lib.flush_progress().unwrap();
        assert_eq!(state(), ReadingState::Reading);
        t.lib.mark(&[c[0].id, c[1].id], Mark::Read).unwrap();
        // The work goes on, so having read everything is not the end.
        assert_eq!(state(), ReadingState::Reading);
        let mut details = SourceDetails {
            manga: sumiya_core::SourceManga {
                status: 4,
                ..item("/t", "T")
            },
            chapters: Vec::<SourceChapter>::new(),
        };
        t.lib.upsert_details(id, &details).unwrap();
        t.lib.mark(&[c[0].id], Mark::Unread).unwrap();
        t.lib.mark(&[c[0].id], Mark::Read).unwrap();
        assert_eq!(state(), ReadingState::Reading);
        details.manga.status = 2;
        t.lib.upsert_details(id, &details).unwrap();
        t.lib.mark(&[c[0].id], Mark::Unread).unwrap();
        t.lib.progress(Progress {
            chapter: c[0].id,
            page: 9,
            offset: 0.,
            pages: 10,
        });
        t.lib.flush_progress().unwrap();
        assert_eq!(state(), ReadingState::Completed);
        details.chapters.push(chapter("/3", "Extra", 3.));
        let extra = t.lib.upsert_details(id, &details).unwrap().new[0];
        t.lib.progress(Progress {
            chapter: extra,
            page: 2,
            offset: 0.,
            pages: 10,
        });
        t.lib.flush_progress().unwrap();
        assert_eq!(state(), ReadingState::Reading);
        assert_eq!(t.lib.continue_reading(1).unwrap()[0].1.chapter, extra);
        // A state chosen by hand is not touched when the setting is off.
        t.lib.set_state(&[id], ReadingState::Planned).unwrap();
        t.settings(|s| s.library.auto_state = false);
        t.lib.progress(Progress {
            chapter: c[0].id,
            page: 3,
            offset: 0.,
            pages: 10,
        });
        t.lib.flush_progress().unwrap();
        assert_eq!(state(), ReadingState::Planned);
    }

    #[test]
    fn continuing_from_the_home_page() {
        let t = Fixture::new();
        let (a, b, c) = (
            t.title_at("/a", "A", &["2", "1"]),
            t.title_at("/b", "B", &["1"]),
            t.title_at("/c", "C", &["1"]),
        );
        for (n, id) in [a, b, c].into_iter().enumerate() {
            let first = t.lib.chapters(id).unwrap().last().unwrap().id;
            t.lib.progress(Progress {
                chapter: first,
                page: if id == b { 9 } else { 2 },
                offset: 0.5,
                pages: 10,
            });
            t.lib.flush_progress().unwrap();
            t.lib
                .database()
                .write(|tx| {
                    row::execute(
                        tx,
                        "UPDATE chapter SET visited=? WHERE id=?",
                        &[&(100 + n as i64), &first.0],
                    )
                })
                .unwrap();
        }
        let list = t.lib.continue_reading(5).unwrap();
        assert_eq!(
            list.iter().map(|(m, r)| (m.id, r.page)).collect::<Vec<_>>(),
            [(c, 2), (a, 2)]
        );
        assert_eq!(list[0].1.offset, 0.5);
    }
}
