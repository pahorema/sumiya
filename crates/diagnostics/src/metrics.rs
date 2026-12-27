//! Latency distributions, counters and gauges, cheap enough to stay on all the time.
//!
//! A distribution has eight atomic buckets per power of two. Recording takes no lock.
//! Percentiles round up by at most 12.5% of the recorded whole microseconds.
//! Times beyond the last bucket are capped at its upper bound.
use serde::Serialize;
use std::{
    sync::atomic::{AtomicI64, AtomicU64, Ordering::Relaxed},
    time::{Duration, Instant},
};

macro_rules! names {
    ($(#[$doc:meta])* $kind:ident { $($variant:ident = $name:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
        pub enum $kind { $($variant),+ }
        impl $kind {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub const fn name(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }
        }
    };
}

names! {
    /// Things that take time.
    Metric {
        PageTurn = "reader.page_turn",
        PageReady = "reader.page_ready",
        ArchiveIndex = "reader.archive_index",
        ArchiveRead = "reader.archive_read",
        Decode = "reader.decode",
        Prepare = "render.prepare",
        Upload = "render.upload",
        Frame = "render.frame",
        Cover = "library.cover",
        LibraryQuery = "library.query",
        LibraryFilter = "library.filter",
        Search = "library.search",
        DbRead = "db.read",
        DbWrite = "db.write",
        DbWait = "db.wait",
        SessionOpen = "gpu.session_open",
        TilePack = "gpu.tile_pack",
        TileRun = "gpu.tile_run",
        TileBlend = "gpu.tile_blend",
        Inference = "gpu.page",
        ResultSave = "gpu.save",
        SourceRequest = "source.request",
        WorkerStart = "source.worker_start",
        Http = "net.http",
        DownloadPage = "download.page",
        PoolWait = "pool.wait",
        Ocr = "ai.ocr",
        Translate = "ai.translate",
    }
}
names! {
    /// Things that happen.
    Counter {
        RamHit = "cache.ram.hit",
        RamMiss = "cache.ram.miss",
        DiskHit = "cache.disk.hit",
        DiskMiss = "cache.disk.miss",
        PrefetchDone = "prefetch.done",
        PrefetchUsed = "prefetch.used",
        PrefetchWasted = "prefetch.wasted",
        PrefetchCancelled = "prefetch.cancelled",
        FrameLate = "render.frame_late",
        JobsDone = "pool.done",
        JobsCancelled = "pool.cancelled",
        HttpNotModified = "net.not_modified",
        BytesDownloaded = "net.bytes",
        WorkerCrash = "source.worker_crash",
        SessionReused = "gpu.session_reused",
    }
}
names! {
    /// Things that have a size right now.
    Gauge {
        RamBytes = "cache.ram.bytes",
        TextureBytes = "render.texture_bytes",
        TextureCount = "render.texture_count",
        WorkersAlive = "source.workers",
        WorkerRequests = "source.requests",
        JobsQueued = "pool.queued",
        JobsRunning = "pool.running",
        DownloadsActive = "download.active",
        SessionsOpen = "gpu.sessions",
        GpuFreeMib = "gpu.free_mib",
    }
}

const STEPS: usize = 8;
const BUCKETS: usize = 40 * STEPS;

struct Table {
    buckets: [AtomicU64; BUCKETS],
    count: AtomicU64,
    total: AtomicU64,
    max: AtomicU64,
    last: AtomicU64,
}
impl Table {
    const fn new() -> Self {
        Self {
            buckets: [const { AtomicU64::new(0) }; BUCKETS],
            count: AtomicU64::new(0),
            total: AtomicU64::new(0),
            max: AtomicU64::new(0),
            last: AtomicU64::new(0),
        }
    }
    fn record(&self, micros: u64) {
        self.buckets[slot(micros)].fetch_add(1, Relaxed);
        self.count.fetch_add(1, Relaxed);
        self.total.fetch_add(micros, Relaxed);
        self.max.fetch_max(micros, Relaxed);
        self.last.store(micros, Relaxed);
    }
    fn summary(&self) -> Summary {
        let counts: Vec<u64> = self.buckets.iter().map(|b| b.load(Relaxed)).collect();
        let count: u64 = counts.iter().sum();
        let max = self.max.load(Relaxed);
        let at = |q: f64| {
            let rank = ((count as f64 * q).ceil() as u64).max(1);
            let mut seen = 0;
            for (i, n) in counts.iter().enumerate() {
                seen += n;
                if seen >= rank {
                    return upper(i).min(max) as f64 / 1000.;
                }
            }
            0.
        };
        Summary {
            count,
            mean_ms: self.total.load(Relaxed) as f64 / 1000. / count.max(1) as f64,
            p50_ms: at(0.5),
            p95_ms: at(0.95),
            p99_ms: at(0.99),
            max_ms: max as f64 / 1000.,
            last_ms: self.last.load(Relaxed) as f64 / 1000.,
        }
    }
    fn clear(&self) {
        for b in &self.buckets {
            b.store(0, Relaxed);
        }
        for v in [&self.count, &self.total, &self.max, &self.last] {
            v.store(0, Relaxed);
        }
    }
}
/// Values below 8 µs have their own bucket; above, each power of two is cut in eight.
fn slot(micros: u64) -> usize {
    if micros < STEPS as u64 {
        return micros as usize;
    }
    let power = micros.ilog2() as usize;
    let step = (micros >> (power - 3)) as usize & (STEPS - 1);
    ((power - 2) * STEPS + step).min(BUCKETS - 1)
}
/// The largest value that lands in a bucket.
fn upper(slot: usize) -> u64 {
    if slot < STEPS {
        return slot as u64;
    }
    let power = slot / STEPS + 2;
    let step = (slot % STEPS) as u64;
    ((STEPS as u64 + step + 1) << (power - 3)) - 1
}

static TABLES: [Table; Metric::ALL.len()] = [const { Table::new() }; Metric::ALL.len()];
static COUNTERS: [AtomicU64; Counter::ALL.len()] =
    [const { AtomicU64::new(0) }; Counter::ALL.len()];
static GAUGES: [AtomicI64; Gauge::ALL.len()] = [const { AtomicI64::new(0) }; Gauge::ALL.len()];

/// Milliseconds, except for the count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Summary {
    pub count: u64,
    pub mean_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub last_ms: f64,
}

