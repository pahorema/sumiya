//! Pages on their way from a source to the disk. The reader, the queue and repairs all
//! go through here, so the same page is never asked for twice at the same time.
use crate::{
    Downloads, check, lock,
    storage::{self, Spot},
};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use sumiya_core::{
    CancellationToken, ChapterId, ContentHash, Context, Ctl, Error, ErrorKind, Event, MangaId,
    PageArrival, PageId, Priority, Result, SourceChapter, SourceId, Timestamp, bail, ensure,
};
use sumiya_database::{Connection, OptionalExtension, params};
use sumiya_diagnostics::{Counter, Metric};
use sumiya_reader::Bytes;
use tokio::sync::{mpsc, watch};

/// Longest chapter anyone may have.
pub(crate) const MAX_PAGES: u32 = 3000;
/// Pages asked for together while someone is reading: the one wanted and a few after
/// it. Larger groups would keep the extension busy when the reader jumps elsewhere.
const READ_BATCH: u32 = 4;

/// A page of a chapter, wherever it is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageData {
    File(PathBuf),
    /// Pages inside a CBZ have no file of their own.
    Bytes(Bytes),
}
impl PageData {
    /// Blocks: call from a worker thread.
    pub fn read(&self) -> Result<Bytes> {
        match self {
            Self::File(path) => storage::read_page(path),
            Self::Bytes(raw) => Ok(raw.clone()),
        }
    }
}

/// What is going on around one chapter.
pub(crate) struct Traffic {
    /// Running requests: first page and number of pages.
    batches: Vec<(u32, u32)>,
    changed: watch::Sender<u64>,
    /// Anyone who needs the files to stay, and among them those reading.
    visitors: usize,
    readers: usize,
    /// Ends requests made ahead of the reader once the chapter is closed.
    cancel: CancellationToken,
    last: Option<u32>,
}
pub(crate) type TrafficMap = HashMap<ChapterId, Traffic>;

/// Held while a chapter is open: its pages are not trimmed from the cache, and requests
/// made ahead stop when the last lease is dropped.
pub struct Lease {
    owner: Downloads,
    chapter: ChapterId,
    reading: bool,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut map = lock(&self.owner.0.traffic);
        if let Some(t) = map.get_mut(&self.chapter) {
            t.visitors -= 1;
            t.readers -= usize::from(self.reading);
            if self.reading && t.readers == 0 {
                t.cancel.cancel();
                t.cancel = CancellationToken::new();
                t.last = None;
            }
        }
        tidy(&mut map, self.chapter);
    }
}
fn tidy(map: &mut TrafficMap, chapter: ChapterId) {
    if map
        .get(&chapter)
        .is_some_and(|t| t.visitors == 0 && t.batches.is_empty())
    {
        map.remove(&chapter);
    }
}
fn entry(map: &mut TrafficMap, chapter: ChapterId) -> &mut Traffic {
    map.entry(chapter).or_insert_with(|| Traffic {
        batches: Vec::new(),
        changed: watch::Sender::new(0),
        visitors: 0,
        readers: 0,
        cancel: CancellationToken::new(),
        last: None,
    })
}
/// Keeps a request registered while it runs.
struct Batch {
    owner: Downloads,
    chapter: ChapterId,
    span: (u32, u32),
}
impl Drop for Batch {
    fn drop(&mut self) {
        let mut map = lock(&self.owner.0.traffic);
        if let Some(t) = map.get_mut(&self.chapter)
            && let Some(at) = t.batches.iter().position(|b| *b == self.span)
        {
            t.batches.swap_remove(at);
        }
        tidy(&mut map, self.chapter);
    }
}
enum Plan {
    /// A request that will bring the page is already running.
    Join(u32, u32),
    Start(Batch),
}

struct Item {
    manga: MangaId,
    source: SourceId,
    chapter: SourceChapter,
    offline: bool,
    pages: Option<u32>,
    repair: bool,
    dir: PathBuf,
    first: u32,
    limit: u32,
    stage: tempfile::TempDir,
}

/// Where a page is, or how many pages from it on are missing.
enum Found {
    Here(PageData),
    Absent { run: u32 },
}

