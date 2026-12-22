//! Time spent reading, measured from what happens on screen.
use crate::{Library, lock, row};
use std::{collections::BTreeSet, ops::RangeInclusive, sync::atomic::Ordering, time::Duration};
use sumiya_core::{ChapterId, Ctl, Event, MangaId, Priority, Result, Timestamp};
use sumiya_database::{Connection, OptionalExtension, params};

/// Something the reader did, or stopped doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Activity {
    /// These pages, counted from zero, are on screen now. Repeat it as often as
    /// convenient: the same view again only proves that someone is there.
    View {
        manga: MangaId,
        chapter: ChapterId,
        pages: RangeInclusive<u32>,
        count: u32,
    },
    /// A key, a wheel turn, a movement of the pointer.
    Input,
    /// The window is covered, minimised, or another one has the keyboard.
    Hidden,
    Visible,
    /// The chapter was closed.
    Closed,
}

/// One stretch of reading of one chapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionRecord {
    pub manga: MangaId,
    pub chapter: ChapterId,
    pub started: Timestamp,
    pub seconds: u32,
    /// Different pages looked at.
    pub pages: u32,
    /// The last page was reached.
    pub completed: bool,
}

/// Turns [`Activity`] into [`SessionRecord`]s. It has no clock of its own: every event
/// comes with the time it happened, in milliseconds since the epoch.
#[derive(Debug, Default)]
pub struct SessionTracker {
    open: Option<Open>,
    /// What is on screen, to go on from when someone comes back to it.
    view: Option<View>,
}
#[derive(Clone, Debug)]
struct View {
    manga: MangaId,
    chapter: ChapterId,
    pages: RangeInclusive<u32>,
    count: u32,
}
#[derive(Debug)]
struct Open {
    manga: MangaId,
    chapter: ChapterId,
    started: i64,
    /// Up to when time has been counted.
    counted: i64,
    active: i64,
    seen: BTreeSet<u32>,
    pages: RangeInclusive<u32>,
    /// When the pages on screen appeared.
    shown: i64,
    count: u32,
    hidden: bool,
    completed: bool,
}

impl SessionTracker {
    /// Nobody looks at one page for longer without touching anything.
    pub const IDLE: Duration = Duration::from_secs(4 * 60);
    /// A shorter look elsewhere does not end a stretch.
    pub const AWAY: Duration = Duration::from_secs(2 * 60);
    /// Long stretches are written in pieces, so a crash costs little. Statistics join
    /// pieces that touch.
    pub const PIECE: Duration = Duration::from_secs(10 * 60);
    /// A page that only flew by was not read.
    const GLANCE: i64 = 400;

    /// Take note of an event. Returns the stretch it ended, if any.
    pub fn feed(&mut self, now: i64, event: Activity) -> Option<SessionRecord> {
        let mut ended = None;
        if let Some(open) = &mut self.open {
            let gap = now - open.counted;
            let limit = if open.hidden { Self::AWAY } else { Self::IDLE }.as_millis() as i64;
            if gap > limit || gap < 0 {
                // Asleep, gone, or the clock was changed: the stretch ended back then.
                if !open.hidden {
                    open.advance(open.counted + if gap < 0 { 0 } else { limit });
                }
                ended = self.end();
            } else if open.hidden {
                open.counted = now;
                open.shown = now;
            } else {
                open.advance(now);
            }
        }
        let event = match (event, &self.view) {
            // Back after a long pause: a new stretch starts where the old one ended.
            (Activity::Input | Activity::Visible, Some(v)) if self.open.is_none() => {
                let View {
                    manga,
                    chapter,
                    pages,
                    count,
                } = v.clone();
                Activity::View {
                    manga,
                    chapter,
                    pages,
                    count,
                }
            }
            (event, _) => event,
        };
        match event {
            Activity::View {
                manga,
                chapter,
                pages,
                count,
            } => {
                self.view = Some(View {
                    manga,
                    chapter,
                    pages: pages.clone(),
                    count,
                });
                let long = |o: &Open| o.active >= Self::PIECE.as_millis() as i64;
                if self
                    .open
                    .as_ref()
                    .is_some_and(|o| o.chapter != chapter || long(o))
                {
                    // Two events cannot both end something: after a gap nothing is open.
                    ended = self.end().or(ended);
                }
                let open = self.open.get_or_insert_with(|| Open {
                    manga,
                    chapter,
                    started: now,
                    counted: now,
                    active: 0,
                    seen: BTreeSet::new(),
                    pages: pages.clone(),
                    shown: now,
                    count,
                    hidden: false,
                    completed: false,
                });
                open.hidden = false;
                open.count = count;
                if open.pages != pages {
                    open.pages = pages;
                    open.shown = now;
                }
            }
            Activity::Input => {}
            Activity::Hidden => {
                if let Some(open) = &mut self.open {
                    open.hidden = true;
                }
            }
            Activity::Visible => {
                if let Some(open) = &mut self.open {
                    open.hidden = false;
                }
            }
            Activity::Closed => {
                self.view = None;
                ended = self.end().or(ended);
            }
        }
        ended
    }
    /// Forget the current stretch.
    pub fn discard(&mut self) {
        self.open = None;
    }
    fn end(&mut self) -> Option<SessionRecord> {
        let open = self.open.take()?;
        let seconds = (open.active + 500) / 1000;
        (seconds >= 3 && !open.seen.is_empty()).then(|| SessionRecord {
            manga: open.manga,
            chapter: open.chapter,
            started: Timestamp(open.started.div_euclid(1000)),
            seconds: seconds.min(86_400) as u32,
            pages: open.seen.len() as u32,
            completed: open.completed,
        })
    }
}
impl Open {
    fn advance(&mut self, now: i64) {
        self.active += now - self.counted;
        self.counted = now;
        if now - self.shown >= SessionTracker::GLANCE {
            // The strip can show a few pages at once, never hundreds.
            let end = (*self.pages.end()).min(self.pages.start().saturating_add(16));
            self.seen.extend(*self.pages.start()..=end);
            self.completed |= self.count > 0 && end + 1 >= self.count;
        }
    }
}