impl Metric {
    pub fn record(self, time: Duration) {
        TABLES[self as usize].record(time.as_micros().min(u128::from(u64::MAX)) as u64);
    }
    /// Measures until the guard goes away.
    #[must_use]
    pub fn timer(self) -> Timer {
        Timer {
            metric: Some(self),
            start: Instant::now(),
        }
    }
    pub fn time<T>(self, work: impl FnOnce() -> T) -> T {
        let _timer = self.timer();
        work()
    }
    pub fn summary(self) -> Summary {
        TABLES[self as usize].summary()
    }
}
pub struct Timer {
    metric: Option<Metric>,
    start: Instant,
}
impl Timer {
    /// Forget the measurement, for work that failed or was cancelled.
    pub fn discard(mut self) {
        self.metric = None;
    }
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        if let Some(metric) = self.metric {
            metric.record(self.start.elapsed());
        }
    }
}
impl Counter {
    pub fn add(self, n: u64) {
        COUNTERS[self as usize].fetch_add(n, Relaxed);
    }
    pub fn get(self) -> u64 {
        COUNTERS[self as usize].load(Relaxed)
    }
}
impl Gauge {
    pub fn set(self, value: i64) {
        GAUGES[self as usize].store(value, Relaxed);
    }
    pub fn add(self, delta: i64) {
        GAUGES[self as usize].fetch_add(delta, Relaxed);
    }
    pub fn get(self) -> i64 {
        GAUGES[self as usize].load(Relaxed)
    }
}

/// Everything measured so far, for the diagnostics panel, the CLI and benchmarks.
#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub timings: Vec<(&'static str, Summary)>,
    pub counters: Vec<(&'static str, u64)>,
    pub gauges: Vec<(&'static str, i64)>,
}
pub fn snapshot() -> Snapshot {
    Snapshot {
        timings: Metric::ALL
            .iter()
            .map(|m| (m.name(), m.summary()))
            .collect(),
        counters: Counter::ALL.iter().map(|c| (c.name(), c.get())).collect(),
        gauges: Gauge::ALL.iter().map(|g| (g.name(), g.get())).collect(),
    }
}
/// Start over. Gauges describe the present and stay.
pub fn reset() {
    TABLES.iter().for_each(Table::clear);
    COUNTERS.iter().for_each(|c| c.store(0, Relaxed));
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_bucket_holds_its_values(v in 0..u64::from(u32::MAX) * 64) {
            let s = slot(v);
            prop_assert!(v <= upper(s));
            prop_assert!(s == 0 || v > upper(s - 1));
            prop_assert!(v < 8 || (upper(s) - v) as f64 <= v as f64 * 0.126);
        }
    }
    #[test]
    fn percentiles_of_a_known_distribution() {
        let table = Table::new();
        for ms in 1..=1000u64 {
            table.record(ms * 1000);
        }
        let s = table.summary();
        assert_eq!(s.count, 1000);
        assert!((s.p50_ms - 500.).abs() < 63. && (s.p95_ms - 950.).abs() < 75.);
        assert_eq!(s.max_ms, 1000.);
        assert!((s.mean_ms - 500.5).abs() < 0.01);
        table.clear();
        assert_eq!(table.summary(), Summary::default());
    }
}