impl Downloads {
    /// Announce that a chapter is being read.
    pub fn open(&self, chapter: ChapterId) -> Lease {
        self.lease(chapter, true)
    }
    /// Keep the files of a chapter where they are while something works on them.
    pub(crate) fn guard(&self, chapter: ChapterId) -> Lease {
        self.lease(chapter, false)
    }
    fn lease(&self, chapter: ChapterId, reading: bool) -> Lease {
        let mut map = lock(&self.0.traffic);
        let t = entry(&mut map, chapter);
        t.visitors += 1;
        t.readers += usize::from(reading);
        Lease {
            owner: self.clone(),
            chapter,
            reading,
        }
    }
    pub(crate) fn is_open(&self, chapter: ChapterId) -> bool {
        lock(&self.0.traffic).contains_key(&chapter)
    }

    /// How many pages a chapter has, asking its source when nobody knows yet.
    pub async fn length(&self, chapter: ChapterId, ctl: &Ctl) -> Result<u32> {
        for _ in 0..2 {
            let known = self
                .disk(ctl, move |i| i.db.read(|db| pages_of(db, chapter)))
                .await?;
            if let Some(n) = known {
                return Ok(n);
            }
            self.page(chapter, 0, ctl).await?;
        }
        bail!(Corrupt, "chapter {chapter} has no length")
    }

    /// One page, counted from zero: the saved file, the copy kept from reading online,
    /// or a new request that also brings a few pages in the direction of reading.
    pub async fn page(&self, chapter: ChapterId, index: u32, ctl: &Ctl) -> Result<PageData> {
        let _visit = self.guard(chapter);
        let (mut arrivals, backwards) = {
            let mut map = lock(&self.0.traffic);
            let t = entry(&mut map, chapter);
            let backwards = t.last.is_some_and(|last| index < last);
            t.last = Some(index);
            (t.changed.subscribe(), backwards)
        };
        // Keep this window's token even if it is replaced while a shared request ends.
        let readers = lock(&self.0.asked).readers.clone();
        let mut failure = None;
        for _ in 0..3 {
            let run = match self.find(chapter, index, ctl).await? {
                Found::Here(page) => return Ok(page),
                Found::Absent { run } => run,
            };
            let offline = (self.0.settings)().network.offline;
            if readers.is_cancelled() {
                return Err(Error::cancelled());
            }
            if let Some(e) = failure.take() {
                return Err(e);
            }
            ensure!(
                !offline,
                Offline,
                "page {index} of chapter {chapter} is not saved"
            );
            // Going back, the page wanted would be the last of its group to arrive.
            let limit = if backwards { 1 } else { run.min(READ_BATCH) };
            let joined;
            let (first, limit) = match self.plan(chapter, index, limit) {
                Plan::Join(first, limit) => {
                    joined = true;
                    (first, limit)
                }
                Plan::Start(batch) => {
                    joined = false;
                    let span = batch.span;
                    let mut batches = vec![batch];
                    if backwards && index > 0 {
                        // The pages before it follow once it is here.
                        let from = index.saturating_sub(READ_BATCH - 1);
                        if let Plan::Start(before) = self.plan(chapter, from, index - from) {
                            batches.push(before);
                        }
                    }
                    self.keep(chapter, batches);
                    span
                }
            };
            let request = self.bring(chapter, first, limit, ctl);
            tokio::pin!(request);
            loop {
                tokio::select! {
                    biased;
                    // Drop just the reader's seat, even if the queue owns this flight.
                    () = readers.cancelled() => return Err(Error::cancelled()),
                    done = &mut request => {
                        if let Err(e) = done {
                            if e.is_cancelled() && (ctl.cancel.is_cancelled() || readers.is_cancelled()) {
                                return Err(e);
                            }
                            // Someone else's request may have failed on another page.
                            if !joined {
                                failure = Some(e);
                            }
                        }
                        break;
                    }
                    _ = arrivals.changed() => {
                        if let Found::Here(page) = self.find(chapter, index, ctl).await? {
                            return Ok(page);
                        }
                    }
                }
            }
        }
        match self.find(chapter, index, ctl).await? {
            Found::Here(page) => Ok(page),
            Found::Absent { .. } if readers.is_cancelled() => Err(Error::cancelled()),
            Found::Absent { .. } => Err(failure.unwrap_or_else(|| {
                Error::new(
                    ErrorKind::NotFound,
                    format!("page {index} of chapter {chapter} did not arrive"),
                )
            })),
        }
    }

