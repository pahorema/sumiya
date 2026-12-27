//! Time spent reading, measured from what happens on screen.
use crate::{Library, Policy, lock, row};
use std::{
    collections::{BTreeSet, HashMap},
    ops::RangeInclusive,
    sync::atomic::Ordering,
    time::Duration,
};
use sumiya_core::{ChapterId, Ctl, Event, MangaId, Priority, Result, Settings, Timestamp};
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
    /// Visibility belongs to the window, not the chapter that happened to be open.
    hidden: bool,
}
#[derive(Debug)]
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
            let gap = now.saturating_sub(open.counted);
            let limit = if self.hidden { Self::AWAY } else { Self::IDLE }.as_millis() as i64;
            if gap > limit || gap < 0 {
                // Asleep, gone, or the clock was changed: the stretch ended back then.
                if !self.hidden && gap > 0 {
                    open.advance(open.counted + limit);
                }
                ended = self.open.take().and_then(Open::record);
            } else if !self.hidden {
                open.advance(now);
            } else if event == Activity::Visible {
                open.counted = now;
                open.shown = now;
            }
        }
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
                    pages,
                    count,
                });
            }
            Activity::Input => {}
            Activity::Hidden => self.hidden = true,
            Activity::Visible => self.hidden = false,
            Activity::Closed => {
                self.view = None;
                self.hidden = false;
                return self.open.take().and_then(Open::record).or(ended);
            }
        }
        // A render or input in the background neither starts reading nor resets
        // the absence timer. Keep the latest view for the return to this window.
        if self.hidden {
            return ended;
        }
        let Some(view) = &self.view else { return ended };
        if self.open.as_ref().is_some_and(|o| {
            o.chapter != view.chapter
                || o.manga != view.manga
                || o.active >= Self::PIECE.as_millis() as i64
        }) {
            ended = self.open.take().and_then(Open::record);
        }
        let open = self.open.get_or_insert_with(|| Open {
            manga: view.manga,
            chapter: view.chapter,
            started: now,
            counted: now,
            active: 0,
            seen: BTreeSet::new(),
            pages: view.pages.clone(),
            shown: now,
            count: view.count,
            completed: false,
        });
        open.count = view.count;
        if open.pages != view.pages {
            open.pages = view.pages.clone();
            open.shown = now;
        }
        ended
    }
    /// Forget the current stretch, including the view an input could reopen.
    pub fn discard(&mut self) {
        self.open = None;
        self.view = None;
    }
}
impl Open {
    fn record(self) -> Option<SessionRecord> {
        let seconds = (self.active + 500) / 1000;
        (seconds >= 3 && !self.seen.is_empty()).then(|| SessionRecord {
            manga: self.manga,
            chapter: self.chapter,
            started: Timestamp(self.started.div_euclid(1000)),
            seconds: seconds.min(86_400) as u32,
            pages: self.seen.len() as u32,
            completed: self.completed,
        })
    }
    fn advance(&mut self, now: i64) {
        self.active += now - self.counted;
        self.counted = now;
        if now - self.shown >= SessionTracker::GLANCE {
            // The strip can show a few pages at once, never hundreds.
            let end = (*self.pages.end()).min(self.pages.start().saturating_add(16));
            self.seen.extend(*self.pages.start()..=end);
            self.completed |= self.count > 0 && end >= self.count - 1;
        }
    }
}

impl Policy {
    fn measures(self) -> bool {
        self.statistics && !self.incognito
    }
}

#[derive(Default)]
pub(super) struct Sessions {
    readers: HashMap<u64, SessionTracker>,
    /// While a standalone library is waiting for its settings, only that
    /// revision can authorise the views and records accumulated in the meantime.
    unverified: Option<u64>,
    pending: Vec<(SessionRecord, Option<u64>)>,
    scheduled: bool,
}

impl Sessions {
    fn resolve(&mut self, policy: Option<Policy>, revision: u64) {
        if let Some(expected) = self.unverified {
            if expected != revision || policy.is_some_and(|p| !p.measures()) {
                for tracker in self.readers.values_mut() {
                    tracker.discard();
                }
            }
            if expected != revision || policy.is_some() {
                self.unverified = None;
            }
        }
    }

    fn finish(&mut self, now: i64) {
        self.readers.retain(|_, tracker| {
            let hidden = tracker.hidden;
            if let Some(record) = tracker.feed(now, Activity::Closed) {
                self.pending.push((record, self.unverified));
            }
            // Even across a privacy switch, only Visible brings a window back.
            tracker.hidden = hidden;
            hidden
        });
    }
}

