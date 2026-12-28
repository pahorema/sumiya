//! Live figures. Nothing here touches the disk: the database only hears about progress
//! every couple of seconds.
use serde::Serialize;
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};
use sumiya_core::{ChapterId, Download, DownloadProgress, DownloadState, MangaId, Timestamp};

const WINDOW: Duration = Duration::from_secs(10);

/// Speed over the last few seconds.
#[derive(Debug, Default)]
pub(crate) struct Meter(VecDeque<(Instant, u64)>);
impl Meter {
    pub fn add(&mut self, now: Instant, bytes: u64) {
        self.0.push_back((now, bytes));
        self.trim(now);
    }
    fn trim(&mut self, now: Instant) {
        while self.0.front().is_some_and(|(t, _)| now - *t > WINDOW) {
            self.0.pop_front();
        }
    }
    pub fn rate(&mut self, now: Instant) -> u64 {
        self.trim(now);
        let Some((first, _)) = self.0.front() else {
            return 0;
        };
        let sum: u64 = self.0.iter().map(|(_, b)| b).sum();
        // A single arrival says nothing about speed until some time has gone by.
        let seconds = (now - *first).as_secs_f64().max(1.);
        (sum as f64 / seconds) as u64
    }
}

/// Bytes the reader allows per second. Pages are paid for after they arrive, because
/// their size is only known then; the next request waits until the debt is gone.
#[derive(Debug)]
pub(crate) struct Bucket {
    balance: f64,
    updated: Instant,
}
impl Bucket {
    pub fn new(now: Instant) -> Self {
        Self {
            balance: 0.,
            updated: now,
        }
    }
    fn refill(&mut self, now: Instant, rate: f64) {
        let gained = (now - self.updated).as_secs_f64() * rate;
        self.updated = now;
        // At most two seconds of credit, or an idle hour would end in a burst.
        self.balance = (self.balance + gained).min(rate * 2.);
    }
    pub fn spend(&mut self, now: Instant, rate: u64, bytes: u64) {
        if rate > 0 {
            self.refill(now, rate as f64);
            self.balance -= bytes as f64;
        }
    }
    /// How long to wait before asking for more.
    pub fn delay(&mut self, now: Instant, rate: u64) -> Duration {
        if rate == 0 {
            self.balance = 0.;
            self.updated = now;
            return Duration::ZERO;
        }
        self.refill(now, rate as f64);
        Duration::from_secs_f64((-self.balance / rate as f64).clamp(0., 3600.))
    }
}

#[derive(Debug)]
pub(crate) struct Job {
    pub manga: MangaId,
    pub pages: Option<u32>,
    pub completed: u32,
    pub bytes: u64,
    meter: Meter,
}
#[derive(Debug, Default)]
pub(crate) struct Live {
    pub jobs: HashMap<ChapterId, Job>,
    total: Meter,
}
impl Live {
    pub fn start(&mut self, chapter: ChapterId, manga: MangaId, completed: u32, bytes: u64) {
        self.jobs.insert(
            chapter,
            Job {
                manga,
                pages: None,
                completed,
                bytes,
                meter: Meter::default(),
            },
        );
    }
    pub fn update(&self, rows: &mut [Download]) {
        for row in rows {
            if row.state == DownloadState::Active
                && let Some(job) = self.jobs.get(&row.chapter)
            {
                row.completed = job.completed;
                row.bytes = job.bytes;
                row.pages = job.pages.or(row.pages);
            }
        }
    }
    pub fn arrived(&mut self, chapter: ChapterId, bytes: u64, now: Instant) {
        if let Some(job) = self.jobs.get_mut(&chapter) {
            job.completed += 1;
            job.bytes += bytes;
            job.meter.add(now, bytes);
            self.total.add(now, bytes);
        }
    }
    pub fn progress(&mut self, chapter: ChapterId, now: Instant) -> Option<DownloadProgress> {
        let job = self.jobs.get_mut(&chapter)?;
        let speed = job.meter.rate(now);
        let left = job.pages.map(|p| p.saturating_sub(job.completed));
        Some(DownloadProgress {
            chapter,
            manga: job.manga,
            state: DownloadState::Active,
            completed: job.completed,
            pages: job.pages,
            bytes: job.bytes,
            bytes_per_second: speed,
            seconds_left: remaining(left, job.completed, job.bytes, speed),
        })
    }
    pub fn speed(&mut self, now: Instant) -> u64 {
        self.total.rate(now)
    }
}
fn remaining(pages_left: Option<u32>, done: u32, bytes: u64, speed: u64) -> Option<u32> {
    let left = pages_left?;
    if left == 0 {
        return Some(0);
    }
    if done == 0 || speed == 0 {
        return None;
    }
    let average = bytes as f64 / f64::from(done);
    Some(
        (f64::from(left) * average / speed as f64)
            .ceil()
            .min(8_640_000.) as u32,
    )
}