    async fn find(&self, chapter: ChapterId, index: u32, ctl: &Ctl) -> Result<Found> {
        let inner = ctl.clone();
        self.disk(ctl, move |i| {
            let row = i.db.read(|db| storage::placed(db, &i.paths, chapter))?;
            ensure!(
                !row.source.is_local(),
                Unsupported,
                "local chapters are read from their own files"
            );
            if let Some(pages) = row.pages {
                ensure!(index < pages, NotFound, "page {index} of {pages}");
            }
            ensure!(index < MAX_PAGES, NotFound, "page {index}");
            if let Spot::Profile(dir) = &row.spot {
                let path = storage::page_file(dir, index);
                if path.is_file() {
                    if !row.offline {
                        touch(&i.db, chapter)?;
                    }
                    return Ok(Found::Here(PageData::File(path)));
                }
                let end = row.pages.unwrap_or(index + READ_BATCH);
                let run = (index..end)
                    .take(READ_BATCH as usize)
                    .take_while(|n| !storage::page_file(dir, *n).is_file())
                    .count() as u32;
                return Ok(Found::Absent { run: run.max(1) });
            }
            Ok(Found::Here(storage::page_at(i, &row.spot, index, &inner)?))
        })
        .await
    }

    fn plan(&self, chapter: ChapterId, first: u32, limit: u32) -> Plan {
        let mut map = lock(&self.0.traffic);
        let t = entry(&mut map, chapter);
        if let Some((from, n)) = t
            .batches
            .iter()
            .copied()
            .find(|(from, n)| (*from..from + n).contains(&first))
        {
            return Plan::Join(from, n);
        }
        let end = t
            .batches
            .iter()
            .map(|b| b.0)
            .filter(|from| *from > first)
            .min()
            .unwrap_or(u32::MAX);
        let span = (first, limit.min(end - first).max(1));
        t.batches.push(span);
        Plan::Start(Batch {
            owner: self.clone(),
            chapter,
            span,
        })
    }
    /// See requests through to their end, one after the other, even when the page that
    /// caused them has arrived.
    fn keep(&self, chapter: ChapterId, batches: Vec<Batch>) {
        let cancel = entry(&mut lock(&self.0.traffic), chapter).cancel.clone();
        let me = self.clone();
        self.0.exec.spawn(async move {
            let ctl = Ctl::new(Priority::Prefetch).cancel_with(cancel);
            for batch in batches {
                let (first, limit) = batch.span;
                if let Err(e) = me.read_batch(chapter, first, limit, &ctl).await
                    && !e.is_cancelled()
                {
                    tracing::debug!(chapter = chapter.0, "pages ahead: {e:#}");
                }
            }
        });
    }

    async fn read_batch(
        &self,
        chapter: ChapterId,
        first: u32,
        limit: u32,
        ctl: &Ctl,
    ) -> Result<()> {
        let away = lock(&self.0.asked).readers.clone();
        tokio::select! {
            biased;
            () = away.cancelled() => Err(Error::cancelled()),
            result = self.bring(chapter, first, limit, ctl) => result,
        }
    }

    /// Make sure page `first` is on its way together with up to `limit - 1` after it,
    /// and wait for all of them.
    pub(crate) async fn obtain(
        &self,
        chapter: ChapterId,
        first: u32,
        limit: u32,
        ctl: &Ctl,
    ) -> Result<()> {
        match self.plan(chapter, first, limit) {
            Plan::Join(from, n) => self.bring(chapter, from, n, ctl).await,
            Plan::Start(batch) => self.bring(chapter, batch.span.0, batch.span.1, ctl).await,
        }
    }

    async fn bring(&self, chapter: ChapterId, first: u32, limit: u32, ctl: &Ctl) -> Result<()> {
        let me = self.clone();
        self.0
            .flights
            .run((chapter, first), ctl, move |ctl| async move {
                me.transfer(chapter, first, limit, None, &ctl).await
            })
            .await
    }

    /// Repairs have their own destination: never join a reader's transfer, publish a
    /// replacement before it has been checked or change the saved chapter's length.
    pub(crate) async fn obtain_repair(
        &self,
        chapter: ChapterId,
        first: u32,
        limit: u32,
        pages: u32,
        dir: &Path,
        ctl: &Ctl,
    ) -> Result<()> {
        ensure!(
            !(self.0.settings)().network.offline,
            Offline,
            "repair requires the source"
        );
        self.transfer(chapter, first, limit, Some((pages, dir.to_owned())), ctl)
            .await
    }

