//! Enlarging pages: from a decoded picture to finished pixels, tile by tile.
use crate::{
    Engine,
    analysis::{Analysis, analyse},
    custom::CustomModels,
    engine::SessionSpec,
    models::{Model, ModelChoice, Overrides, Use, missing, select},
    onnx::{self, Dimension, Element},
    plan::{Tiling, choose},
    sessions::{Resident, is_memory},
    store::{Layout, Part, ROWS, Saved, Segment, assemble, encode, squeeze},
    tiles::{Area, Canvas, Plan, Samples, bleed, pack},
};
use futures_util::{StreamExt, stream::FuturesUnordered};
use ort::{
    session::Session,
    value::{TensorRef, TensorRefMut},
};
use std::{
    collections::HashMap,
    fs::File,
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime},
};
use sumiya_cache::{DiskCache, RamCache};
use sumiya_core::{
    CancellationToken, ContentHash, Context, Ctl, Error, ErrorKind, Event, Noise, PageId, Picture,
    Priority, Profile, Provider, Result, UpscaleProgress, Urgency, ensure,
};
use sumiya_diagnostics::Metric;
use tokio::sync::Notify;

/// Largest result.
const MAX_OUTPUT: u64 = 160_000_000;
/// Results up to this many pixels are one picture. Taller ones come in bands, whose
/// memory is only asked for when a tile needs it.
const WHOLE: u64 = 24_000_000;
/// Rows per band. No texture is taller, so nobody has to cut them again.
const TALL_BAND: usize = 4096;
/// Results over this many pixels are not kept in memory at all: compressed on disk
/// while they are made, and read in pieces.
const IN_MEMORY: u64 = 64_000_000;
/// Rows per band of such a result. A multiple of the rows in a stored segment.
const DISK_BAND: usize = ROWS * 12;
/// Tiles of one page on their way at the same time: one being put into the page, one
/// on the card, one ready to follow it.
const DEPTH: usize = 3;

#[derive(Clone, Debug)]
pub struct UpscaleRequest {
    /// Only used to name the page in progress events.
    pub page: Option<PageId>,
    /// Digest of the file the picture was decoded from.
    pub content: ContentHash,
    pub picture: Picture,
    /// 2 or 4.
    pub factor: u8,
    pub profile: Profile,
    pub noise: Noise,
    pub overrides: Overrides,
    /// The part on screen, in pixels of the picture. Done first.
    pub focus: Option<Area>,
}

/// A part of the result that can be shown. A later update may refine the pixels along
/// the border between two tiles.
#[derive(Clone, Debug)]
pub struct TileUpdate {
    /// Pixels of the result.
    pub area: Area,
    pub picture: Picture,
    pub done: u32,
    pub tiles: u32,
}

/// An enlarged page.
#[derive(Debug)]
pub struct Upscaled {
    /// Name of the result in the disk cache.
    pub key: ContentHash,
    pub width: u32,
    pub height: u32,
    pub factor: u8,
    /// File name of the network.
    pub model: String,
    /// `Auto` when the result was read from disk.
    pub provider: Provider,
    pixels: Pixels,
}
#[derive(Debug)]
enum Pixels {
    /// Bands from top to bottom, all of them equally tall except the last one.
    Memory(Vec<Picture>),
    Disk(Saved),
}
impl Upscaled {
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    /// The whole result as one picture. Very tall results are not: see [`Self::bands`].
    pub fn picture(&self) -> Option<&Picture> {
        match self.bands() {
            [one] => Some(one),
            _ => None,
        }
    }
    /// The result in memory, cut into bands of at most 4096 rows if it is tall. Empty
    /// when it is so large that it stays on disk: ask for [`Self::rows`] then.
    pub fn bands(&self) -> &[Picture] {
        match &self.pixels {
            Pixels::Memory(bands) => bands,
            Pixels::Disk(_) => &[],
        }
    }
    /// Some rows of the result. Blocks when they have to be read from disk.
    pub fn rows(&self, top: u32, count: u32) -> Result<Picture> {
        ensure!(
            count > 0 && top.checked_add(count).is_some_and(|end| end <= self.height),
            Invalid,
            "rows {top}+{count} of {}",
            self.height
        );
        let bands = match &self.pixels {
            Pixels::Memory(bands) => bands,
            Pixels::Disk(saved) => return saved.rows(top..top + count),
        };
        let mut start = 0;
        let mut parts = Vec::new();
        for band in bands {
            let (from, to) = (top.max(start), (top + count).min(start + band.height()));
            if from < to {
                parts.push(band.crop(0, from - start, self.width, to - from)?);
            }
            start += band.height();
        }
        if parts.len() == 1 {
            return Ok(parts.remove(0));
        }
        let flat = |f: fn(&Picture) -> bool| parts.iter().all(f);
        let (opaque, gray) = (flat(Picture::is_opaque), flat(Picture::is_gray));
        let mut pixels = Vec::with_capacity(self.width as usize * count as usize * 4);
        for part in &parts {
            pixels.extend_from_slice(part.pixels());
        }
        Picture::new(self.width, count, pixels, opaque, gray)
    }
    /// Memory this value holds.
    pub fn bytes(&self) -> u64 {
        self.bands().iter().map(Picture::bytes).sum()
    }
}

/// How a result of this size is kept: rows per band, and whether it goes to disk.
fn shape(width: u32, height: u32) -> (usize, bool) {
    let pixels = u64::from(width) * u64::from(height);
    if pixels > IN_MEMORY {
        (DISK_BAND, true)
    } else if pixels > WHOLE {
        (TALL_BAND, false)
    } else {
        (usize::MAX / 2, false)
    }
}