impl Library {
    /// Follow the application's live settings, not the last asynchronous disk
    /// write. Finish public stretches at the boundary, before any private view.
    pub fn apply_settings(&self, settings: &Settings) {
        self.apply_at(settings, millis());
    }

    fn apply_at(&self, settings: &Settings, now: i64) {
        let policy = Policy::from(settings);
        let mut sessions = lock(&self.0.sessions);
        let mut cache = lock(&self.0.policy);
        if cache.events.take().is_some() {
            cache.revision += 1;
        }
        let before = cache.known.replace(policy);
        let revision = cache.revision;
        drop(cache);
        sessions.resolve(Some(policy), revision);
        if before.is_some_and(Policy::measures) && !policy.measures() {
            sessions.finish(now);
            self.schedule_sessions(&mut sessions, Duration::ZERO);
        }
    }

    /// Events for the same reader screen share a key until it closes. Returns
    /// at once, from any thread, even while the database is busy.
    pub fn track(&self, reader: u64, event: Activity) {
        self.track_at(reader, millis(), event);
    }

    fn track_at(&self, reader: u64, now: i64, event: Activity) {
        let mut sessions = lock(&self.0.sessions);
        let (policy, revision) = self.policy_now();
        sessions.resolve(policy, revision);
        if policy.is_none() {
            sessions.unverified = Some(revision);
            self.warm();
        }
        if policy.is_some_and(|p| !p.measures()) {
            match event {
                Activity::Hidden => {
                    let tracker = sessions.readers.entry(reader).or_default();
                    tracker.discard();
                    tracker.hidden = true;
                }
                Activity::Visible | Activity::Closed => {
                    sessions.readers.remove(&reader);
                }
                _ => {
                    if let Some(tracker) = sessions.readers.get_mut(&reader) {
                        tracker.discard();
                    }
                }
            }
            return;
        }
        let ended = if event == Activity::Closed {
            sessions
                .readers
                .remove(&reader)
                .and_then(|mut t| t.feed(now, event))
        } else {
            sessions.readers.entry(reader).or_default().feed(now, event)
        };
        if let Some(record) = ended {
            let unverified = sessions.unverified;
            sessions.pending.push((record, unverified));
            self.schedule_sessions(&mut sessions, Duration::ZERO);
        }
    }

    /// A delayed write must neither drop public records on entering incognito
    /// nor resurrect records after a clear. The queue stays visible to both.
    fn schedule_sessions(&self, sessions: &mut Sessions, delay: Duration) {
        if sessions.pending.is_empty() || sessions.scheduled {
            return;
        }
        sessions.scheduled = true;
        let library = self.clone();
        self.0.exec.vital(async move {
            let exec = library.0.exec.clone();
            if !delay.is_zero() {
                tokio::select! {
                    () = tokio::time::sleep(delay) => {}
                    () = exec.stopping().cancelled() => {}
                }
            }
            let work = move || library.flush_sessions();
            if let Err(e) = exec.disk(&Ctl::new(Priority::Background), work).await {
                tracing::error!("saving a reading session: {e:#}");
            }
        });
    }

    fn flush_sessions(&self) -> Result<()> {
        let _settling = lock(&self.0.settling);
        let mut batch = {
            let mut sessions = lock(&self.0.sessions);
            sessions.scheduled = false;
            std::mem::take(&mut sessions.pending)
        };
        if batch.iter().any(|(_, revision)| revision.is_some()) {
            let (policy, revision) = self.read_policy();
            batch.retain_mut(|(_, at)| {
                at.take()
                    .is_none_or(|at| at == revision && policy.measures())
            });
        }
        if batch.is_empty() {
            return Ok(());
        }
        let mut touched = Vec::with_capacity(batch.len());
        let written = self.write(|tx| {
            for (record, _) in &batch {
                if save(tx, record)? {
                    touched.push(record.manga);
                }
            }
            Ok(())
        });
        if let Err(e) = written {
            let mut sessions = lock(&self.0.sessions);
            sessions.pending.extend(batch);
            if !self.0.exec.stopping().is_cancelled() {
                self.schedule_sessions(&mut sessions, crate::RETRY);
            }
            return Err(e);
        }
        touched.sort_unstable();
        touched.dedup();
        self.changed(touched);
        Ok(())
    }