    async fn transfer(
        &self,
        chapter: ChapterId,
        first: u32,
        limit: u32,
        repair: Option<(u32, PathBuf)>,
        ctl: &Ctl,
    ) -> Result<()> {
        let Some(item) = self
            .disk(ctl, move |i| prepare(i, chapter, first, limit, repair))
            .await?
        else {
            return Ok(());
        };
        let item = Arc::new(item);
        let result = self.stream(chapter, &item, ctl).await;
        // A later rejection or cancellation doesn't undo pages already accepted.
        if !item.repair {
            self.disk(&settled(), move |i| account(i, chapter)).await?;
        }
        let total = result?;
        let (dir, from) = (item.dir.clone(), item.first);
        let end = total.min(item.first + item.limit);
        self.disk(ctl, move |_| {
            for n in from..end {
                ensure!(
                    storage::page_file(&dir, n).is_file(),
                    Corrupt,
                    "page {n} is missing from the answer"
                );
            }
            Ok(())
        })
        .await
    }

    async fn stream(&self, chapter: ChapterId, item: &Arc<Item>, ctl: &Ctl) -> Result<u32> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let arrival = move |a: PageArrival| {
            let _ = tx.send(a);
        };
        let mut total = None;
        let mut clock = Instant::now();
        let away = {
            let asked = lock(&self.0.asked);
            if item.repair {
                asked.readers.clone()
            } else {
                asked.away.clone()
            }
        };
        let request = self.0.gateway.pages(
            item.source,
            &item.chapter,
            item.first,
            item.limit,
            item.stage.path(),
            &arrival,
            ctl,
        );
        tokio::pin!(request);
        let result = loop {
            tokio::select! {
                biased;
                () = away.cancelled() => break Err(Error::cancelled()),
                Some(a) = rx.recv() => self.receive(chapter, item, a, &mut total, &mut clock).await?,
                result = &mut request => break result,
            }
        };
        // Pages that made it before an interruption are kept.
        while let Ok(a) = rx.try_recv() {
            self.receive(chapter, item, a, &mut total, &mut clock)
                .await?;
        }
        let count = result?;
        self.receive(
            chapter,
            item,
            PageArrival::Count(count),
            &mut total,
            &mut clock,
        )
        .await?;
        Ok(count)
    }

    async fn receive(
        &self,
        chapter: ChapterId,
        item: &Arc<Item>,
        arrival: PageArrival,
        total: &mut Option<u32>,
        clock: &mut Instant,
    ) -> Result<()> {
        match arrival {
            PageArrival::Count(count) => {
                ensure!(
                    (1..=MAX_PAGES).contains(&count),
                    Corrupt,
                    "a chapter of {count} pages"
                );
                if let Some(previous) = total.replace(count) {
                    ensure!(
                        previous == count,
                        Corrupt,
                        "the source announced {previous} pages, then {count}"
                    );
                    return Ok(());
                }
                // A chapter may now be shorter than the range we asked for.
                // Adopt its new length before the reader or queue looks again.
                if item.pages != Some(count) {
                    let shared = item.clone();
                    let news = self
                        .disk(&settled(), move |i| set_length(i, chapter, &shared, count))
                        .await?;
                    if news {
                        self.0.exec.emit(Event::Chapters(item.manga, vec![chapter]));
                    }
                }
                if !item.repair
                    && let Some(job) = lock(&self.0.live).jobs.get_mut(&chapter)
                {
                    if job.pages.is_some_and(|old| old != count) {
                        (job.completed, job.bytes) = (0, 0);
                    }
                    job.pages = Some(count);
                }
            }
            PageArrival::Page { index, bytes } => {
                ensure!(
                    (item.first..item.first + item.limit).contains(&index)
                        && total.is_none_or(|pages| index < pages),
                    Corrupt,
                    "page {index} was not asked for"
                );
                let shared = item.clone();
                let pages = total.or(item.pages);
                let added = self
                    .disk(&settled(), move |i| {
                        accept(i, PageId::new(chapter, index), &shared, pages, bytes)
                    })
                    .await?;
                let now = Instant::now();
                Metric::DownloadPage.record(now - *clock);
                *clock = now;
                Counter::BytesDownloaded.add(bytes);
                let rate = self.rate();
                lock(&self.0.bucket).spend(now, rate, bytes);
                if item.repair || !added {
                    return Ok(());
                }
                lock(&self.0.live).arrived(chapter, bytes, now);
                if let Some(t) = lock(&self.0.traffic).get(&chapter) {
                    t.changed.send_modify(|n| *n += 1);
                }
                self.announce(chapter);
            }
        }
        Ok(())
    }

    /// Remove pages kept from reading online, least recently read first, until the rest
    /// fits. Chapters that are open or in the queue stay. Returns the bytes given back.
    pub async fn trim_online(&self, limit: u64) -> Result<u64> {
        let me = self.clone();
        self.disk(&Ctl::new(Priority::Background), move |i| {
            let (mut sum, old) = i.db.read(|db| {
                let sum: i64 = db.query_row(
                    "SELECT coalesce(sum(bytes),0) FROM cache_entry WHERE kind='online'",
                    [],
                    |r| r.get(0),
                )?;
                let old = db
                    .prepare_cached(
                        "SELECT e.key,e.bytes,e.used FROM cache_entry e WHERE e.kind='online'
                         AND NOT EXISTS(SELECT 1 FROM download d WHERE d.chapter=CAST(e.key AS INTEGER) AND d.state!='done')
                         ORDER BY e.used",
                    )?
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))?
                    .collect::<sumiya_database::rusqlite::Result<Vec<_>>>()?;
                Ok((sum as u64, old))
            })?;
            let mut freed = 0;
            for (key, bytes, used) in old {
                if sum <= limit {
                    break;
                }
                let Ok(chapter) = key.parse::<ChapterId>() else {
                    continue;
                };
                if !me.is_open(chapter) && trim_one(i, chapter, bytes, used)? {
                    sum = sum.saturating_sub(bytes as u64);
                    freed += bytes as u64;
                }
            }
            Ok(freed)
        })
        .await
    }
    /// Files and bytes kept from reading online.
    pub async fn online_usage(&self) -> Result<(u64, u64)> {
        self.disk(&Ctl::new(Priority::Background), |i| {
            i.db.read(|db| {
                Ok(db.query_row(
                    "SELECT count(*),coalesce(sum(bytes),0) FROM cache_entry WHERE kind='online'",
                    [],
                    |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
                )?)
            })
        })
        .await
    }
}