/// Where the time of one page went, in milliseconds summed over its tiles. Packing,
/// running and blending overlap, so the sum is larger than `total`.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct Timing {
    pub tiles: u32,
    pub tile: u32,
    pub open: f64,
    pub pack: f64,
    pub run: f64,
    pub blend: f64,
    pub first_tile: f64,
    pub total: f64,
}

type Listener = Arc<dyn Fn(TileUpdate) + Send + Sync>;

/// A page being worked on. Several requests for it share the work.
struct Live {
    content: ContentHash,
    cancel: CancellationToken,
    urgency: Urgency,
    state: Mutex<LiveState>,
    finished: Notify,
}
#[derive(Default)]
struct LiveState {
    listeners: Vec<Listener>,
    focus: Option<Area>,
    waiting: usize,
    canvas: Option<Arc<Mutex<Canvas>>>,
    result: Option<Result<Arc<Upscaled>>>,
}
/// Leaving counts, so that work nobody waits for any more stops.
struct Seat(Arc<Live>);
impl Drop for Seat {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        state.waiting -= 1;
        if state.waiting == 0 {
            self.0.cancel.cancel();
        }
    }
}

/// A page that wants the card. Pages of equal urgency take turns page by page, not
/// tile by tile, or all of them would finish late.
struct Runner {
    urgency: Urgency,
    serial: u64,
    active: bool,
}
#[derive(Default)]
struct Gate {
    runners: Mutex<Vec<Runner>>,
    changed: Notify,
    serial: AtomicU64,
}
struct Pass<'a> {
    gate: &'a Gate,
    serial: u64,
}
impl Drop for Pass<'_> {
    fn drop(&mut self) {
        lock(&self.gate.runners).retain(|r| r.serial != self.serial);
        self.gate.changed.notify_waiters();
    }
}
impl Gate {
    /// Wait until no page at least as urgent is ahead.
    async fn enter(&self, ctl: &Ctl) -> Result<Pass<'_>> {
        let serial = self.serial.fetch_add(1, Relaxed);
        lock(&self.runners).push(Runner {
            urgency: ctl.urgency.clone(),
            serial,
            active: false,
        });
        let pass = Pass { gate: self, serial };
        loop {
            let changed = self.changed.notified();
            {
                let mut runners = lock(&self.runners);
                let mine = ctl.priority();
                let blocked = runners.iter().any(|r| {
                    let other = r.urgency.get();
                    r.serial != serial
                        && if r.active {
                            other <= mine
                        } else {
                            (other, r.serial) < (mine, serial)
                        }
                });
                if !blocked {
                    for r in runners.iter_mut().filter(|r| r.serial == serial) {
                        r.active = true;
                    }
                    return Ok(pass);
                }
            }
            // The urgency of a waiting page can rise without a signal.
            tokio::select! {
                () = changed => {}
                () = tokio::time::sleep(Duration::from_millis(40)) => {}
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Shared {
    engine: Engine,
    results: DiskCache,
    folders: Mutex<Vec<PathBuf>>,
    custom: CustomModels,
    analyses: RamCache<ContentHash, Analysis>,
    live: Mutex<HashMap<ContentHash, Arc<Live>>>,
    gate: Gate,
    /// Network files that were read and compared with their digest, while they stay the
    /// same size and age.
    networks: Mutex<HashMap<ContentHash, (SystemTime, Arc<TileNetwork>)>>,
    saving: tokio_util::task::TaskTracker,
    /// Tile buffers of the pages before: fresh memory costs as much as filling it.
    stock: Mutex<Vec<Buffers>>,
    last: Mutex<Timing>,
}
/// Buffers kept between pages: one page's worth, for one shape.
const STOCK: usize = DEPTH;

/// Enlarges pages and remembers the results. Cheap to clone.
#[derive(Clone)]
pub struct Upscaler(Arc<Shared>);

impl Upscaler {
    /// `results` is the cache of finished pages, with extension `png`. `folders` are
    /// searched for the official networks, first match first.
    pub fn new(engine: Engine, results: DiskCache, folders: Vec<PathBuf>) -> Self {
        let custom = CustomModels::new(folders.first().map(|f| f.join("custom")));
        Self(Arc::new(Shared {
            engine,
            results,
            folders: Mutex::new(folders),
            custom,
            analyses: RamCache::new(4096),
            live: Mutex::default(),
            gate: Gate::default(),
            networks: Mutex::default(),
            saving: tokio_util::task::TaskTracker::new(),
            stock: Mutex::default(),
            last: Mutex::default(),
        }))
    }
    pub fn engine(&self) -> &Engine {
        &self.0.engine
    }
    pub fn results(&self) -> &DiskCache {
        &self.0.results
    }
    /// Networks the reader added.
    pub fn custom(&self) -> &CustomModels {
        &self.0.custom
    }
    /// Networks were installed or removed.
    pub fn set_folders(&self, folders: Vec<PathBuf>) {
        *lock(&self.0.folders) = folders;
        lock(&self.0.networks).clear();
    }
    /// Where the time of the page finished last went.
    pub fn timing(&self) -> Timing {
        *lock(&self.0.last)
    }

    pub async fn analysis(
        &self,
        content: ContentHash,
        picture: &Picture,
        ctl: &Ctl,
    ) -> Result<Analysis> {
        if let Some(known) = self.0.analyses.peek(&content) {
            return Ok(known);
        }
        let picture = picture.clone();
        let found = self
            .0
            .engine
            .exec()
            .cpu(ctl, move || Ok(analyse(&picture)))
            .await?;
        self.0.analyses.insert(content, found, 1);
        Ok(found)
    }
    /// The network this request would use. Does not check that its file is there.
    pub async fn choice(&self, request: &UpscaleRequest, ctl: &Ctl) -> Result<ModelChoice> {
        let analysis = self
            .analysis(request.content, &request.picture, ctl)
            .await?;
        let shared = self.0.clone();
        let custom =
            if request.overrides.gray_model.is_some() || request.overrides.color_model.is_some() {
                self.0
                    .engine
                    .exec()
                    .disk(ctl, move || shared.custom.by_name())
                    .await?
            } else {
                HashMap::new()
            };
        select(
            &analysis,
            request.picture.size(),
            request.factor,
            request.profile,
            request.noise,
            &request.overrides,
            &custom,
        )
    }

    /// A result made earlier, if it is still there. Never touches the card.
    pub async fn cached(
        &self,
        request: &UpscaleRequest,
        ctl: &Ctl,
    ) -> Result<Option<Arc<Upscaled>>> {
        let choice = self.choice(request, ctl).await?;
        self.read(result_key(request, &choice), &choice, request, ctl)
            .await
    }
    async fn read(
        &self,
        key: ContentHash,
        choice: &ModelChoice,
        request: &UpscaleRequest,
        ctl: &Ctl,
    ) -> Result<Option<Arc<Upscaled>>> {
        let shared = self.0.clone();
        let (factor, model) = (choice.model.factor, choice.model.name.clone());
        let size = request.picture.size();
        self.0
            .engine
            .exec()
            .disk(ctl, move || {
                let Some(path) = shared.results.get(&key.to_string())? else {
                    return Ok(None);
                };
                let saved = Saved::open(&path).and_then(|saved| {
                    let (width, height) = (saved.layout.width, saved.layout.height);
                    ensure!(
                        (width, height) == (size.0 * u32::from(factor), size.1 * u32::from(factor)),
                        Corrupt,
                        "a result of the wrong size"
                    );
                    let pixels = match shape(width, height) {
                        (_, true) => Pixels::Disk(saved),
                        (band, false) => Pixels::Memory(
                            (0..height)
                                .step_by(band.min(height as usize))
                                .map(|top| {
                                    let end = u64::from(top) + band as u64;
                                    saved.rows(top..end.min(u64::from(height)) as u32)
                                })
                                .collect::<Result<_>>()?,
                        ),
                    };
                    Ok(Upscaled {
                        key,
                        width,
                        height,
                        factor,
                        model,
                        provider: Provider::Auto,
                        pixels,
                    })
                });
                match saved {
                    Ok(found) => Ok(Some(Arc::new(found))),
                    Err(e) => {
                        // It can be made again, so a damaged file is only a miss.
                        tracing::warn!(path = %path.display(), "unreadable result: {e:#}");
                        Ok(None)
                    }
                }
            })
            .await
    }

    /// Enlarge a page, or return the stored result. `on_tiles` receives finished parts
    /// while the rest is still being made, from a worker thread, the part in `focus`
    /// first. Returns as soon as the pixels are ready; the file is written afterwards.
    pub async fn upscale(
        &self,
        request: &UpscaleRequest,
        ctl: &Ctl,
        on_tiles: impl Fn(TileUpdate) + Send + Sync + 'static,
    ) -> Result<Arc<Upscaled>> {
        self.work(request, ctl, Arc::new(on_tiles), false).await
    }
    /// Like [`Self::upscale`], making the result again even if it is stored.
    pub async fn refresh(
        &self,
        request: &UpscaleRequest,
        ctl: &Ctl,
        on_tiles: impl Fn(TileUpdate) + Send + Sync + 'static,
    ) -> Result<Arc<Upscaled>> {
        self.work(request, ctl, Arc::new(on_tiles), true).await
    }

    async fn work(
        &self,
        request: &UpscaleRequest,
        ctl: &Ctl,
        listener: Listener,
        again: bool,
    ) -> Result<Arc<Upscaled>> {
        ctl.check()?;
        let choice = self.choice(request, ctl).await?;
        let factor = u64::from(choice.model.factor);
        ensure!(
            request.picture.area() * factor * factor <= MAX_OUTPUT,
            Unsupported,
            "the result would exceed {MAX_OUTPUT} pixels"
        );
        let key = result_key(request, &choice);
        if !again && let Some(found) = self.read(key, &choice, request, ctl).await? {
            return Ok(found);
        }
        let (live, _seat) = self.join(key, request, choice, ctl, listener).await?;
        loop {
            let finished = live.finished.notified();
            if let Some(result) = lock(&live.state).result.clone() {
                return result;
            }
            tokio::select! {
                () = finished => {}
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
                // Pass a risen urgency on to the shared work.
                () = tokio::time::sleep(Duration::from_millis(40)) => {
                    live.urgency.raise(ctl.priority());
                }
            }
        }
    }

    /// Take part in the work for `key`, starting it if nobody has.
    async fn join(
        &self,
        key: ContentHash,
        request: &UpscaleRequest,
        choice: ModelChoice,
        ctl: &Ctl,
        listener: Listener,
    ) -> Result<(Arc<Live>, Seat)> {
        let (live, fresh) = {
            let mut table = lock(&self.0.live);
            let existing = table.get(&key).cloned().filter(|live| {
                // The last one to leave cancels while holding the same lock.
                let mut state = lock(&live.state);
                let running = !live.cancel.is_cancelled();
                state.waiting += usize::from(running);
                running
            });
            let fresh = existing.is_none();
            let live = existing.unwrap_or_else(|| {
                let live = Arc::new(Live {
                    content: request.content,
                    cancel: CancellationToken::new(),
                    urgency: ctl.urgency.clone(),
                    state: Mutex::new(LiveState {
                        waiting: 1,
                        ..LiveState::default()
                    }),
                    finished: Notify::new(),
                });
                table.insert(key, live.clone());
                live
            });
            (live, fresh)
        };
        let seat = Seat(live.clone());
        live.urgency.raise(ctl.priority());
        let canvas = {
            let mut state = lock(&live.state);
            state.listeners.push(listener.clone());
            if request.focus.is_some() {
                state.focus = request.focus;
            }
            state.canvas.clone()
        };
        if fresh {
            let (this, live, request) = (self.clone(), live.clone(), request.clone());
            self.0.engine.exec().spawn(async move {
                let mut inner = Ctl::new(live.urgency.get()).cancel_with(live.cancel.clone());
                inner.urgency = live.urgency.clone();
                let result = this.run(key, &request, &choice, &live, &inner).await;
                let mut table = lock(&this.0.live);
                if table.get(&key).is_some_and(|l| Arc::ptr_eq(l, &live)) {
                    table.remove(&key);
                }
                drop(table);
                let mut state = lock(&live.state);
                state.result = Some(result);
                state.listeners.clear();
                state.canvas = None;
                drop(state);
                live.finished.notify_waiters();
            });
        } else if let Some(canvas) = canvas {
            // Whoever joins late gets what is already there.
            self.0
                .engine
                .exec()
                .cpu(ctl, move || {
                    let canvas = lock(&canvas);
                    tell(&canvas, &canvas.done(), &[listener])
                })
                .await?;
        }
        Ok((live, seat))
    }
    /// Look at another part of a page that is being made.
    pub fn refocus(&self, content: ContentHash, focus: Area) {
        // The table is small: only pages being worked on.
        for live in lock(&self.0.live).values() {
            if live.content == content {
                lock(&live.state).focus = Some(focus);
            }
        }
    }

    async fn run(
        &self,
        key: ContentHash,
        request: &UpscaleRequest,
        choice: &ModelChoice,
        live: &Arc<Live>,
        ctl: &Ctl,
    ) -> Result<Arc<Upscaled>> {
        let engine = &self.0.engine;
        let _pass = self.0.gate.enter(ctl).await?;
        let start = Instant::now();
        engine.prepare(ctl).await?;
        let network = self.network(&choice.model, ctl).await?;
        let timer = Metric::Inference.timer();
        let mut refused: Vec<(Provider, u32)> = Vec::new();
        let mut last: Option<Error> = None;
        let mut retried = false;
        loop {
            ctl.check()?;
            let providers = match engine.candidates(request.overrides.provider, &network.model.name)
            {
                Ok(list) => list,
                Err(e) => return Err(last.unwrap_or(e)),
            };
            let Some((tiling, _)) = choose(
                engine,
                &network,
                request.picture.size(),
                &providers,
                request.overrides.tile,
                ctl.priority(),
                &refused,
            ) else {
                return Err(last.unwrap_or_else(|| {
                    Error::new(ErrorKind::Gpu, "no provider left").key("error-gpu-failed")
                }));
            };
            let spec = network.spec(tiling.provider, tiling.side);
            let opened = self.open(&network, &spec, tiling.side, ctl).await;
            // A network that cannot be opened will not open tomorrow either. One that
            // fails while running may be the victim of a driver that restarted.
            let lasting = opened.is_err();
            let result = match opened {
                Ok((session, ready)) => {
                    self.attempt(
                        key, request, choice, &network, tiling, session, ready, live, ctl, start,
                    )
                    .await
                }
                Err(e) => Err(e),
            };
            let e = match result {
                Ok(result) => {
                    drop(timer);
                    return Ok(result);
                }
                Err(e) => e,
            };
            // Only what comes from the card or its libraries is a reason to try another
            // way. A full disk stays full.
            if !matches!(
                e.kind(),
                ErrorKind::Gpu | ErrorKind::Component | ErrorKind::Unsupported
            ) {
                timer.discard();
                return Err(e);
            }
            tracing::warn!(
                provider = %tiling.provider,
                tile = tiling.side,
                model = network.model.name,
                "{e:#}"
            );
            engine.discard(&spec);
            if is_memory(&e) {
                // Other networks can make room; if there are none, smaller tiles may fit.
                if !engine.yield_memory(ctl).await? {
                    refused.push((tiling.provider, tiling.side));
                }
            } else if lasting {
                engine.remember_failure(tiling.provider, &network.model.name, &e);
                refused.push((tiling.provider, 0));
            } else if retried {
                refused.push((tiling.provider, 0));
            } else {
                retried = true;
            }
            last = Some(e.arg("provider", tiling.provider.title()));
        }
    }

    async fn attempt(
        &self,
        key: ContentHash,
        request: &UpscaleRequest,
        choice: &ModelChoice,
        network: &Arc<TileNetwork>,
        tiling: Tiling,
        resident: Arc<Resident>,
        ready: bool,
        live: &Arc<Live>,
        ctl: &Ctl,
        start: Instant,
    ) -> Result<Arc<Upscaled>> {
        let engine = &self.0.engine;
        let exec = engine.exec();
        let mut timing = Timing {
            tile: tiling.side,
            open: if ready { 0. } else { ms(resident.opening) },
            ..Timing::default()
        };
        let model = &network.model;
        let factor = usize::from(model.factor);
        // A network with one channel only sees lightness, whatever the page is.
        let gray = choice.gray || network.input_channels == 1;
        let tinted = gray
            && !request.picture.is_gray()
            && (!choice.gray
                || self
                    .analysis(request.content, &request.picture, ctl)
                    .await?
                    .tinted);
        let plan = Plan::new(
            request.picture.width(),
            request.picture.height(),
            tiling.side as usize,
            model.margins(),
            factor,
        );
        let layout = Layout {
            width: request.picture.width() * u32::from(model.factor),
            height: request.picture.height() * u32::from(model.factor),
            gray: gray && !tinted,
            opaque: request.picture.is_opaque(),
        };
        let (band, to_disk) = shape(layout.width, layout.height);
        let (picture, sheet) = (request.picture.clone(), plan.clone());
        let (source, canvas) = exec
            .cpu(ctl, move || {
                let source = bleed(&picture)?;
                let canvas = Canvas::new(source.clone(), sheet, gray, tinted, band);
                Ok((source, Arc::new(Mutex::new(canvas))))
            })
            .await?;
        lock(&live.state).canvas = Some(canvas.clone());
        let shelf = if !to_disk {
            None
        } else {
            let folder = self.0.results.dir().to_owned();
            let shelf = exec.disk(ctl, move || Shelf::new(&folder, layout)).await?;
            Some(Arc::new(Mutex::new(shelf)))
        };

        let plan = Arc::new(plan);
        let count = plan.count();
        timing.tiles = count as u32;
        let mut waiting: Vec<usize> = (0..count).collect();
        // Allocates now, while the first tile is being prepared and run.
        let early = canvas.clone();
        let _ = exec.cpu_pool().post(ctl, move || lock(&early).reserve());
        let mut spare = std::mem::take(&mut *lock(&self.0.stock));
        spare.retain(|b| network.fits(b, plan.side));
        let mut running = FuturesUnordered::new();
        let mut finished: Vec<(usize, Picture)> = Vec::new();
        loop {
            while running.len() < DEPTH && !waiting.is_empty() {
                let focus = lock(&live.state).focus;
                let Some(tile) = plan.next(&waiting, focus) else {
                    break;
                };
                waiting.retain(|t| *t != tile);
                let buffers = spare.pop();
                running.push(self.tile(
                    tile,
                    buffers,
                    source.clone(),
                    plan.clone(),
                    gray,
                    network.clone(),
                    resident.clone(),
                    canvas.clone(),
                    shelf.clone(),
                    live.clone(),
                    ctl,
                ));
            }
            let Some(result) = running.next().await else {
                break;
            };
            let done: Done = result?;
            timing.pack += ms(done.pack);
            timing.run += ms(done.run);
            timing.blend += ms(done.blend);
            if timing.first_tile == 0. {
                timing.first_tile = ms(start.elapsed());
            }
            spare.push(done.buffers);
            finished.extend(done.bands);
            exec.emit(Event::Upscale(UpscaleProgress {
                page: request.page,
                done: count as u32 - waiting.len() as u32 - running.len() as u32,
                tiles: count as u32,
            }));
        }
        timing.total = ms(start.elapsed());
        *lock(&self.0.last) = timing;
        spare.truncate(STOCK);
        *lock(&self.0.stock) = spare;
        if let Some(row) = engine.profiles().learn(
            tiling.provider,
            &model.name,
            tiling.side,
            None,
            Some(timing.run / f64::from(timing.tiles)),
        ) {
            engine.save_profiles(vec![row]);
        }
        self.recall(network, tiling);

        let pixels = if let Some(shelf) = shelf {
            let (results, name) = (self.0.results.clone(), key.to_string());
            Pixels::Disk(
                exec.disk(ctl, move || lock(&shelf).finish(&results, &name))
                    .await?,
            )
        } else {
            finished.sort_by_key(|(i, _)| *i);
            let bands: Vec<Picture> = finished.into_iter().map(|(_, p)| p).collect();
            self.save(key, layout, bands.clone());
            Pixels::Memory(bands)
        };
        tracing::debug!(
            model = model.name,
            provider = %tiling.provider,
            tile = tiling.side,
            tiles = count,
            ms = timing.total,
            "page enlarged"
        );
        Ok(Arc::new(Upscaled {
            key,
            width: layout.width,
            height: layout.height,
            factor: model.factor,
            model: model.name.clone(),
            provider: tiling.provider,
            pixels,
        }))
    }

    /// One tile through all its stages.
    async fn tile(
        &self,
        tile: usize,
        buffers: Option<Buffers>,
        source: Picture,
        plan: Arc<Plan>,
        gray: bool,
        network: Arc<TileNetwork>,
        resident: Arc<Resident>,
        canvas: Arc<Mutex<Canvas>>,
        shelf: Option<Arc<Mutex<Shelf>>>,
        live: Arc<Live>,
        ctl: &Ctl,
    ) -> Result<Done> {
        let engine = &self.0.engine;
        let exec = engine.exec();
        let (sheet, net) = (plan.clone(), network.clone());
        let (buffers, packing) = exec
            .cpu(ctl, move || {
                let start = Instant::now();
                let _timer = Metric::TilePack.timer();
                let mut buffers = buffers.unwrap_or_else(|| net.buffers(sheet.side));
                pack(
                    &source,
                    &sheet,
                    tile,
                    net.input_channels,
                    gray,
                    &mut buffers.input,
                )?;
                Ok((buffers, start.elapsed()))
            })
            .await?;
        let net = network.clone();
        let (buffers, running) = engine
            .turn(ctl, resident, move |session| {
                let start = Instant::now();
                let _timer = Metric::TileRun.timer();
                let mut buffers = buffers;
                net.run(session, &mut buffers)?;
                Ok((buffers, start.elapsed()))
            })
            .await?;
        let (merging, live) = (canvas.clone(), live.clone());
        let (buffers, bands, blending) = exec
            .cpu(ctl, move || {
                let mut canvas = lock(&merging);
                let start = Instant::now();
                let bands = Metric::TileBlend
                    .time(|| canvas.merge(tile, &buffers.output, network.output_channels))?;
                let blending = start.elapsed();
                // Still holding the page, so that nobody receives an older version of a
                // border after a newer one.
                let listeners = lock(&live.state).listeners.clone();
                tell(&canvas, &[tile], &listeners)?;
                Ok((buffers, bands, blending))
            })
            .await?;
        let mut kept = bands;
        if let Some(shelf) = shelf {
            for (band, picture) in kept.drain(..) {
                let (shelf, canvas) = (shelf.clone(), canvas.clone());
                exec.cpu(ctl, move || {
                    Shelf::put(&shelf, band, &picture)?;
                    lock(&canvas).forget(band);
                    Ok(())
                })
                .await?;
            }
        }
        Ok(Done {
            buffers,
            bands: kept,
            pack: packing,
            run: running,
            blend: blending,
        })
    }

    /// Write a finished page to the cache when nothing more urgent is going on.
    fn save(&self, key: ContentHash, layout: Layout, bands: Vec<Picture>) {
        let shared = self.0.clone();
        let ctl = Ctl::new(Priority::Background);
        let work = async move {
            let exec = shared.engine.exec().clone();
            let timer = Metric::ResultSave.timer();
            let result = async {
                let raw = exec.cpu(&ctl, move || encode(layout, &bands)).await?;
                let results = shared.results.clone();
                exec.disk(&ctl, move || {
                    results.put(&key.to_string(), &raw)?;
                    results.trim()
                })
                .await
            }
            .await;
            if let Err(e) = result {
                timer.discard();
                tracing::warn!("saving an enlarged page: {e:#}");
            }
        };
        self.0.saving.spawn_on(work, self.0.engine.exec().handle());
    }
    /// Give back the memory kept to make the next page faster.
    pub fn trim_memory(&self) {
        lock(&self.0.stock).clear();
    }
    /// Wait until every finished page is on disk.
    pub async fn settle(&self) {
        while !self.0.saving.is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// Hand finished tiles to everyone who waits for the page.
fn tell(canvas: &Canvas, tiles: &[usize], listeners: &[Listener]) -> Result<()> {
    if listeners.is_empty() {
        return Ok(());
    }
    for tile in tiles {
        for (area, picture) in canvas.view(*tile)? {
            for listener in listeners {
                listener(TileUpdate {
                    area,
                    picture: picture.clone(),
                    done: canvas.finished() as u32,
                    tiles: canvas.tiles() as u32,
                });
            }
        }
    }
    Ok(())
}

struct Done {
    buffers: Buffers,
    /// Parts of the result this tile completed.
    bands: Vec<(usize, Picture)>,
    pack: Duration,
    run: Duration,
    blend: Duration,
}
pub(crate) fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.
}

/// Names a result. The provider and the tiles are left out: they change the pixels by
/// less than anyone can see.
fn result_key(request: &UpscaleRequest, choice: &ModelChoice) -> ContentHash {
    ContentHash::of_parts([
        b"upscaled-3".as_slice(),
        request.content.bytes(),
        choice.model.sha.bytes(),
        &[choice.model.factor, u8::from(choice.gray)],
    ])
}

/// The bands of a very large result, compressed, in a file that has no name yet.
struct Shelf {
    file: File,
    layout: Layout,
    end: u64,
    segments: Vec<Option<(u64, Segment)>>,
}
impl Shelf {
    fn new(folder: &std::path::Path, layout: Layout) -> Result<Self> {
        std::fs::create_dir_all(folder)?;
        Ok(Self {
            file: tempfile::tempfile_in(folder)?,
            layout,
            end: 0,
            segments: (0..layout.segments()).map(|_| None).collect(),
        })
    }
    fn put(shelf: &Mutex<Self>, band: usize, picture: &Picture) -> Result<()> {
        let layout = lock(shelf).layout;
        let first = band * (DISK_BAND / ROWS);
        for (i, rows) in picture
            .pixels()
            .chunks(layout.width as usize * 4 * ROWS)
            .enumerate()
        {
            let mut segment = squeeze(layout, first + i, rows)?;
            let mut shelf = lock(shelf);
            let at = shelf.end;
            shelf.file.seek(SeekFrom::Start(at))?;
            shelf.file.write_all(&segment.data)?;
            shelf.end += segment.data.len() as u64;
            segment.park();
            shelf.segments[first + i] = Some((at, segment));
        }
        Ok(())
    }
    fn finish(&mut self, results: &DiskCache, name: &str) -> Result<Saved> {
        let mut parts: Vec<Part> = Vec::with_capacity(self.segments.len());
        for segment in &self.segments {
            let (at, segment) = segment
                .as_ref()
                .or_kind(ErrorKind::Internal, "a band is missing")?;
            parts.push(segment.parked(&self.file, *at));
        }
        let layout = self.layout;
        let path = results.put_with(name, |file| {
            let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
            assemble(layout, &parts, &mut out)?;
            out.flush()?;
            Ok(())
        })?;
        let saved = Saved::open(&path)?;
        results.trim()?;
        Ok(saved)
    }
}

/// A network that turns tiles into larger tiles, and how to feed it.
#[derive(Clone, Debug)]
pub(crate) struct TileNetwork {
    pub model: Model,
    pub file: PathBuf,
    pub input: String,
    pub output: String,
    pub input_half: bool,
    pub output_half: bool,
    pub input_channels: usize,
    pub output_channels: usize,
    /// Names of the open dimensions, height then width.
    pub sides: [Option<String>; 2],
}
pub(crate) struct Buffers {
    pub input: Samples,
    pub output: Samples,
}
impl TileNetwork {
    /// Understand a network file. `factor` is what its results are enlarged by.
    pub fn read(model: Model, file: PathBuf, raw: &[u8]) -> Result<Self> {
        let signature = onnx::signature(raw)?;
        ensure!(
            signature.inputs.len() == 1 && signature.outputs.len() == 1,
            Unsupported,
            "the network needs one input and one output"
        );
        let (input, output) = (&signature.inputs[0], &signature.outputs[0]);
        ensure!(
            input.shape.len() == 4 && output.shape.len() == 4,
            Unsupported,
            "the network does not work on pictures"
        );
        let half = |element| match element {
            Element::F16 => Ok(true),
            Element::F32 => Ok(false),
            other => Err(Error::new(
                ErrorKind::Unsupported,
                format!("the network works with {other:?}"),
            )),
        };
        let channels = |dimension: &Dimension| match dimension {
            Dimension::Fixed(1) => Ok(1),
            // Not written in the file: colour is what most networks expect.
            Dimension::Fixed(3) | Dimension::Named(_) | Dimension::Unknown => Ok(3),
            Dimension::Fixed(n) => Err(Error::new(
                ErrorKind::Unsupported,
                format!("the network has {n} channels"),
            )),
        };
        let side = |dimension: &Dimension| match dimension {
            Dimension::Named(name) => Some(name.clone()),
            _ => None,
        };
        Ok(Self {
            input_half: half(input.element)?,
            output_half: half(output.element)?,
            input_channels: channels(&input.shape[1])?,
            output_channels: channels(&output.shape[1])?,
            sides: [side(&input.shape[2]), side(&input.shape[3])],
            input: input.name.clone(),
            output: output.name.clone(),
            model,
            file,
        })
    }
    pub fn spec(&self, provider: Provider, side: u32) -> SessionSpec {
        let side = i64::from(side);
        SessionSpec {
            file: self.file.clone(),
            sha: self.model.sha,
            provider,
            dimensions: self
                .sides
                .iter()
                .flatten()
                .map(|name| (name.clone(), side))
                .collect(),
            shapes: Some(vec![(
                self.input.clone(),
                vec![1, self.input_channels as i64, side, side],
            )]),
        }
    }
    pub fn buffers(&self, side: usize) -> Buffers {
        let factor = usize::from(self.model.factor);
        let area = side * side;
        Buffers {
            input: Samples::new(self.input_half, self.input_channels * area),
            output: Samples::new(
                self.output_half,
                self.output_channels * area * factor * factor,
            ),
        }
    }
    fn fits(&self, buffers: &Buffers, side: usize) -> bool {
        let factor = usize::from(self.model.factor);
        buffers.input.len() == self.input_channels * side * side
            && buffers.output.len() == self.output_channels * side * side * factor * factor
    }
    /// The precision the session works in. It is not that of the file where the card has no
    /// half precision; see `precision`.
    fn agree(session: &Session, buffers: &mut Buffers) {
        let half = |port: &ort::value::Outlet| {
            port.dtype().tensor_type().map(Element::from) == Some(Element::F16)
        };
        if let ([input, ..], [output, ..]) = (session.inputs(), session.outputs()) {
            buffers.input.convert(half(input));
            if buffers.output.is_half() != half(output) {
                buffers.output = Samples::new(half(output), buffers.output.len());
            }
        }
    }
    /// Run one tile without knowing how large the result is. Returns its shape and its
    /// numbers.
    pub fn run_free(
        &self,
        session: &mut Session,
        buffers: &mut Buffers,
    ) -> Result<(Vec<i64>, Vec<f32>)> {
        use crate::engine::gpu_error;
        Self::agree(session, buffers);
        let side = (buffers.input.len() / self.input_channels).isqrt();
        let shape = [1, self.input_channels, side, side];
        let outputs = match &buffers.input {
            Samples::Half(v) => session.run(ort::inputs![
                TensorRef::from_array_view((shape, v.as_slice())).map_err(gpu_error)?
            ]),
            Samples::Full(v) => session.run(ort::inputs![
                TensorRef::from_array_view((shape, v.as_slice())).map_err(gpu_error)?
            ]),
        }
        .map_err(gpu_error)?;
        if buffers.output.is_half() {
            let (shape, v) = outputs[0]
                .try_extract_tensor::<half::f16>()
                .map_err(gpu_error)?;
            Ok((shape.to_vec(), v.iter().map(|x| x.to_f32()).collect()))
        } else {
            let (shape, v) = outputs[0].try_extract_tensor::<f32>().map_err(gpu_error)?;
            Ok((shape.to_vec(), v.to_vec()))
        }
    }
    /// Run one tile. The runtime reads and writes our buffers directly.
    pub fn run(&self, session: &mut Session, buffers: &mut Buffers) -> Result<()> {
        use crate::engine::gpu_error;
        Self::agree(session, buffers);
        let side = (buffers.input.len() / self.input_channels).isqrt();
        let large = side * usize::from(self.model.factor);
        let shape = [1, self.input_channels, side, side];
        let result = [1, self.output_channels, large, large];
        let mut binding = session.create_binding().map_err(gpu_error)?;
        match &buffers.input {
            Samples::Half(v) => {
                let tensor =
                    TensorRef::from_array_view((shape, v.as_slice())).map_err(gpu_error)?;
                binding.bind_input(self.input.as_str(), &*tensor)
            }
            Samples::Full(v) => {
                let tensor =
                    TensorRef::from_array_view((shape, v.as_slice())).map_err(gpu_error)?;
                binding.bind_input(self.input.as_str(), &*tensor)
            }
        }
        .map_err(gpu_error)?;
        match &mut buffers.output {
            Samples::Half(v) => {
                let tensor = TensorRefMut::from_array_view_mut((result, v.as_mut_slice()))
                    .map_err(gpu_error)?;
                binding.bind_output(self.output.as_str(), tensor)
            }
            Samples::Full(v) => {
                let tensor = TensorRefMut::from_array_view_mut((result, v.as_mut_slice()))
                    .map_err(gpu_error)?;
                binding.bind_output(self.output.as_str(), tensor)
            }
        }
        .map_err(gpu_error)?;
        session.run_binding(&binding).map_err(gpu_error)?;
        Ok(())
    }
}

impl Upscaler {
    /// Find the file of a network and make sure it is the right one.
    pub(crate) async fn network(&self, model: &Model, ctl: &Ctl) -> Result<Arc<TileNetwork>> {
        let (shared, model) = (self.0.clone(), model.clone());
        self.0
            .engine
            .exec()
            .disk(ctl, move || {
                let age = |file: &Path| file.metadata().and_then(|m| m.modified()).ok();
                let known = lock(&shared.networks).get(&model.sha).cloned();
                if let Some((time, network)) = known
                    && age(&network.file) == Some(time)
                {
                    return Ok(network);
                }
                let places: Vec<PathBuf> = if model.official {
                    lock(&shared.folders)
                        .iter()
                        .map(|f| f.join(&model.name))
                        .collect()
                } else {
                    shared.custom.file(&model.name).into_iter().collect()
                };
                for file in places {
                    let (Some(time), Ok(raw)) = (age(&file), std::fs::read(&file)) else {
                        continue;
                    };
                    if ContentHash::of(&raw) != model.sha {
                        tracing::warn!(file = %file.display(), "not the file it claims to be");
                        continue;
                    }
                    let network = Arc::new(TileNetwork::read(model.clone(), file, &raw)?);
                    lock(&shared.networks).insert(model.sha, (time, network.clone()));
                    return Ok(network);
                }
                Err(missing(&model))
            })
            .await
    }
    /// Open the session of a tiling, and learn how long that takes.
    async fn open(
        &self,
        network: &TileNetwork,
        spec: &SessionSpec,
        side: u32,
        ctl: &Ctl,
    ) -> Result<(Arc<Resident>, bool)> {
        let engine = &self.0.engine;
        let resident = engine.is_resident(spec);
        let compiled = engine.loader().is_compiled(spec);
        let session = engine.session(spec, ctl).await?;
        // The first time includes the compilation, which never happens again.
        if !resident && compiled {
            let learned = engine.profiles().learn(
                spec.provider,
                &network.model.name,
                side,
                Some(ms(session.opening)),
                None,
            );
            engine.save_profiles(learned.into_iter().collect());
        }
        Ok((session, resident))
    }

    /// Remember which networks were used last, to open them at the next start.
    fn recall(&self, network: &TileNetwork, tiling: Tiling) {
        let engine = &self.0.engine;
        let entry = Recent {
            model: network.model.name.clone(),
            tile: tiling.side,
            provider: tiling.provider,
        };
        let shared = self.0.clone();
        let ctl = Ctl::new(Priority::Background);
        let exec = engine.exec().clone();
        engine.exec().spawn(async move {
            let work = exec.disk(&ctl, move || {
                let db = shared.results.database();
                let mut list: Vec<Recent> = db.get(RECENT)?.unwrap_or_default();
                if list.first() == Some(&entry) {
                    return Ok(());
                }
                list.retain(|e| e != &entry);
                list.insert(0, entry);
                list.truncate(2);
                db.set(RECENT, &list)
            });
            if let Err(e) = work.await {
                tracing::debug!("remembering the last networks: {e:#}");
            }
        });
    }
    /// Compile the installed networks for TensorRT-RTX, which takes seconds for each and
    /// happens once per driver. Without it the first page that needs a network waits.
    /// Meant for idle moments; continues where it was cancelled. Other providers have
    /// nothing to prepare. Returns how many graphs were made.
    pub async fn compile_ahead(&self, factor: u8, ctl: &Ctl) -> Result<u32> {
        let engine = &self.0.engine;
        engine.prepare(ctl).await?;
        let mut made = 0;
        for model in crate::models::official_models() {
            ctl.check()?;
            if model.factor != factor {
                continue;
            }
            let network = match self.network(model, ctl).await {
                Ok(network) => network,
                Err(e) if e.kind() == ErrorKind::Component => continue,
                Err(e) => return Err(e),
            };
            // A page as this network usually gets it.
            let size = match model.purpose {
                Use::Gray(height) => (height * 7 / 10, height),
                _ => (1200, 1700),
            };
            let Ok(providers) = engine.candidates(Provider::Auto, &model.name) else {
                continue;
            };
            let priority = Priority::Background;
            let chosen = choose(engine, &network, size, &providers, 0, priority, &[]);
            let Some((tiling, _)) = chosen else { continue };
            let spec = network.spec(tiling.provider, tiling.side);
            if engine.loader().is_compiled(&spec) {
                continue;
            }
            match engine.session(&spec, ctl).await {
                Ok(_) => made += 1,
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => engine.remember_failure(tiling.provider, &model.name, &e),
            }
        }
        Ok(made)
    }
    /// Open the networks used last, so that the first page does not wait for them.
    /// Meant to run at low priority after the start. Never downloads anything.
    pub async fn warm_up(&self, ctl: &Ctl) -> Result<u32> {
        let engine = &self.0.engine;
        engine.prepare(ctl).await?;
        let shared = self.0.clone();
        let (list, custom) = engine
            .exec()
            .disk(ctl, move || {
                let list: Option<Vec<Recent>> = shared.results.database().get(RECENT)?;
                Ok((list.unwrap_or_default(), shared.custom.by_name()?))
            })
            .await?;
        let mut opened = 0;
        for entry in list {
            ctl.check()?;
            let model = crate::models::official_models()
                .iter()
                .find(|m| m.name == entry.model)
                .or_else(|| custom.get(&entry.model));
            let Some(model) = model else { continue };
            let usable = engine
                .candidates(Provider::Auto, &model.name)
                .is_ok_and(|list| list.contains(&entry.provider));
            if !usable || !(160..=1024).contains(&entry.tile) {
                continue;
            }
            let network = match self.network(model, ctl).await {
                Ok(network) => network,
                Err(e) if e.is_cancelled() => return Err(e),
                Err(_) => continue,
            };
            let spec = network.spec(entry.provider, entry.tile);
            match self.open(&network, &spec, entry.tile, ctl).await {
                Ok(_) => opened += 1,
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => {
                    engine.remember_failure(entry.provider, &model.name, &e);
                    tracing::warn!("warming up: {e:#}");
                }
            }
        }
        Ok(opened)
    }
}
const RECENT: &str = "recent_networks";
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Recent {
    model: String,
    tile: u32,
    provider: Provider,
}