impl Library {
    /// Tell the time keeper what is going on in the reader. Returns at once, from any
    /// thread. Nothing is measured in incognito or with statistics turned off.
    pub fn track(&self, event: Activity) {
        let mut tracker = lock(&self.0.tracker);
        let wanted = self.policy_now().map(|p| p.statistics && !p.incognito);
        if wanted.is_none() {
            self.warm();
        }
        if wanted == Some(false) {
            tracker.discard();
            return;
        }
        let Some(record) = tracker.feed(millis(), event) else {
            return;
        };
        drop(tracker);
        let library = self.clone();
        self.0.exec.vital(async move {
            let exec = library.0.exec.clone();
            let work = move || library.save_session(&record);
            if let Err(e) = exec.disk(&Ctl::new(Priority::Background), work).await {
                tracing::error!("saving a reading session: {e:#}");
            }
        });
    }

    /// Read the settings in the background, and drop what was measured in the meantime
    /// when it turns out that nothing should be.
    pub(crate) fn warm(&self) {
        if self.0.warming.swap(true, Ordering::AcqRel) {
            return;
        }
        let library = self.clone();
        self.0.exec.spawn(async move {
            let exec = library.0.exec.clone();
            let work = library.clone();
            let read = move || {
                let policy = work.policy();
                if policy.incognito || !policy.statistics {
                    lock(&work.0.tracker).discard();
                }
                Ok(())
            };
            let _ = exec.disk(&Ctl::new(Priority::Adjacent), read).await;
            library.0.warming.store(false, Ordering::Release);
        });
    }

    /// Write a finished stretch of reading.
    pub fn save_session(&self, record: &SessionRecord) -> Result<()> {
        let policy = self.policy();
        if policy.incognito || !policy.statistics {
            return Ok(());
        }
        let saved = self.write(|tx| save(tx, record))?;
        if saved {
            self.changed(vec![record.manga]);
        }
        Ok(())
    }
    /// Forget all reading times, of one title or of everything.
    pub fn clear_statistics(&self, title: Option<MangaId>) -> Result<()> {
        lock(&self.0.tracker).discard();
        self.write(|tx| {
            row::execute(
                tx,
                "DELETE FROM session WHERE ?1 IS NULL OR manga=?1",
                &[&title.map(|id| id.0)],
            )
        })?;
        self.emit(Event::Library);
        Ok(())
    }
    /// End the current stretch and write it, without waiting for the reader to close
    /// the chapter. For the end of the application.
    pub fn end_session(&self) {
        self.track(Activity::Closed);
    }
}