    /// Read standalone settings in the background and drop unapproved views.
    pub(crate) fn warm(&self) {
        if self.0.warming.swap(true, Ordering::AcqRel) {
            return;
        }
        let library = self.clone();
        self.0.exec.spawn(async move {
            let exec = library.0.exec.clone();
            let work = library.clone();
            let read = move || {
                let (policy, revision) = work.read_policy();
                let mut sessions = lock(&work.0.sessions);
                if sessions.unverified == Some(revision) {
                    sessions.resolve(Some(policy), revision);
                }
                Ok(())
            };
            let _ = exec.disk(&Ctl::new(Priority::Adjacent), read).await;
            library.0.warming.store(false, Ordering::Release);
        });
    }

    /// Write a finished stretch of reading.
    pub fn save_session(&self, record: &SessionRecord) -> Result<()> {
        if !self.policy().measures() {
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
        let _settling = lock(&self.0.settling);
        self.write(|tx| {
            row::execute(
                tx,
                "DELETE FROM session WHERE ?1 IS NULL OR manga=?1",
                &[&title.map(|id| id.0)],
            )
        })?;
        let mut sessions = lock(&self.0.sessions);
        sessions
            .pending
            .retain(|(r, _)| title.is_some_and(|id| r.manga != id));
        for tracker in sessions.readers.values_mut() {
            if title.is_none_or(|id| tracker.view.as_ref().is_some_and(|v| v.manga == id)) {
                tracker.view = None;
            }
            if title.is_none_or(|id| tracker.open.as_ref().is_some_and(|o| o.manga == id)) {
                tracker.open = None;
            }
        }
        drop(sessions);
        self.emit(Event::Library);
        Ok(())
    }
    /// Save up to now without losing what is on screen when the window returns.
    pub fn checkpoint_sessions(&self) {
        let mut sessions = lock(&self.0.sessions);
        let now = millis();
        let Sessions {
            readers,
            pending,
            unverified,
            ..
        } = &mut *sessions;
        for tracker in readers.values_mut() {
            let hidden = tracker.hidden;
            let ended = tracker
                .feed(now, Activity::Hidden)
                .or_else(|| tracker.open.take().and_then(Open::record));
            tracker.hidden = hidden;
            if let Some(record) = ended {
                pending.push((record, *unverified));
            }
        }
        self.schedule_sessions(&mut sessions, Duration::ZERO);
    }

    /// End every open stretch at application shutdown.
    pub fn end_session(&self) {
        let mut sessions = lock(&self.0.sessions);
        sessions.finish(millis());
        self.schedule_sessions(&mut sessions, Duration::ZERO);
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
    fn background_updates_do_not_start_reading_or_extend_a_pause() {
        let mut s = SessionTracker::default();
        s.feed(START, Activity::Hidden);
        s.feed(START + 1_000, view(1, 0));
        s.feed(START + 41_000, Activity::Input);
        s.feed(START + 60_000, Activity::Visible);
        s.feed(START + 70_000, Activity::Hidden);
        s.feed(START + 160_000, view(1, 9));
        let first = s.feed(START + 200_000, Activity::Input).unwrap();
        assert_eq!(
            (first.seconds, first.pages, first.completed),
            (10, 1, false)
        );
        s.feed(START + 210_000, Activity::Visible);
        let last = s.feed(START + 215_000, Activity::Closed).unwrap();
        assert_eq!((last.seconds, last.pages, last.completed), (5, 1, true));
    }

    #[test]
    fn discarded_view_is_not_reopened_by_input() {
        let mut s = SessionTracker::default();
        s.feed(START, view(1, 9));
        s.discard();
        s.feed(START + 10_000, Activity::Input);
        assert_eq!(s.feed(START + 30_000, Activity::Closed), None);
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

    fn reading(t: &Fixture, manga: MangaId) -> Activity {
        Activity::View {
            manga,
            chapter: t.lib.chapters(manga).unwrap()[0].id,
            pages: 0..=0,
            count: 10,
        }
    }

    #[test]
    fn putting_the_window_away_saves_time_and_keeps_the_view_for_its_return() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        t.lib.apply_settings(&Settings::default());
        t.lib.track_at(1, START, reading(&t, id));
        t.lib.track_at(1, START + 10_000, Activity::Hidden);
        t.lib.checkpoint_sessions();
        t.lib.flush_sessions().unwrap();
        assert_eq!(t.lib.get(id).unwrap().seconds, 10);
        t.lib.track_at(1, START + 20_000, Activity::Input);
        t.lib.track_at(1, START + 40_000, Activity::Visible);
        t.lib.track_at(1, START + 45_000, Activity::Closed);
        t.lib.flush_sessions().unwrap();
        assert_eq!(t.lib.get(id).unwrap().seconds, 15);
    }

    #[test]
    fn a_failed_write_is_retried_after_the_reader_closes() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        t.lib.apply_settings(&Settings::default());
        t.fail_once("INSERT ON session");
        t.lib.track_at(1, START, reading(&t, id));
        t.lib.track_at(1, START + 10_000, Activity::Closed);
        t.wait(|| t.lib.get(id).unwrap().seconds == 10);
    }

    #[test]
    fn closing_a_background_window_does_not_close_the_other_reader() {
        let t = Fixture::new();
        let a = t.title_at("/a", "A", &["1"]);
        let b = t.title_at("/b", "B", &["1"]);
        t.lib.apply_settings(&Settings::default());
        t.lib.track_at(1, START, reading(&t, a));
        t.lib.track_at(1, START + 10_000, Activity::Hidden);
        t.lib.track_at(2, START + 11_000, reading(&t, b));
        t.lib.track_at(1, START + 15_000, Activity::Closed);
        t.lib.track_at(2, START + 24_000, Activity::Closed);
        t.lib.flush_sessions().unwrap();
        assert_eq!(t.lib.get(a).unwrap().seconds, 10);
        assert_eq!(t.lib.get(b).unwrap().seconds, 13);
    }

    #[test]
    fn only_the_public_part_of_each_stretch_is_saved() {
        let t = Fixture::new();
        let a = t.title_at("/a", "A", &["1"]);
        let b = t.title_at("/b", "B", &["1"]);
        let mut settings = Settings::default();
        t.lib.apply_at(&settings, START);
        t.lib.track_at(1, START, reading(&t, a));
        settings.privacy.incognito = true;
        t.lib.apply_at(&settings, START + 5_000);
        t.lib.track_at(1, START + 6_000, reading(&t, b));
        settings.privacy.incognito = false;
        t.lib.apply_at(&settings, START + 18_000);
        t.lib.track_at(1, START + 19_000, Activity::Input);
        t.lib.track_at(1, START + 30_000, reading(&t, a));
        settings.privacy.statistics = false;
        t.lib.apply_at(&settings, START + 38_000);
        t.lib.track_at(1, START + 39_000, reading(&t, b));
        t.lib.track_at(1, START + 48_000, Activity::Closed);
        t.lib.flush_sessions().unwrap();
        assert_eq!(t.lib.get(a).unwrap().seconds, 13);
        assert_eq!(t.lib.get(b).unwrap().seconds, 0);
    }

    #[test]
    fn clearing_a_title_cancels_its_queued_writes_but_preserves_other_windows() {
        use std::sync::mpsc;
        let t = Fixture::new();
        let a = t.title_at("/a", "A", &["1"]);
        let b = t.title_at("/b", "B", &["1"]);
        t.lib.apply_settings(&Settings::default());
        // Hold both disk workers until the clear has committed.
        let (ready, entered) = mpsc::channel();
        let mut gates = Vec::new();
        for _ in 0..2 {
            let ready = ready.clone();
            let (release, wait) = mpsc::channel::<()>();
            gates.push(release);
            t.exec
                .disk_pool()
                .post(&Ctl::new(Priority::Visible), move || {
                    ready.send(()).unwrap();
                    let _ = wait.recv();
                })
                .unwrap();
        }
        for _ in 0..2 {
            entered.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        t.lib.track_at(1, START, reading(&t, a));
        t.lib.track_at(1, START + 5_000, Activity::Closed);
        t.lib.track_at(2, START + 6_000, reading(&t, b));
        t.lib.track_at(3, START + 7_000, reading(&t, a));
        t.lib.clear_statistics(Some(a)).unwrap();
        t.lib.track_at(2, START + 16_000, Activity::Closed);
        t.lib.track_at(3, START + 17_000, Activity::Closed);
        drop(gates);
        assert!(t.exec.shutdown(Duration::from_secs(10)));
        assert_eq!(t.lib.get(a).unwrap().seconds, 0);
        assert_eq!(t.lib.get(b).unwrap().seconds, 10);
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
            t.lib.track(
                1,
                Activity::View {
                    manga: id,
                    chapter: c,
                    pages: 0..=0,
                    count: 1,
                },
            );
            t.lib.track(1, Activity::Closed);
        }
        assert_eq!(t.lib.get(id).unwrap().seconds, 60);
        t.lib.clear_statistics(Some(id)).unwrap();
        assert_eq!(t.lib.get(id).unwrap().seconds, 0);
    }
}