/// A chapter might have been queued or even published since the LRU scan.
fn trim_one(i: &crate::Inner, chapter: ChapterId, bytes: i64, used: i64) -> Result<bool> {
    i.db.write(|tx| {
        if lock(&i.traffic).contains_key(&chapter) {
            return Ok(false);
        }
        let taken = tx.prepare_cached(
            "DELETE FROM cache_entry WHERE kind='online' AND key=CAST(?1 AS TEXT) AND bytes=?2 AND used=?3
             AND NOT EXISTS(SELECT 1 FROM chapter WHERE id=?1 AND offline)
             AND NOT EXISTS(SELECT 1 FROM download WHERE chapter=?1 AND state!='done')",
        )?.execute(params![chapter.0, bytes, used])?;
        if taken == 1 {
            storage::remove_pages(&i.paths.chapter(chapter))?;
        }
        Ok(taken == 1)
    })
}

/// For the short steps that must reach their end once begun.
pub(crate) fn settled() -> Ctl {
    Ctl::new(Priority::Prefetch)
}

fn pages_of(db: &Connection, chapter: ChapterId) -> Result<Option<u32>> {
    db.prepare_cached("SELECT pages FROM chapter WHERE id=?")?
        .query_row([chapter.0], |r| r.get(0))
        .optional()?
        .or_kind(ErrorKind::NotFound, "no such chapter")
}