/// Sums over a title or over the whole queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Totals {
    pub active: u32,
    pub queued: u32,
    pub paused: u32,
    pub failed: u32,
    pub done: u32,
    /// Of unfinished chapters whose length is known.
    pub pages_done: u32,
    pub pages: u32,
    /// Unfinished chapters whose length nobody knows yet.
    pub unknown: u32,
    pub bytes: u64,
    pub bytes_per_second: u64,
    /// Chapters of unknown length count as an average one.
    pub seconds_left: Option<u32>,
}
/// Why nothing starts although jobs are waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Hold {
    Offline,
    /// Outside the hours the reader chose.
    Schedule,
    Battery,
    Metered,
    /// The disk is nearly full.
    Space,
    /// The chosen folder or its permission is unavailable.
    Folder,
    /// Android may stop the network and freeze the application out of sight.
    Away,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueueProgress {
    /// Running chapters only.
    pub chapters: Vec<DownloadProgress>,
    pub titles: Vec<(MangaId, Totals)>,
    pub all: Totals,
    pub hold: Option<Hold>,
    /// Earliest eligible queued chapter between workers, once conditions are known.
    /// Zero means immediately. Running jobs can still occupy a source or worker slot.
    pub next_ready: Option<Timestamp>,
    /// For Android's download service only: last lease of this process in the snapshot.
    pub own_lease: Option<Timestamp>,
}

/// Chapters of one title in the same state. Active chapters stand alone so that
/// their newer counts in memory can take the place of those on disk.
pub(crate) struct Group {
    pub manga: MangaId,
    pub state: DownloadState,
    pub active: Option<ChapterId>,
    pub ready: Timestamp,
    pub count: u32,
    pub known: u32,
    pub pages: u32,
    pub pages_done: u32,
    pub bytes: u64,
    pub completed: u64,
    pub measured_bytes: u64,
}

impl From<&Download> for Group {
    fn from(row: &Download) -> Self {
        Self {
            manga: row.manga,
            state: row.state,
            active: (row.state == DownloadState::Active).then_some(row.chapter),
            ready: row.ready.unwrap_or_default(),
            count: 1,
            known: u32::from(row.pages.is_some()),
            pages: row.pages.unwrap_or(0),
            pages_done: row.completed.min(row.pages.unwrap_or(0)),
            bytes: row.bytes,
            completed: u64::from(row.completed),
            measured_bytes: if row.completed > 0 { row.bytes } else { 0 },
        }
    }
}