fn millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn save(db: &Connection, r: &SessionRecord) -> Result<bool> {
    let title = db
        .prepare_cached(
            "SELECT m.title,m.source,m.language FROM chapter c JOIN manga m ON m.id=c.manga WHERE c.id=?1 AND m.id=?2",
        )?
        .query_row([r.chapter.0, r.manga.0], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<String>>(2)?))
        })
        .optional()?;
    let Some((title, source, language)) = title else {
        return Ok(false);
    };
    db.prepare_cached(
        "INSERT INTO session(manga,chapter,title,source,language,started,seconds,pages,completed) VALUES(?,?,?,?,?,?,?,?,?)",
    )?
    .execute(params![
        r.manga.0,
        r.chapter.0,
        title,
        source,
        language,
        r.started.0,
        r.seconds,
        r.pages,
        r.completed
    ])?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use proptest::prelude::*;

    const START: i64 = 1_700_000_000_000;
    fn view(chapter: i64, page: u32) -> Activity {
        Activity::View {
            manga: MangaId(1),
            chapter: ChapterId(chapter),
            pages: page..=page,
            count: 10,
        }
    }

    #[test]
    fn counts_reading_and_nothing_else() {
        let mut s = SessionTracker::default();
        let mut now = START;
        for page in 0..5 {
            assert_eq!(s.feed(now, view(1, page)), None);
            now += 20_000;
        }
        // Someone at the door: an hour with the page open counts as four minutes.
        now += 3_600_000;
        let first = s.feed(now, view(1, 5)).unwrap();
        assert_eq!(
            (first.seconds, first.pages, first.completed),
            (80 + 240, 5, false)
        );
        assert_eq!(first.started, Timestamp(START / 1000));
        // A short look at another window is not counted and does not split.
        now += 10_000;
        s.feed(now, Activity::Hidden);
        now += 60_000;
        s.feed(now, Activity::Visible);
        now += 10_000;
        s.feed(now, view(1, 9));
        now += 5_000;
        // The next chapter ends this one.
        let second = s.feed(now, view(2, 0)).unwrap();
        assert_eq!(
            (second.seconds, second.pages, second.completed),
            (25, 2, true)
        );
        now += 9_000;
        s.feed(now, Activity::Hidden);
        // A long absence ends it where it was left, and coming back starts another.
        now += 3_600_000;
        let third = s.feed(now, Activity::Visible).unwrap();
        assert_eq!((third.chapter, third.seconds), (ChapterId(2), 9));
        now += 30_000;
        assert_eq!(s.feed(now, Activity::Closed).unwrap().seconds, 30);
        assert_eq!(s.feed(now, Activity::Input), None);
        assert_eq!(s.feed(now + 60_000, Activity::Closed), None);
    }
    #[test]
    fn pages_that_fly_by_are_not_read() {
        let mut s = SessionTracker::default();
        for page in 0..10 {
            s.feed(START + i64::from(page) * 100, view(1, page));
        }
        s.feed(START + 6_000, Activity::Input);
        let r = s.feed(START + 6_500, Activity::Closed).unwrap();
        assert_eq!((r.pages, r.completed), (1, true));
        // Opening and closing at once leaves nothing.
        s.feed(START, view(1, 0));
        assert_eq!(s.feed(START + 1_000, Activity::Closed), None);
    }
    #[test]
    fn long_stretches_come_in_pieces() {
        let mut s = SessionTracker::default();
        let mut pieces = Vec::new();
        for minute in 0..60 {
            pieces.extend(s.feed(START + minute * 60_000, view(1, (minute % 10) as u32)));
        }
        pieces.extend(s.feed(START + 3_600_000, Activity::Closed));
        assert_eq!(pieces.len(), 6);
        assert_eq!(pieces.iter().map(|p| p.seconds).sum::<u32>(), 3600);
        assert!(
            pieces
                .windows(2)
                .all(|w| w[0].started.0 + i64::from(w[0].seconds) == w[1].started.0)
        );
    }
    proptest! {
        #[test]
        fn time_is_never_invented(events in prop::collection::vec((0..700_000i64, 0..6u8, 0..3i64, 0..10u32), 0..60)) {
            let mut s = SessionTracker::default();
            let mut now = START;
            let mut total = 0;
            for (gap, what, chapter, page) in events {
                now += gap;
                let event = match what {
                    0 => Activity::Hidden,
                    1 => Activity::Visible,
                    2 => Activity::Input,
                    3 => Activity::Closed,
                    _ => view(chapter, page),
                };
                if let Some(r) = s.feed(now, event) {
                    prop_assert!(r.pages >= 1 && r.pages <= 10 && r.seconds >= 3);
                    prop_assert!((r.started.0 + i64::from(r.seconds)) * 1000 <= now + 1000);
                    total += i64::from(r.seconds);
                }
            }
            prop_assert!(total * 1000 <= now - START + 60_000);
        }
    }

    #[test]
    fn written_unless_private() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        let c = t.lib.chapters(id).unwrap()[0].id;
        let record = SessionRecord {
            manga: id,
            chapter: c,
            started: Timestamp(1_700_000_000),
            seconds: 60,
            pages: 5,
            completed: true,
        };
        t.lib.save_session(&record).unwrap();
        assert_eq!(t.lib.get(id).unwrap().seconds, 60);
        for private in [true, false] {
            t.settings(|s| {
                s.privacy.incognito = private;
                s.privacy.statistics = private;
            });
            t.lib.save_session(&record).unwrap();
            t.lib.track(Activity::View {
                manga: id,
                chapter: c,
                pages: 0..=0,
                count: 1,
            });
            t.lib.track(Activity::Closed);
        }
        assert_eq!(t.lib.get(id).unwrap().seconds, 60);
        t.lib.clear_statistics(Some(id)).unwrap();
        assert_eq!(t.lib.get(id).unwrap().seconds, 0);
    }
}