fn prepare(
    i: &crate::Inner,
    chapter: ChapterId,
    first: u32,
    limit: u32,
    repair: Option<(u32, PathBuf)>,
) -> Result<Option<Item>> {
    let row = i
        .db
        .read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT c.manga,m.source,c.url,c.title,c.scanlator,c.uploaded,c.number,c.memo,c.offline,c.pages
                     FROM chapter c JOIN manga m ON m.id=c.manga WHERE c.id=?",
                )?
                .query_row([chapter.0], |r| {
                    Ok((
                        MangaId(r.get(0)?),
                        SourceId(r.get(1)?),
                        SourceChapter {
                            url: r.get(2)?,
                            title: r.get(3)?,
                            scanlator: r.get(4)?,
                            uploaded: r.get::<_, Option<i64>>(5)?.unwrap_or(0) * 1000,
                            number: r.get::<_, Option<f64>>(6)?.unwrap_or(-1.),
                            memo: r.get(7)?,
                        },
                        r.get::<_, bool>(8)?,
                        r.get::<_, Option<u32>>(9)?,
                    ))
                })
                .optional()?)
        })?
        .or_kind(ErrorKind::NotFound, "no such chapter")?;
    let (manga, source, item, offline, pages) = row;
    ensure!(
        !source.is_local(),
        Unsupported,
        "a local chapter has no source"
    );
    let repairing = repair.is_some();
    let (dir, first, limit) = if let Some((expected, dir)) = repair {
        ensure!(
            offline && pages == Some(expected),
            Conflict,
            "saved chapter {chapter} changed"
        );
        ensure!(
            expected <= MAX_PAGES && limit > 0 && first.saturating_add(limit) <= expected,
            Invalid,
            "invalid repair range"
        );
        (dir, first, limit)
    } else {
        let dir = i.paths.chapter(chapter);
        let end = (first + limit).min(pages.unwrap_or(MAX_PAGES));
        // Whatever arrived since this was planned need not travel again.
        let mut missing = (first..end).filter(|n| !storage::page_file(&dir, *n).is_file());
        let Some(from) = missing.next() else {
            return Ok(None);
        };
        let to = missing.next_back().unwrap_or(from);
        (dir, from, to - from + 1)
    };
    fs::create_dir_all(i.paths.temp())?;
    fs::create_dir_all(&dir)?;
    Ok(Some(Item {
        manga,
        source,
        chapter: item,
        offline,
        pages,
        repair: repairing,
        // Long paths need the same verbatim form for both names of a rename.
        dir: dir.canonicalize()?,
        first,
        limit,
        stage: tempfile::Builder::new()
            .prefix("pages-")
            .tempdir_in(i.paths.temp().canonicalize()?)?,
    }))
}

/// Returns whether the length was news.
fn set_length(i: &crate::Inner, chapter: ChapterId, item: &Item, count: u32) -> Result<bool> {
    if item.offline {
        return Err(Error::new(
            ErrorKind::Conflict,
            format!("the chapter now has {count} pages"),
        )
        .key("error-chapter-changed"));
    }
    i.db.write(|tx| {
        let current = pages_of(tx, chapter)?;
        if current == Some(count) {
            return Ok(false);
        }
        let updated = tx
            .prepare_cached("UPDATE chapter SET pages=? WHERE id=? AND pages IS ? AND NOT offline")?
            .execute(params![count, chapter.0, item.pages])?;
        ensure!(
            updated == 1,
            Conflict,
            "chapter {chapter} changed during a request"
        );
        if current.is_some() {
            // Keep a late response from mixing old pages with the replacement.
            storage::remove_pages(&item.dir)?;
            fs::create_dir_all(&item.dir)?;
            tx.execute(
                "DELETE FROM cache_entry WHERE kind='online' AND key=?",
                [chapter.to_string()],
            )?;
        }
        Ok(true)
    })
}

/// Check a page that just arrived and move it into place in one step.
fn accept(
    i: &crate::Inner,
    page: PageId,
    item: &Item,
    pages: Option<u32>,
    bytes: u64,
) -> Result<bool> {
    let staged = storage::page_file(item.stage.path(), page.index);
    ensure!(
        staged.symlink_metadata()?.is_file(),
        Corrupt,
        "page {} is not a file",
        page.index
    );
    let raw = storage::read_page(&staged)?;
    ensure!(
        raw.len() as u64 == bytes,
        Corrupt,
        "page {} changed size",
        page.index
    );
    let checked = check::check(&raw)
        .map_err(|e| e.context(format!("page {} of chapter {}", page.index, page.chapter)))?;
    if !checked.whole {
        ensure!(!item.repair, Corrupt, "page {} is cut short", page.index);
        // A picture that comes back cut in the same way was published like that.
        let digest = ContentHash::of(&raw);
        let again = lock(&i.suspects).insert(page, digest) == Some(digest);
        ensure!(again, Corrupt, "page {} is cut short", page.index);
    }
    let target = storage::page_file(&item.dir, page.index);
    if item.repair {
        fs::rename(staged, target)?;
        return Ok(true);
    }
    // Serialize the final rename with a length change, publication and eviction.
    // The slow read and image validation above don't hold the writer.
    i.db.write(|tx| {
        let current: bool = tx
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM chapter WHERE id=?1 AND pages IS ?2 AND offline=?3)",
            )?
            .query_row(params![page.chapter.0, pages, item.offline], |r| r.get(0))?;
        ensure!(
            current,
            Conflict,
            "chapter {} changed during a request",
            page.chapter
        );
        if target.is_file() {
            return Ok(false);
        }
        fs::rename(staged, target)?;
        Ok(true)
    })
}