pub(crate) fn summarise(
    groups: impl IntoIterator<Item = Group>,
    live: &mut Live,
    now: Instant,
) -> QueueProgress {
    let mut chapters = Vec::new();
    let mut titles: Vec<(MangaId, Totals)> = Vec::new();
    let mut all = Totals::default();
    let mut speeds: HashMap<MangaId, u64> = HashMap::new();
    let mut place: HashMap<MangaId, usize> = HashMap::new();
    let mut known = 0u64;
    let mut length = 0u64;
    let mut page_count = 0u64;
    let mut size = 0u64;
    let mut next_ready = None;
    for mut row in groups {
        if let Some(id) = row.active
            && let Some(p) = live.progress(id, now)
        {
            if let Some(pages) = p.pages {
                row.pages = pages;
                row.known = 1;
            }
            row.completed = u64::from(p.completed);
            row.pages_done = p.completed.min(row.pages);
            row.bytes = p.bytes;
            row.measured_bytes = if p.completed > 0 { p.bytes } else { 0 };
            *speeds.entry(row.manga).or_default() += p.bytes_per_second;
            chapters.push(p);
        }
        if row.state == DownloadState::Queued {
            next_ready = Some(row.ready.min(next_ready.unwrap_or(row.ready)));
        }
        page_count += row.completed;
        size += row.measured_bytes;
        known += u64::from(row.known);
        length += u64::from(row.pages);
        let at = *place.entry(row.manga).or_insert_with(|| {
            titles.push((row.manga, Totals::default()));
            titles.len() - 1
        });
        for t in [&mut titles[at].1, &mut all] {
            match row.state {
                DownloadState::Active => t.active += row.count,
                DownloadState::Queued => t.queued += row.count,
                DownloadState::Paused => t.paused += row.count,
                DownloadState::Failed => t.failed += row.count,
                DownloadState::Done => t.done += row.count,
            }
            t.bytes += row.bytes;
            if row.state != DownloadState::Done {
                t.pages += row.pages;
                t.pages_done += row.pages_done;
                t.unknown += row.count - row.known;
            }
        }
    }
    // What an average page and an average chapter look like in this queue.
    let length = length as f64 / known.max(1) as f64;
    let page = size as f64 / page_count.max(1) as f64;
    let estimate = |t: &mut Totals, speed: u64| {
        t.bytes_per_second = speed;
        let left = f64::from(t.pages - t.pages_done) + f64::from(t.unknown) * length;
        t.seconds_left = (speed > 0 && page > 0. && (t.unknown == 0 || length > 0.))
            .then(|| (left * page / speed as f64).ceil().min(8_640_000.) as u32);
    };
    for (manga, totals) in &mut titles {
        estimate(totals, speeds.get(manga).copied().unwrap_or(0));
    }
    let speed = if all.active == 0 { 0 } else { live.speed(now) };
    estimate(&mut all, speed);
    QueueProgress {
        chapters,
        titles,
        all,
        hold: None,
        next_ready: if all.active == 0 { next_ready } else { None },
        own_lease: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn speed_and_time_left() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut live = Live::default();
        live.start(ChapterId(1), MangaId(1), 0, 0);
        live.jobs.get_mut(&ChapterId(1)).unwrap().pages = Some(10);
        assert_eq!(
            live.progress(ChapterId(1), at(0)).unwrap().seconds_left,
            None
        );
        for s in 0..5 {
            live.arrived(ChapterId(1), 1000, at(s));
        }
        let p = live.progress(ChapterId(1), at(5)).unwrap();
        assert_eq!((p.completed, p.bytes, p.bytes_per_second), (5, 5000, 1000));
        assert_eq!(p.seconds_left, Some(5));
        // Silence brings the figure down instead of freezing it.
        assert_eq!(
            live.progress(ChapterId(1), at(60))
                .unwrap()
                .bytes_per_second,
            0
        );
    }

    #[test]
    fn the_bucket_makes_the_next_request_wait() {
        let start = Instant::now();
        let mut bucket = Bucket::new(start);
        assert_eq!(bucket.delay(start, 1000), Duration::ZERO);
        bucket.spend(start, 1000, 3000);
        assert_eq!(bucket.delay(start, 1000), Duration::from_secs(3));
        assert_eq!(
            bucket.delay(start + Duration::from_secs(3), 1000),
            Duration::ZERO
        );
        // A long pause does not pile up credit.
        bucket.spend(start + Duration::from_secs(1000), 1000, 5000);
        assert_eq!(
            bucket.delay(start + Duration::from_secs(1000), 1000),
            Duration::from_secs(3)
        );
        assert_eq!(
            bucket.delay(start + Duration::from_secs(1000), 0),
            Duration::ZERO
        );
    }

    fn row(chapter: i64, manga: i64, state: DownloadState, pages: Option<u32>) -> Download {
        Download {
            chapter: ChapterId(chapter),
            manga: MangaId(manga),
            source: sumiya_core::SourceId(1),
            title: String::new(),
            chapter_title: String::new(),
            state,
            priority: 0,
            attempts: 0,
            ready: None,
            completed: 0,
            pages,
            bytes: 0,
            upscale: false,
            error: None,
            progress: 0,
        }
    }
    #[test]
    fn totals_per_title_and_for_everything() {
        let now = Instant::now();
        let mut live = Live::default();
        live.start(ChapterId(1), MangaId(1), 0, 0);
        live.jobs.get_mut(&ChapterId(1)).unwrap().pages = Some(4);
        live.arrived(ChapterId(1), 2000, now);
        live.arrived(ChapterId(1), 2000, now);
        let mut done = row(3, 2, DownloadState::Done, Some(4));
        (done.completed, done.bytes) = (4, 8000);
        let mut rows = [
            row(1, 1, DownloadState::Active, Some(4)),
            row(2, 1, DownloadState::Queued, None),
            done,
        ];
        live.update(&mut rows);
        let sum = summarise(
            rows.iter().map(Group::from),
            &mut live,
            now + Duration::from_secs(2),
        );
        assert_eq!(sum.chapters.len(), 1);
        let t = sum.titles[0].1;
        assert_eq!(
            (t.active, t.queued, t.pages, t.pages_done, t.unknown),
            (1, 1, 4, 2, 1)
        );
        assert_eq!((sum.all.done, sum.all.bytes), (1, 12_000));
        assert_eq!(sum.all.bytes_per_second, 2000);
        // Two pages left, and four of an unknown chapter, at 2000 bytes each.
        assert_eq!(sum.all.seconds_left, Some(6));

        // An old worker may still be unwinding after the pause was committed.
        rows[0].state = DownloadState::Paused;
        live.arrived(ChapterId(1), 2000, now + Duration::from_secs(3));
        live.update(&mut rows);
        let sum = summarise(
            rows.iter().map(Group::from),
            &mut live,
            now + Duration::from_secs(3),
        );
        assert_eq!(
            (sum.all.paused, sum.all.pages_done, sum.all.bytes_per_second),
            (1, 2, 0)
        );
        assert!(sum.chapters.is_empty());
    }
    proptest! {
        #[test]
        fn bandwidth_stays_under_the_limit(sizes in proptest::collection::vec(1..400_000u64, 1..60), rate in 1000..500_000u64) {
            let start = Instant::now();
            let mut now = start;
            let mut bucket = Bucket::new(now);
            for size in &sizes {
                now += bucket.delay(now, rate);
                bucket.spend(now, rate, *size);
            }
            now += bucket.delay(now, rate);
            let allowed = (now - start).as_secs_f64() * rate as f64;
            prop_assert!(sizes.iter().sum::<u64>() as f64 <= allowed + 10.);
        }
    }
}
