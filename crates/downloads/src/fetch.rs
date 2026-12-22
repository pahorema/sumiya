//! Pages on their way from a source to the disk. The reader, the queue and repairs all
//! go through here, so the same page is never asked for twice at the same time.
use crate::{
    Downloads,
    check::{self, MAX_PAGE_BYTES},
    lock,
    storage::{self, Spot},
};
use std::{collections::HashMap, fs, path::PathBuf, sync::Arc, time::Instant};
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
        let mut failure = None;
        for _ in 0..3 {
            let run = match self.find(chapter, index, ctl).await? {
                Found::Here(page) => return Ok(page),
                Found::Absent { run } => run,
            };
            if let Some(e) = failure.take() {
                return Err(e);
            }
            ensure!(
                !(self.0.settings)().network.offline,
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
                    done = &mut request => {
                        if let Err(e) = done {
                            if e.is_cancelled() && ctl.cancel.is_cancelled() {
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
                if let Err(e) = me.bring(chapter, first, limit, &ctl).await
                    && !e.is_cancelled()
                {
                    tracing::debug!(chapter = chapter.0, "pages ahead: {e:#}");
                }
            }
        });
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
                me.transfer(chapter, first, limit, &ctl).await
            })
            .await
    }

    async fn transfer(&self, chapter: ChapterId, first: u32, limit: u32, ctl: &Ctl) -> Result<()> {
        let Some(item) = self
            .disk(ctl, move |i| prepare(i, chapter, first, limit))
            .await?
        else {
            return Ok(());
        };
        let item = Arc::new(item);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let arrival = move |a: PageArrival| {
            let _ = tx.send(a);
        };
        let mut total = None;
        let mut clock = Instant::now();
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
                Some(a) = rx.recv() => self.receive(chapter, &item, a, &mut total, &mut clock).await?,
                result = &mut request => break result,
            }
        };
        // Pages that made it before an interruption are kept.
        while let Ok(a) = rx.try_recv() {
            self.receive(chapter, &item, a, &mut total, &mut clock)
                .await?;
        }
        self.disk(&settled(), move |i| account(i, chapter)).await?;
        let count = result?;
        let total = total.unwrap_or(count);
        ensure!(
            count == total && total > 0,
            Corrupt,
            "the source announced {total} pages, then {count}"
        );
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
                ensure!(
                    item.first < count,
                    NotFound,
                    "page {} of {count}",
                    item.first
                );
                if total.replace(count).is_none() {
                    let shared = item.clone();
                    let news = self
                        .disk(&settled(), move |i| set_length(i, chapter, &shared, count))
                        .await?;
                    if let Some(job) = lock(&self.0.live).jobs.get_mut(&chapter) {
                        job.pages = Some(count);
                    }
                    if news {
                        self.0.exec.emit(Event::Chapters(item.manga, vec![chapter]));
                    }
                }
            }
            PageArrival::Page { index, .. } => {
                ensure!(
                    (item.first..item.first + item.limit).contains(&index),
                    Corrupt,
                    "page {index} was not asked for"
                );
                let shared = item.clone();
                let bytes = self
                    .disk(&settled(), move |i| {
                        accept(i, PageId::new(chapter, index), &shared)
                    })
                    .await?;
                let now = Instant::now();
                Metric::DownloadPage.record(now - *clock);
                *clock = now;
                Counter::BytesDownloaded.add(bytes);
                let rate = self.rate();
                lock(&self.0.bucket).spend(now, rate, bytes);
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
                        "SELECT e.key,e.bytes FROM cache_entry e WHERE e.kind='online'
                         AND NOT EXISTS(SELECT 1 FROM download d WHERE d.chapter=CAST(e.key AS INTEGER) AND d.state!='done')
                         ORDER BY e.used",
                    )?
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                    .collect::<sumiya_database::rusqlite::Result<Vec<_>>>()?;
                Ok((sum as u64, old))
            })?;
            let mut freed = 0;
            for (key, bytes) in old {
                if sum <= limit {
                    break;
                }
                let Ok(chapter) = key.parse::<ChapterId>() else {
                    continue;
                };
                if me.is_open(chapter) {
                    continue;
                }
                storage::remove_pages(&i.paths.chapter(chapter))?;
                i.db.write(|tx| {
                    tx.execute(
                        "DELETE FROM cache_entry WHERE kind='online' AND key=?",
                        [&key],
                    )?;
                    Ok(())
                })?;
                sum = sum.saturating_sub(bytes as u64);
                freed += bytes as u64;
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

fn prepare(i: &crate::Inner, chapter: ChapterId, first: u32, limit: u32) -> Result<Option<Item>> {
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
    let dir = i.paths.chapter(chapter);
    let end = (first + limit).min(pages.unwrap_or(MAX_PAGES));
    // Whatever arrived since this was planned need not travel again.
    let missing: Vec<u32> = (first..end)
        .filter(|n| !storage::page_file(&dir, *n).is_file())
        .collect();
    let (Some(from), Some(to)) = (missing.first(), missing.last()) else {
        return Ok(None);
    };
    fs::create_dir_all(i.paths.temp())?;
    fs::create_dir_all(&dir)?;
    Ok(Some(Item {
        manga,
        source,
        chapter: item,
        offline,
        pages,
        // Long paths need the same verbatim form for both names of a rename.
        dir: dir.canonicalize()?,
        first: *from,
        limit: to - from + 1,
        stage: tempfile::Builder::new()
            .prefix("pages-")
            .tempdir_in(i.paths.temp().canonicalize()?)?,
    }))
}

/// Returns whether the length was news.
fn set_length(i: &crate::Inner, chapter: ChapterId, item: &Item, count: u32) -> Result<bool> {
    if item.pages == Some(count) {
        return Ok(false);
    }
    if item.pages.is_some() {
        if item.offline {
            return Err(Error::new(
                ErrorKind::Conflict,
                format!("the chapter now has {count} pages"),
            )
            .key("error-chapter-changed"));
        }
        // The source replaced the chapter: old pages would be mixed with new ones.
        storage::remove_pages(&item.dir)?;
        fs::create_dir_all(&item.dir)?;
    }
    i.db.write(|tx| {
        tx.prepare_cached("UPDATE chapter SET pages=? WHERE id=?")?
            .execute(params![count, chapter.0])?;
        Ok(())
    })?;
    Ok(true)
}

/// Check a page that just arrived and move it into place in one step.
fn accept(i: &crate::Inner, page: PageId, item: &Item) -> Result<u64> {
    let staged = storage::page_file(item.stage.path(), page.index);
    let size = staged.metadata()?.len();
    ensure!(
        size <= MAX_PAGE_BYTES,
        Corrupt,
        "page {} has {size} bytes",
        page.index
    );
    let raw = fs::read(&staged)?;
    let checked = check::check(&raw)
        .map_err(|e| e.context(format!("page {} of chapter {}", page.index, page.chapter)))?;
    if !checked.whole {
        // A picture that comes back cut in the same way was published like that.
        let digest = ContentHash::of(&raw);
        let again = lock(&i.suspects).insert(page, digest) == Some(digest);
        ensure!(again, Corrupt, "page {} is cut short", page.index);
    }
    fs::rename(&staged, storage::page_file(&item.dir, page.index))?;
    Ok(size)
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