/// Pages that are not part of a saved chapter are cache, and counted as such.
pub(crate) fn account(i: &crate::Inner, chapter: ChapterId) -> Result<()> {
    let bytes: u64 = storage::saved_pages(&i.paths.chapter(chapter))
        .iter()
        .map(|p| p.1)
        .sum();
    i.db.write(|tx| {
        tx.prepare_cached(
            "INSERT INTO cache_entry(kind,key,bytes,used)
             SELECT 'online',CAST(id AS TEXT),?2,?3 FROM chapter WHERE id=?1 AND NOT offline AND ?2>0
             ON CONFLICT(kind,key) DO UPDATE SET bytes=excluded.bytes,used=excluded.used",
        )?
        .execute(params![chapter.0, bytes as i64, Timestamp::now().0])?;
        Ok(())
    })
}
fn touch(db: &sumiya_database::Database, chapter: ChapterId) -> Result<()> {
    // The exact moment is not worth a write for every page turn.
    let now = Timestamp::now().0;
    let used: Option<i64> = db.read(|db| {
        Ok(db
            .prepare_cached("SELECT used FROM cache_entry WHERE kind='online' AND key=?")?
            .query_row([chapter.to_string()], |r| r.get(0))
            .optional()?)
    })?;
    if used.is_some_and(|t| now - t > 600) {
        db.write(|tx| {
            tx.execute(
                "UPDATE cache_entry SET used=? WHERE kind='online' AND key=?",
                params![now, chapter.to_string()],
            )?;
            Ok(())
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorter_replacement_invalidates_a_late_batch_beyond_its_end() {
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        let chapter = ChapterId(1);
        d.0.db
            .write(|tx| Ok(tx.execute("UPDATE chapter SET pages=3", [])?))
            .unwrap();
        let item = Arc::new(prepare(&d.0, chapter, 1, 2, None).unwrap().unwrap());
        let old = d.0.paths.page(chapter, 0);
        let bytes = fs::copy(&old, storage::page_file(item.stage.path(), 1)).unwrap();
        let mut total = None;
        let mut clock = Instant::now();
        d.0.exec
            .block_on(d.receive(
                chapter,
                &item,
                PageArrival::Count(1),
                &mut total,
                &mut clock,
            ))
            .unwrap();
        assert_eq!(d.0.db.read(|db| pages_of(db, chapter)).unwrap(), Some(1));
        assert!(!old.exists());
        let error = accept(&d.0, PageId::new(chapter, 1), &item, Some(3), bytes).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Conflict);
        assert!(!d.0.paths.page(chapter, 1).exists());
    }

    #[test]
    fn a_stale_trim_cannot_delete_a_queued_or_saved_chapter() {
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        let chapter = ChapterId(1);
        let file = d.0.paths.page(chapter, 0);
        let bytes = file.metadata().unwrap().len() as i64;
        let execute = |sql: &str| d.0.db.write(|tx| Ok(tx.execute_batch(sql)?)).unwrap();
        execute("UPDATE cache_entry SET used=100");
        d.0.exec.block_on(d.now(vec![chapter], false)).unwrap();
        assert!(!trim_one(&d.0, chapter, bytes, 100).unwrap());
        execute("DELETE FROM download; UPDATE chapter SET offline=1");
        assert!(!trim_one(&d.0, chapter, bytes, 100).unwrap());
        execute("UPDATE chapter SET offline=0; UPDATE cache_entry SET used=105");
        assert!(!trim_one(&d.0, chapter, bytes, 100).unwrap());
        assert!(file.is_file());
        assert!(trim_one(&d.0, chapter, bytes, 105).unwrap());
        assert!(!file.exists());
    }
}
