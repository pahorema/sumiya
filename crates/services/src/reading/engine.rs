//! Turns wishes into pages ready to be drawn.
//!
//! The reader screen says, every time something changes, which pages it wants and at
//! which size. The engine compares that with what it has: it starts what is missing,
//! hurries what became urgent, stops what nobody wants. Each page moves through the
//! same steps, and every finished step can be seen at once:
//!
//! bytes → decoded → (margins trimmed) → resampled for the screen → texture
//!                                     ↘ enhanced on the GPU → resampled → texture
use async_trait::async_trait;
use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use sumiya_cache::RamCache;
use sumiya_core::{CancellationToken, Ctl, Error, ErrorKind, PageId, Picture, Priority, Result};
use sumiya_diagnostics::{Counter, Gauge, Metric};
use sumiya_exec::Exec;
use sumiya_reader::Bytes;

/// Where the bytes of a page come from: the disk, an archive, a source.
#[async_trait]
pub trait PageBytes: Send + Sync + 'static {
    async fn bytes(&self, page: PageId, ctl: &Ctl) -> Result<Bytes>;
}
/// A network the reader can pick by hand, to compare it with another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    /// What [`Enhance::enhance_with`] takes.
    pub id: String,
    /// What the reader sees.
    pub name: String,
}
/// What makes a page better than it came. Implemented by the upscaler.
#[async_trait]
pub trait Enhance: Send + Sync + 'static {
    /// `partial` receives the fraction finished so far. `rows` are the top and the bottom
    /// of what the screen shows, 0 to 1: that part comes first.
    async fn enhance(
        &self,
        page: PageId,
        picture: &Picture,
        factor: u8,
        rows: Option<(f32, f32)>,
        partial: &(dyn Fn(f32) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<Picture>;
    /// The networks that are here for black and white pages, or for colour ones.
    fn models(&self, _gray: bool) -> Vec<Model> {
        Vec::new()
    }
    /// The same with a network chosen by hand.
    async fn enhance_with(
        &self,
        model: &str,
        _picture: &Picture,
        _factor: u8,
        _ctl: &Ctl,
    ) -> Result<Picture> {
        Err(Error::new(ErrorKind::Unsupported, format!("model {model}")))
    }
}
/// One step in the making of a page, from something to something.
type Step<A, B> = Box<dyn Fn(&A) -> Result<B> + Send + Sync>;
/// These rows of a picture resized to exactly a width and a height.
type Resample = Box<dyn Fn(&Picture, u32, u32, Range<u32>) -> Result<Picture> + Send + Sync>;
/// How pictures are prepared. Plain functions, given once.
pub struct Craft<T> {
    pub decode: Step<[u8], Picture>,
    pub trim: Step<Picture, Picture>,
    pub resample: Resample,
    /// Hands a finished picture to the GPU.
    pub finish: Step<Picture, T>,
}

/// One page the screen would like to have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Want {
    pub page: PageId,
    pub priority: Priority,
    /// Without its empty margins.
    pub trim: bool,
    /// Exact size on screen in pixels, once it is settled. Without it the page is only
    /// decoded, which is how its size becomes known.
    pub target: Option<(u32, u32)>,
    /// The rows of the target near the screen. Pages much taller than a screen are made in
    /// bands, and only these.
    pub rows: Option<(u32, u32)>,
    /// The whole picture as well, for zooming.
    pub full: bool,
    /// Enhance by this factor.
    pub factor: Option<u8>,
}

impl Want {
    fn exact(&self) -> Option<(u32, u32)> {
        self.target.filter(|&(w, h)| w > 0 && h > 0 && w <= WIDEST)
    }
}

/// Height of the bands of a tall page.
pub const BAND: u32 = 2048;
/// Pages with more pixels on screen than this are made in bands.
const WHOLE: u64 = 12_000_000;
/// Wider than this the GPU scales the whole picture instead.
const WIDEST: u32 = 8192;

/// Jump straight to the first band in sight, even at the end of a long strip.
fn bands((w, h): (u32, u32), rows: Option<(u32, u32)>) -> impl Iterator<Item = (u32, u32)> {
    let step = if u64::from(w) * u64::from(h) <= WHOLE && h <= 3 * BAND {
        h.max(1)
    } else {
        BAND
    };
    let (from, to) = rows.unwrap_or((0, h));
    (from / step * step..to.min(h))
        .step_by(step as usize)
        .map(move |start| (start, h.min(start.saturating_add(step))))
}
fn near(a: (u32, u32), b: (u32, u32)) -> bool {
    a.0.abs_diff(b.0) <= 1 && a.1.abs_diff(b.1) <= 1
}

/// Some rows of a page at the size they have on screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Band<T> {
    pub from: u32,
    pub to: u32,
    pub image: T,
}
/// A page made for one size: whole, or the bands made so far.
#[derive(Clone, Debug, PartialEq)]
pub struct Fitted<T> {
    pub size: (u32, u32),
    pub bands: Vec<Band<T>>,
}
impl<T> Fitted<T> {
    /// Nothing is missing between these rows.
    pub fn covers(&self, (from, to): (u32, u32)) -> bool {
        bands(self.size, Some((from, to))).all(|b| self.bands.iter().any(|have| have.from == b.0))
    }
}
/// What to draw for a page.
#[derive(Clone, Debug, PartialEq)]
pub enum Drawing<'a, T> {
    /// Made for this very size: one texel per pixel.
    Exact(&'a Fitted<T>),
    /// The whole picture, for the GPU to scale.
    Full(&'a T),
    /// Made for another size.
    Other(&'a Fitted<T>),
}
/// What there is to draw for one version of a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Layers<T> {
    pub fitted: Option<Fitted<T>>,
    pub full: Option<T>,
}
impl<T> Default for Layers<T> {
    fn default() -> Self {
        Self {
            fitted: None,
            full: None,
        }
    }
}
impl<T: Clone> Layers<T> {
    /// The best match for a size on screen, of which these rows are in sight.
    pub fn best(&self, target: (u32, u32), rows: (u32, u32)) -> Option<Drawing<'_, T>> {
        let exact = self.fitted.as_ref().filter(|f| near(f.size, target));
        if let Some(f) = exact.filter(|f| f.covers(rows)) {
            return Some(Drawing::Exact(f));
        }
        if let Some(full) = &self.full {
            return Some(Drawing::Full(full));
        }
        match (exact, &self.fitted) {
            (Some(f), _) if !f.bands.is_empty() => Some(Drawing::Exact(f)),
            (None, Some(f)) if !f.bands.is_empty() => Some(Drawing::Other(f)),
            _ => None,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.full.is_none() && self.fitted.as_ref().is_none_or(|f| f.bands.is_empty())
    }
    fn missing(&self, want: &Want) -> impl Iterator<Item = (u32, u32)> {
        want.exact().into_iter().flat_map(|size| {
            let have = self.fitted.as_ref().filter(|f| near(f.size, size));
            bands(have.map_or(size, |f| f.size), want.rows)
                .filter(move |b| !have.is_some_and(|f| f.bands.iter().any(|h| h.from == b.0)))
        })
    }
    fn complete(&self, want: &Want) -> bool {
        !self.needs_full(want) && self.missing(want).next().is_none()
    }
    fn needs_full(&self, want: &Want) -> bool {
        // Too large to be made exactly: the whole picture stands in.
        self.full.is_none() && (want.full || (want.target.is_some() && want.exact().is_none()))
    }
}

#[derive(Clone, Debug, Default)]
pub enum Enhanced {
    #[default]
    None,
    Working(f32),
    Ready(u8),
    Failed(Error),
}
/// Everything known about a page, as of now.
#[derive(Clone, Debug)]
pub struct View<T> {
    /// Size of the picture after trimming, once decoded.
    pub size: Option<(u32, u32)>,
    pub plain: Layers<T>,
    pub better: Layers<T>,
    pub enhanced: Enhanced,
    pub failed: Option<Error>,
    pub gray: bool,
    /// The usual colour along its edges, `0xRRGGBB`, once decoded.
    pub edge: Option<u32>,
}
impl<T> Default for View<T> {
    fn default() -> Self {
        Self {
            size: None,
            plain: Layers::default(),
            better: Layers::default(),
            enhanced: Enhanced::None,
            failed: None,
            gray: false,
            edge: None,
        }
    }
}

/// The task that makes one page. It lives until the page has everything the screen asked
/// for, also when the screen changes its mind meanwhile.
struct Job {
    ctl: Ctl,
    /// The step under way, when it can be left without losing the bytes or the decoding.
    step: CancellationToken,
    /// Plain bands have landed; further work can yield to newly visible rows.
    enhancing: bool,
}
struct Slot<T> {
    view: View<T>,
    /// During a crop change these may still be drawn, but never satisfy the new wish.
    previous: Option<Layers<T>>,
    /// The last complete enhancement while a new factor is being made.
    previous_better: Option<(Layers<T>, u8, u8)>,
    want: Want,
    job: Option<Job>,
    serial: u64,
    /// Was on screen at some point; otherwise it was fetched ahead.
    seen: bool,
}
/// Whether the margins are off, and the enhanced factor, 0 for the page as it came.
type PictureKey = (PageId, bool, u8);

/// One active strip can outgrow the cache. Hand its decoder output to the next
/// band during a scroll, never to a prefetch or another page.
struct Strip {
    page: PageId,
    trim: bool,
    picture: Picture,
    used: Instant,
}
const STRIP_IDLE: Duration = Duration::from_secs(2);

struct State<T> {
    slots: HashMap<PageId, Slot<T>>,
    strip: Option<Strip>,
    serial: u64,
    /// Moving average of the time from request to first texture.
    cost: Duration,
}
struct Inner<T> {
    exec: Exec,
    source: Arc<dyn PageBytes>,
    /// Comes and goes with the parts that are installed.
    enhance: RwLock<Option<Arc<dyn Enhance>>>,
    craft: Craft<T>,
    pictures: RamCache<PictureKey, Picture>,
    state: Mutex<State<T>>,
    /// Goes up with every change a screen could see.
    version: AtomicU64,
    wake: Box<dyn Fn() + Send + Sync>,
}

pub struct Engine<T: Clone + Send + Sync + 'static>(Arc<Inner<T>>);
impl<T: Clone + Send + Sync + 'static> Clone for Engine<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Clone + Send + Sync + 'static> Engine<T> {
    /// `memory` bounds the decoded pictures. `wake` is called, from any thread, when a
    /// page changed.
    pub fn new(
        exec: Exec,
        source: Arc<dyn PageBytes>,
        enhance: Option<Arc<dyn Enhance>>,
        craft: Craft<T>,
        memory: u64,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Inner {
            exec,
            source,
            enhance: RwLock::new(enhance),
            craft,
            pictures: RamCache::new(memory),
            state: Mutex::new(State {
                slots: HashMap::new(),
                strip: None,
                serial: 0,
                cost: Duration::from_millis(120),
            }),
            version: AtomicU64::new(0),
            wake: Box::new(wake),
        }))
    }
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn set_memory(&self, bytes: u64) {
        self.state().strip = None;
        self.0.pictures.set_budget(bytes);
    }
    /// Changes when any page does, so that a screen can tell at a glance.
    pub fn version(&self) -> u64 {
        self.0.version.load(Ordering::Acquire)
    }
    /// Whether pages can be enhanced at all.
    pub fn enhances(&self) -> bool {
        self.enhancer().is_some()
    }
    fn enhancer(&self) -> Option<Arc<dyn Enhance>> {
        self.0
            .enhance
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    pub fn set_enhancer(&self, enhance: Option<Arc<dyn Enhance>>) {
        *self
            .0
            .enhance
            .write()
            .unwrap_or_else(PoisonError::into_inner) = enhance;
    }
    /// Enhanced pages are made with other choices from now on: let go of the old ones.
    pub fn forget_better(&self) {
        let mut state = self.state();
        self.0.pictures.retain(|key, _| key.2 == 0);
        for slot in state.slots.values_mut() {
            slot.previous_better = None;
            slot.view.better = Layers::default();
            slot.view.enhanced = Enhanced::None;
            slot.want.factor = None;
            if let Some(job) = &slot.job {
                job.step.cancel();
            }
        }
    }
    /// The networks to choose from, for black and white pages or for colour ones.
    pub fn models(&self, gray: bool) -> Vec<Model> {
        self.enhancer().map_or_else(Vec::new, |e| e.models(gray))
    }
    /// Typical time a page needs, for planning ahead.
    pub fn cost(&self) -> Duration {
        self.state().cost
    }

    /// Replace the list of wishes. Pages missing from it are let go.
    pub fn want(&self, wants: &[Want]) {
        let mut start = Vec::new();
        let able = self.enhances();
        {
            let mut guard = self.state();
            let state = &mut *guard;
            let mut wasted = 0;
            let mut cancelled = 0;
            if let Some(strip) = &state.strip
                && !wants.iter().any(|w| {
                    w.page == strip.page && w.trim == strip.trim && w.priority == Priority::Visible
                })
            {
                state.strip = None;
            }
            state.slots.retain(|page, slot| {
                let keep = wants.iter().any(|w| w.page == *page);
                if !keep {
                    if let Some(job) = slot.job.take() {
                        job.ctl.cancel.cancel();
                        cancelled += u64::from(!slot.seen);
                    } else if !slot.seen {
                        wasted += 1;
                    }
                }
                keep
            });
            Counter::PrefetchWasted.add(wasted);
            Counter::PrefetchCancelled.add(cancelled);
            for &want in wants {
                let want = Want {
                    factor: want.factor.filter(|_| able),
                    ..want
                };
                let on_screen = want.priority == Priority::Visible;
                state.serial += 1;
                let serial = state.serial;
                let slot = state.slots.entry(want.page).or_insert_with(|| Slot {
                    view: View::default(),
                    previous: None,
                    previous_better: None,
                    want,
                    job: None,
                    serial,
                    seen: false,
                });
                if on_screen && !slot.seen {
                    slot.seen = true;
                    if slot.view.size.is_some() || slot.job.is_some() {
                        Counter::PrefetchUsed.add(1);
                    }
                }
                // A moving window can ask for more of the same pixels. Finish the
                // current bands, then pick up what is missing without redoing them.
                let changed = slot.want.trim != want.trim
                    || slot.want.factor != want.factor
                    || slot.want.target != want.target;
                if slot.want.trim != want.trim {
                    if !slot.view.plain.is_empty() {
                        slot.previous = Some(std::mem::take(&mut slot.view.plain));
                    }
                    slot.view.size = None;
                }
                if slot.want.factor != want.factor || slot.want.trim != want.trim {
                    let old = std::mem::take(&mut slot.view.better);
                    if want.factor.is_none() || slot.want.trim != want.trim {
                        slot.previous_better = None;
                    } else if let (Enhanced::Ready(actual), Some(key)) =
                        (&slot.view.enhanced, slot.want.factor)
                        && !old.is_empty()
                    {
                        slot.previous_better = Some((old, *actual, key));
                    }
                    slot.view.enhanced = Enhanced::None;
                }
                slot.want = want;
                // A short trip away and back can otherwise drop a band from under
                // the worker making its neighbours. It trims the set on completion.
                if changed || slot.job.is_none() {
                    slot.forget();
                }
                match &slot.job {
                    Some(job) => {
                        job.ctl.urgency.raise(want.priority);
                        if changed || job.enhancing && !slot.view.plain.complete(&want) {
                            job.step.cancel();
                        }
                    }
                    None if slot.complete() => {}
                    None => {
                        let ctl = Ctl::new(want.priority);
                        slot.job = Some(Job {
                            ctl: ctl.clone(),
                            step: CancellationToken::new(),
                            enhancing: false,
                        });
                        slot.serial = serial;
                        start.push((want.page, ctl, serial));
                    }
                }
            }
            Gauge::RamBytes.set(self.0.pictures.stats().bytes as i64);
        }
        for (page, ctl, serial) in start {
            let engine = self.clone();
            self.0
                .exec
                .spawn(async move { engine.make(page, ctl, serial).await });
        }
        self.0.exec.cpu_pool().nudge();
        self.0.exec.disk_pool().nudge();
    }

    /// What there is of a page right now.
    pub fn view(&self, page: PageId) -> Option<View<T>> {
        let state = self.state();
        let slot = state.slots.get(&page)?;
        let mut view = slot.view.clone();
        if let Some(previous) = &slot.previous {
            view.plain = previous.clone();
        }
        if let Some((layers, actual, _)) = &slot.previous_better {
            view.better = layers.clone();
            view.enhanced = Enhanced::Ready(*actual);
        }
        Some(view)
    }
    /// The recipe key of the enhancement being shown, even if the network made
    /// a smaller image than requested.
    pub fn enhancement_key(&self, page: PageId) -> Option<u8> {
        let state = self.state();
        let slot = state.slots.get(&page)?;
        if let Some((_, _, key)) = slot.previous_better {
            return Some(key);
        }
        slot.want
            .factor
            .filter(|_| matches!(slot.view.enhanced, Enhanced::Ready(_)))
    }
    /// Can the reader land here without showing a hole? Without a target any
    /// texture is enough, for instance when deciding which neighbours to keep.
    pub fn ready(
        &self,
        page: PageId,
        target: Option<(u32, u32)>,
        rows: Option<(u32, u32)>,
    ) -> bool {
        let state = self.state();
        let Some(slot) = state.slots.get(&page) else {
            return false;
        };
        let view = &slot.view;
        if view.failed.is_some() {
            return true;
        }
        if view.size.is_none() {
            return false;
        }
        if view.plain.full.is_some() {
            return true;
        }
        view.plain
            .fitted
            .as_ref()
            .is_some_and(|f| match (target, rows) {
                (Some(size), Some(rows)) if near(f.size, size) => f.covers(rows),
                (Some(_), _) => f.covers((0, f.size.1)),
                _ => !f.bands.is_empty(),
            })
    }
    /// Read layout metadata without cloning the page's texture handles and band lists.
    pub fn size(&self, page: PageId) -> Option<(u32, u32)> {
        self.state().slots.get(&page)?.view.size
    }
    /// The window can return on either side of an interrupted request finishing.
    /// Leave completed pages and real errors alone. An old load still in flight
    /// checks its step after getting the bytes, so it cannot miss this restart.
    #[cfg(any(target_os = "android", test))]
    pub fn resume_loading(&self) {
        let mut retry = Vec::new();
        for (&page, slot) in &self.state().slots {
            if slot.complete() {
                continue;
            }
            if let Some(job) = &slot.job {
                if slot.view.size.is_none() {
                    job.step.cancel();
                }
            } else {
                retry.push(page);
            }
        }
        for page in retry {
            self.retry(page);
        }
    }

    /// Only a temporary resource shortage can be cured by a system event.
    pub fn resume_enhancements(&self, memory: bool) {
        let key = if memory {
            "error-gpu-memory"
        } else {
            "error-gpu-hot"
        };
        let mut pages = Vec::new();
        for (&page, slot) in &self.state().slots {
            if matches!(&slot.view.enhanced, Enhanced::Failed(e)
                if e.kind() == ErrorKind::Busy && e.message_key() == key)
            {
                pages.push(page);
            }
        }
        for page in pages {
            self.retry(page);
        }
    }

    /// Try a failed page again.
    pub fn retry(&self, page: PageId) {
        let (ctl, serial) = {
            let mut state = self.state();
            let Some(slot) = state.slots.get_mut(&page) else {
                return;
            };
            let failed = slot.view.failed.take().is_some();
            let failed_better = matches!(slot.view.enhanced, Enhanced::Failed(_));
            if failed_better {
                slot.view.enhanced = Enhanced::None;
            }
            if let Some(job) = &slot.job {
                // Publication wakes the window before make retires this step.
                if failed || failed_better {
                    job.step.cancel();
                }
                return;
            }
            let ctl = Ctl::new(slot.want.priority);
            slot.job = Some(Job {
                ctl: ctl.clone(),
                step: CancellationToken::new(),
                enhancing: false,
            });
            (ctl, slot.serial)
        };
        let engine = self.clone();
        self.0
            .exec
            .spawn(async move { engine.make(page, ctl, serial).await });
    }
    /// The decoded picture, for saving, copying or reading its text.
    pub async fn picture(&self, page: PageId, trim: bool, ctl: &Ctl) -> Result<Picture> {
        self.load(page, trim, ctl).await
    }
    /// The enhanced picture, if it is still in memory.
    pub fn enhanced_picture(&self, page: PageId, trim: bool, factor: u8) -> Option<Picture> {
        self.0.pictures.peek(&(page, trim, factor))
    }
    /// A page at a size of its own, whatever the screen shows of it. For the lens.
    pub async fn enlarged(
        &self,
        page: PageId,
        trim: bool,
        factor: Option<u8>,
        size: (u32, u32),
        ctl: &Ctl,
    ) -> Result<T> {
        // When the enhanced source has already left RAM the lens can still
        // scale its texture. A plain resample would replace the wrong version.
        let picture = match factor {
            Some(f) => self
                .enhanced_picture(page, trim, f)
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "enhanced source left memory"))?,
            None => self.load(page, trim, ctl).await?,
        };
        let inner = self.0.clone();
        self.0
            .exec
            .cpu(ctl, move || {
                let large = (inner.craft.resample)(&picture, size.0, size.1, 0..size.1)?;
                (inner.craft.finish)(&large)
            })
            .await
    }
    /// A page as one network would make it, at the size of the screen. For comparing.
    pub async fn rendition(
        &self,
        page: PageId,
        trim: bool,
        model: &str,
        size: (u32, u32),
        ctl: &Ctl,
    ) -> Result<T> {
        let enhance = self
            .enhancer()
            .ok_or_else(|| Error::new(ErrorKind::Unsupported, "nothing to enhance with"))?;
        let plain = self.load(page, trim, ctl).await?;
        let factor = if size.0 > plain.width() * 2 { 4 } else { 2 };
        let better = enhance.enhance_with(model, &plain, factor, ctl).await?;
        let inner = self.0.clone();
        self.0
            .exec
            .cpu(ctl, move || {
                let small = (inner.craft.resample)(&better, size.0, size.1, 0..size.1)?;
                (inner.craft.finish)(&small)
            })
            .await
    }
    /// Forget everything, for instance when the reader closes.
    pub fn clear(&self) {
        self.want(&[]);
        self.0.pictures.clear();
    }
    pub fn memory(&self) -> sumiya_cache::RamStats {
        self.0.pictures.stats()
    }

    fn publish(&self, page: PageId, serial: u64, change: impl FnOnce(&mut Slot<T>)) -> bool {
        let mut state = self.state();
        let Some(slot) = state.slots.get_mut(&page).filter(|s| s.serial == serial) else {
            return false;
        };
        // A wish can change while a GPU submission or a resample is finishing.
        // Check under the same lock as want/forget_better, not before acquiring it.
        if slot.job.as_ref().is_none_or(|job| job.step.is_cancelled()) {
            return false;
        }
        change(slot);
        if slot.previous.is_some() && (!slot.view.plain.is_empty() || slot.view.failed.is_some()) {
            slot.previous = None;
        }
        drop(state);
        self.0.version.fetch_add(1, Ordering::AcqRel);
        (self.0.wake)();
        true
    }

    async fn make(&self, page: PageId, ctl: Ctl, serial: u64) {
        loop {
            // The wish as it is now, and a token that goes off when it changes.
            let (want, step) = {
                let mut state = self.state();
                let Some(slot) = state.slots.get_mut(&page).filter(|s| s.serial == serial) else {
                    return;
                };
                let Some(job) = &mut slot.job else { return };
                job.step = ctl.cancel.child_token();
                job.enhancing = false;
                (slot.want, job.step.clone())
            };
            let result = self
                .steps(want, &ctl, &ctl.clone().cancel_with(step), serial)
                .await;
            let mut state = self.state();
            let Some(slot) = state.slots.get_mut(&page).filter(|s| s.serial == serial) else {
                return;
            };
            // A → B → A still cancelled the first A. Comparing only the wishes leaves
            // the page without a job, and no further change to restart it.
            if !ctl.cancel.is_cancelled()
                && slot.job.as_ref().is_some_and(|job| job.step.is_cancelled())
            {
                continue;
            }
            if result.is_ok() {
                // A whole image can stand in for a new fit until the last band arrives.
                slot.forget();
                if (want.rows != slot.want.rows || want.full != slot.want.full) && !slot.complete()
                {
                    continue;
                }
            }
            slot.job = None;
            match result {
                Ok(()) => {
                    if want.priority != Priority::Visible {
                        Counter::PrefetchDone.add(1);
                    }
                }
                Err(e) if e.is_cancelled() => {}
                Err(e) => {
                    tracing::warn!(?page, "page failed: {e:#}");
                    slot.previous = None;
                    slot.view.failed = Some(e);
                }
            }
            drop(state);
            self.0.version.fetch_add(1, Ordering::AcqRel);
            (self.0.wake)();
            return;
        }
    }

    /// `ctl` stops when the page is no longer wanted, `step` also when the wish changes.
    async fn steps(&self, want: Want, ctl: &Ctl, step: &Ctl, serial: u64) -> Result<()> {
        let start = Instant::now();
        let page = want.page;
        let plain = self.load(page, want.trim, ctl).await?;
        if want.priority == Priority::Visible
            && want.exact().map_or(plain.height() > 3 * BAND, |size| {
                bands(size, None).nth(1).is_some()
            })
            && (1..plain.bytes()).contains(&self.memory().budget)
        {
            self.hold_strip(want, &plain, serial);
        }
        step.check()?;
        let (size, gray, edge) = (
            plain.size(),
            plain.is_gray(),
            crate::palette::edge_color(&plain),
        );
        self.publish(page, serial, |slot| {
            slot.view.size = Some(size);
            slot.view.gray = gray;
            slot.view.edge = Some(edge);
            slot.view.failed = None;
        });
        self.textures(&plain, want, step, serial, false).await?;
        {
            let mut state = self.state();
            // Pages from memory would make every page look free.
            let took = start.elapsed();
            if took > Duration::from_millis(4) {
                state.cost = state.cost.mul_f32(0.8) + took.mul_f32(0.2);
            }
            Metric::PageReady.record(took);
        }
        let (Some(factor), Some(enhance)) = (want.factor, self.enhancer()) else {
            return Ok(());
        };
        {
            // The wish may already have moved during the last plain resample.
            // Check and hand off under the same lock as want().
            let mut state = self.state();
            let Some(slot) = state.slots.get_mut(&page).filter(|s| s.serial == serial) else {
                return Err(Error::cancelled());
            };
            step.check()?;
            if !slot.view.plain.complete(&slot.want) {
                return Ok(());
            }
            if let Some(job) = &mut slot.job {
                job.enhancing = true;
            }
        }
        let key = (page, want.trim, factor);
        let better = match self.0.pictures.get(&key) {
            Some(picture) => picture,
            None => {
                let report = self.state().slots.get(&page).is_some_and(|slot| {
                    slot.view.better.is_empty() && slot.previous_better.is_none()
                });
                let progress = |done: f32| {
                    if report {
                        self.publish(page, serial, |slot| {
                            slot.view.enhanced = Enhanced::Working(done)
                        });
                    }
                };
                progress(0.);
                let rows = want.target.zip(want.rows).map(|((_, h), (from, to))| {
                    (from as f32 / h.max(1) as f32, to as f32 / h.max(1) as f32)
                });
                let result = tokio::select! {
                    biased;
                    () = step.cancel.cancelled() => return Err(Error::cancelled()),
                    result = enhance.enhance(page, &plain, factor, rows, &progress, step) => result,
                };
                match result {
                    Ok(picture) => {
                        // Serialize cache publication with recipe invalidation. An old
                        // network may return success after its token was cancelled.
                        let state = self.state();
                        step.check()?;
                        self.0
                            .pictures
                            .insert(key, picture.clone(), picture.bytes());
                        drop(state);
                        picture
                    }
                    Err(e) if e.is_cancelled() => return Err(e),
                    Err(e) => {
                        // The page itself is fine: only its better version is missing.
                        tracing::warn!(?page, "enhancing failed: {e:#}");
                        self.publish(page, serial, |slot| {
                            slot.previous_better = None;
                            slot.view.enhanced = Enhanced::Failed(e)
                        });
                        return Ok(());
                    }
                }
            }
        };
        self.textures(&better, want, step, serial, true).await?;
        let actual = (better.width() / plain.width()) as u8;
        self.publish(page, serial, |slot| {
            slot.previous_better = None;
            slot.view.enhanced = Enhanced::Ready(actual)
        });
        Ok(())
    }

    fn hold_strip(&self, want: Want, picture: &Picture, serial: u64) {
        let mut state = self.state();
        if !state.slots.get(&want.page).is_some_and(|slot| {
            slot.serial == serial
                && slot.want.trim == want.trim
                && slot.want.priority == Priority::Visible
        }) {
            return;
        }
        let start = state.strip.is_none();
        state.strip = Some(Strip {
            page: want.page,
            trim: want.trim,
            picture: picture.clone(),
            used: Instant::now(),
        });
        if start {
            let weak = Arc::downgrade(&self.0);
            self.0.exec.spawn(async move {
                let mut left = STRIP_IDLE;
                loop {
                    tokio::time::sleep(left).await;
                    let Some(engine) = weak.upgrade().map(Engine) else {
                        break;
                    };
                    let mut state = engine.state();
                    let Some(strip) = &state.strip else { break };
                    left = STRIP_IDLE.saturating_sub(strip.used.elapsed());
                    if left.is_zero() {
                        state.strip = None;
                        break;
                    }
                }
            });
        }
    }

    /// The decoded picture of a page, from memory if it is there.
    async fn load(&self, page: PageId, trim: bool, ctl: &Ctl) -> Result<Picture> {
        if let Some(hit) = self.0.pictures.get(&(page, trim, 0)) {
            return Ok(hit);
        }
        if let Some(strip) = &self.state().strip
            && strip.page == page
            && strip.trim == trim
        {
            return Ok(strip.picture.clone());
        }
        let whole = if trim {
            self.0.pictures.peek(&(page, false, 0))
        } else {
            None
        };
        let bytes = match whole {
            Some(_) => Bytes::new(),
            None => self.0.source.bytes(page, ctl).await?,
        };
        let inner = self.0.clone();
        let picture = self
            .0
            .exec
            .cpu(ctl, move || {
                let picture = match whole {
                    Some(picture) => picture,
                    None => (inner.craft.decode)(&bytes)?,
                };
                if trim {
                    (inner.craft.trim)(&picture)
                } else {
                    Ok(picture)
                }
            })
            .await?;
        self.0
            .pictures
            .insert((page, trim, 0), picture.clone(), picture.bytes());
        Ok(picture)
    }

    /// Make the textures a wish asks for out of one version of the page.
    async fn textures(
        &self,
        picture: &Picture,
        want: Want,
        ctl: &Ctl,
        serial: u64,
        better: bool,
    ) -> Result<()> {
        let (missing, full, size, mut original) = {
            let state = self.state();
            let Some(slot) = state.slots.get(&want.page).filter(|s| s.serial == serial) else {
                return Err(Error::cancelled());
            };
            let layers = if better {
                &slot.view.better
            } else {
                &slot.view.plain
            };
            let missing: Vec<_> = layers.missing(&want).collect();
            let full = layers.needs_full(&want);
            // One pixel more or less does not deserve another picture.
            let kept = layers
                .fitted
                .as_ref()
                .map(|f| f.size)
                .filter(|s| want.target.is_some_and(|t| near(*s, t)));
            let size = kept.or(want.target);
            // At native size the fitted and zoom layers can share one texture.
            let original = if full {
                layers
                    .fitted
                    .as_ref()
                    .filter(|f| f.size == picture.size())
                    .and_then(|f| f.bands.first())
                    .filter(|b| b.from == 0 && b.to == picture.height())
                    .map(|b| b.image.clone())
            } else if size == Some(picture.size()) && missing.as_slice() == [(0, picture.height())]
            {
                layers.full.clone()
            } else {
                None
            };
            (missing, full, size, original)
        };
        // Bands of a new size replace those of the old one all together: a page half
        // changed would show a hole.
        let mut waiting = Vec::new();
        let mut left = missing.len();
        for (from, to) in missing {
            let Some(size) = size else { break };
            let native = size == picture.size() && (from, to) == (0, picture.height());
            let image = if native && let Some(image) = original.take() {
                image
            } else {
                let (inner, source) = (self.0.clone(), picture.clone());
                self.0
                    .exec
                    .cpu(ctl, move || {
                        if native {
                            return (inner.craft.finish)(&source);
                        }
                        let small = (inner.craft.resample)(&source, size.0, size.1, from..to)?;
                        (inner.craft.finish)(&small)
                    })
                    .await?
            };
            if full && native {
                original = Some(image.clone());
            }
            left -= 1;
            waiting.push(Band { from, to, image });
            self.publish(want.page, serial, |slot| {
                let layers = if better {
                    &mut slot.view.better
                } else {
                    &mut slot.view.plain
                };
                match &mut layers.fitted {
                    Some(fitted) if fitted.size == size => {
                        fitted.bands.append(&mut waiting);
                        fitted.bands.sort_by_key(|b| b.from);
                    }
                    Some(old) if left > 0 && !old.bands.is_empty() => {}
                    other => {
                        *other = Some(Fitted {
                            size,
                            bands: std::mem::take(&mut waiting),
                        })
                    }
                }
            });
        }
        if full {
            let image = if let Some(image) = original {
                image
            } else {
                let (inner, source) = (self.0.clone(), picture.clone());
                self.0
                    .exec
                    .cpu(ctl, move || (inner.craft.finish)(&source))
                    .await?
            };
            self.publish(want.page, serial, |slot| {
                let layers = if better {
                    &mut slot.view.better
                } else {
                    &mut slot.view.plain
                };
                layers.full = Some(image);
            });
        }
        Ok(())
    }
}

impl<T: Clone> Slot<T> {
    /// Nothing left to do for the present wish.
    fn complete(&self) -> bool {
        self.view.failed.is_some()
            || (self.view.size.is_some()
                && self.view.plain.complete(&self.want)
                && (self.want.factor.is_none()
                    || match self.view.enhanced {
                        Enhanced::Failed(_) => true,
                        Enhanced::Ready(_) => self.view.better.complete(&self.want),
                        _ => false,
                    }))
    }
    /// Let go of what the wish no longer needs: bands far from the screen, and the whole
    /// picture once the zoom is over and the exact one is there.
    fn forget(&mut self) {
        let want = self.want;
        for layers in [&mut self.view.plain, &mut self.view.better] {
            if let Some(fitted) = &mut layers.fitted
                && want.target.is_some_and(|t| near(fitted.size, t))
                && let Some((from, to)) = want.rows
            {
                fitted.bands.retain(|b| {
                    b.from < to.saturating_add(BAND) && b.to.saturating_add(BAND) > from
                });
            }
            if !want.full
                && layers.full.is_some()
                && want.exact().is_some()
                && layers.missing(&want).next().is_none()
            {
                layers.full = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use sumiya_core::ChapterId;
    use sumiya_exec::ExecConfig;

    struct Disk {
        reads: AtomicUsize,
        slow: Duration,
    }
    #[async_trait]
    impl PageBytes for Disk {
        async fn bytes(&self, page: PageId, ctl: &Ctl) -> Result<Bytes> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            tokio::select! {
                () = tokio::time::sleep(self.slow) => {}
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            }
            sumiya_core::ensure!(page.index != 99, NotFound, "no such page");
            Ok(Bytes::from(vec![page.index as u8]))
        }
    }
    struct Double;
    #[async_trait]
    impl Enhance for Double {
        async fn enhance(
            &self,
            page: PageId,
            p: &Picture,
            factor: u8,
            _rows: Option<(f32, f32)>,
            partial: &(dyn Fn(f32) + Send + Sync),
            _: &Ctl,
        ) -> Result<Picture> {
            partial(0.5);
            sumiya_core::ensure!(page.index != 7, Gpu, "no memory");
            Picture::solid(
                p.width() * u32::from(factor),
                p.height() * u32::from(factor),
                [9, 9, 9, 255],
            )
        }
    }
    fn engine(slow: u64) -> (Engine<(u32, u32)>, Arc<Disk>, Exec) {
        let disk = Arc::new(Disk {
            reads: AtomicUsize::new(0),
            slow: Duration::from_millis(slow),
        });
        let (engine, exec) = with_source(disk.clone());
        (engine, disk, exec)
    }
    fn with_source(source: Arc<dyn PageBytes>) -> (Engine<(u32, u32)>, Exec) {
        with_size(source, (100, 200))
    }
    fn with_size(source: Arc<dyn PageBytes>, size: (u32, u32)) -> (Engine<(u32, u32)>, Exec) {
        let exec = Exec::new(ExecConfig {
            async_threads: 2,
            cpu_threads: 2,
            disk_threads: 1,
        })
        .unwrap();
        let craft = Craft {
            decode: Box::new(move |b: &[u8]| {
                Picture::solid(size.0, size.1, [b[0], b[0], b[0], 255])
            }),
            trim: Box::new(|p: &Picture| p.crop(10, 10, 80, 180)),
            resample: Box::new(|_: &Picture, w, _, rows| {
                Picture::solid(w, rows.end - rows.start, [1, 1, 1, 255])
            }),
            finish: Box::new(|p: &Picture| Ok(p.size())),
        };
        let engine = Engine::new(
            exec.clone(),
            source,
            Some(Arc::new(Double)),
            craft,
            10 << 20,
            || {},
        );
        (engine, exec)
    }
    fn want(index: u32, priority: Priority) -> Want {
        Want {
            page: PageId::new(ChapterId(1), index),
            priority,
            trim: false,
            target: Some((50, 100)),
            rows: None,
            full: false,
            factor: None,
        }
    }
    /// The size of the texture that would be drawn.
    fn drawn(layers: &Layers<(u32, u32)>, target: (u32, u32)) -> Option<(u32, u32)> {
        layers.best(target, (0, target.1)).map(|d| match d {
            Drawing::Exact(f) | Drawing::Other(f) => f.bands[0].image,
            Drawing::Full(size) => *size,
        })
    }
    fn settle(engine: &Engine<(u32, u32)>, wants: &[Want]) {
        let limit = Instant::now() + Duration::from_secs(5);
        while engine.state().slots.values().any(|s| s.job.is_some()) {
            assert!(Instant::now() < limit, "the engine is stuck");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(engine.state().slots.len(), wants.len());
    }

    #[test]
    fn pages_arrive_and_are_reused() {
        let (engine, disk, exec) = engine(1);
        let mut wants = vec![want(0, Priority::Visible), want(1, Priority::Prefetch)];
        engine.want(&wants);
        settle(&engine, &wants);
        let view = engine.view(wants[0].page).unwrap();
        assert_eq!(view.size, Some((100, 200)));
        assert_eq!(drawn(&view.plain, (50, 100)), Some((50, 100)));
        assert!(view.plain.full.is_none());
        // Zoom: the same picture, another size, no second read.
        wants[0].target = Some((75, 150));
        wants[0].full = true;
        engine.want(&wants);
        settle(&engine, &wants);
        let view = engine.view(wants[0].page).unwrap();
        assert_eq!(drawn(&view.plain, (75, 150)), Some((75, 150)));
        assert_eq!(drawn(&view.plain, (300, 600)), Some((100, 200)));
        // Margins off, then a better version.
        wants[0].trim = true;
        wants[0].factor = Some(2);
        engine.want(&wants);
        settle(&engine, &wants);
        let view = engine.view(wants[0].page).unwrap();
        assert_eq!(view.size, Some((80, 180)));
        assert!(matches!(view.enhanced, Enhanced::Ready(2)));
        assert_eq!(view.better.full, Some((160, 360)));
        assert_eq!(view.plain.full, Some((80, 180)));
        // The margins came off the picture that was already here.
        assert_eq!(disk.reads.load(Ordering::SeqCst), 2);
        // Without the zoom the whole picture goes away again.
        wants[0].full = false;
        engine.want(&wants);
        settle(&engine, &wants);
        assert!(engine.view(wants[0].page).unwrap().plain.full.is_none());
        exec.shutdown(Duration::from_secs(1));
    }

    #[test]
    fn returning_restarts_an_interrupted_page_even_if_the_wish_is_identical() {
        #[derive(Default)]
        struct Interrupted {
            reads: AtomicUsize,
            started: tokio::sync::Notify,
            release: tokio::sync::Notify,
        }
        #[async_trait]
        impl PageBytes for Interrupted {
            async fn bytes(&self, _: PageId, _: &Ctl) -> Result<Bytes> {
                if self.reads.fetch_add(1, Ordering::SeqCst) == 0 {
                    self.started.notify_one();
                    self.release.notified().await;
                    return Err(Error::cancelled());
                }
                Ok(Bytes::from(vec![1]))
            }
        }
        for late in [false, true] {
            let source = Arc::new(Interrupted::default());
            let (engine, exec) = with_source(source.clone());
            let wants = [want(0, Priority::Visible)];
            engine.want(&wants);
            exec.block_on(async {
                tokio::time::timeout(Duration::from_secs(5), source.started.notified())
                    .await
                    .unwrap();
            });
            if late {
                engine.resume_loading();
                source.release.notify_one();
            } else {
                source.release.notify_one();
                settle(&engine, &wants);
                engine.resume_loading();
            }
            settle(&engine, &wants);
            let page = engine.view(wants[0].page).unwrap();
            assert!(page.failed.is_none());
            assert_eq!(drawn(&page.plain, (50, 100)), Some((50, 100)));
            assert_eq!(source.reads.load(Ordering::SeqCst), 2);
            exec.shutdown(Duration::from_secs(1));
        }
    }

    #[test]
    fn a_strip_larger_than_the_cache_is_not_decoded_for_each_band() {
        let disk = Arc::new(Disk {
            reads: AtomicUsize::new(0),
            slow: Duration::ZERO,
        });
        let size = (64, BAND * 8);
        let (engine, exec) = with_size(disk.clone(), size);
        engine.set_memory(1 << 20);
        for n in 0..8 {
            let wants = [Want {
                target: Some(size),
                rows: Some((n * BAND, (n + 1) * BAND)),
                ..want(0, Priority::Visible)
            }];
            engine.want(&wants);
            settle(&engine, &wants);
            assert!(
                engine
                    .view(wants[0].page)
                    .unwrap()
                    .plain
                    .fitted
                    .unwrap()
                    .covers(wants[0].rows.unwrap())
            );
        }
        assert_eq!(disk.reads.load(Ordering::SeqCst), 1);
        assert!(engine.memory().bytes <= engine.memory().budget);
        engine.want(&[]);
        assert!(engine.state().strip.is_none());
        exec.shutdown(Duration::from_secs(1));
    }

    #[test]
    fn zoom_shares_the_native_texture_and_releases_it_after_a_new_fit() {
        let (mut engine, _, exec) = engine(0);
        let uploads = Arc::new(AtomicUsize::new(0));
        let count = uploads.clone();
        Arc::get_mut(&mut engine.0).unwrap().craft.finish = Box::new(move |p| {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(p.size())
        });
        let mut page = Want {
            target: Some((100, 200)),
            ..want(0, Priority::Visible)
        };
        engine.want(&[page]);
        settle(&engine, &[page]);
        page.full = true;
        engine.want(&[page]);
        settle(&engine, &[page]);
        assert_eq!(uploads.load(Ordering::Relaxed), 1);
        assert!(engine.view(page.page).unwrap().plain.full.is_some());
        page.full = false;
        page.target = Some((320, 640));
        engine.want(&[page]);
        settle(&engine, &[page]);
        let layers = engine.view(page.page).unwrap().plain;
        assert!(layers.full.is_none());
        assert_eq!(drawn(&layers, (320, 640)), Some((320, 640)));
        engine.clear();
        assert_eq!(engine.memory().bytes, 0);
        exec.shutdown(Duration::from_secs(1));
    }

    #[test]
    fn turning_onto_a_prefetch_finishes_the_same_band_only_once() {
        let (mut engine, disk, exec) = engine(0);
        let built = Arc::new(AtomicUsize::new(0));
        let (started, wait) = std::sync::mpsc::channel();
        let resume = Arc::new(std::sync::Barrier::new(2));
        let (count, gate) = (built.clone(), resume.clone());
        Arc::get_mut(&mut engine.0).unwrap().craft.resample = Box::new(move |_, w, _, rows| {
            if count.fetch_add(1, Ordering::Relaxed) < 2 {
                started.send(()).unwrap();
                gate.wait();
            }
            Picture::solid(w, rows.end - rows.start, [8, 8, 8, 255])
        });
        let mut page = Want {
            target: Some((100, 8000)),
            rows: Some((0, 1700)),
            ..want(0, Priority::Adjacent)
        };
        engine.want(&[page]);
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        page.priority = Priority::Visible;
        page.rows = Some((0, 3100));
        engine.want(&[page]);
        resume.wait();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        // While the second band is in flight, drag to the end and back.
        engine.want(&[Want {
            rows: Some((6600, 8000)),
            ..page
        }]);
        engine.want(&[page]);
        resume.wait();
        settle(&engine, &[page]);
        assert!(engine.ready(page.page, page.target, page.rows));
        assert_eq!(built.load(Ordering::Relaxed), 2);
        assert_eq!(disk.reads.load(Ordering::Relaxed), 1);
        exec.shutdown(Duration::from_secs(1));
    }

    #[test]
    fn tall_pages_come_in_bands() {
        assert!(bands((800, 6000), Some((2100, 2300))).eq([(0, 6000)]));
        assert!(
            bands((800, u32::MAX), Some((u32::MAX - 1, u32::MAX)))
                .eq([(u32::MAX - 2047, u32::MAX)])
        );
        let cut: Vec<_> = bands((1000, 15_555), None).collect();
        assert_eq!(
            (cut.len(), cut[0], cut[7]),
            (8, (0, 2048), (14_336, 15_555))
        );
        let (engine, disk, exec) = engine(1);
        let tall = |rows| {
            [Want {
                target: Some((1000, 15_555)),
                rows: Some(rows),
                ..want(0, Priority::Visible)
            }]
        };
        engine.want(&tall((0, 2000)));
        settle(&engine, &tall((0, 2000)));
        let view = engine.view(want(0, Priority::Visible).page).unwrap();
        let fitted = view.plain.fitted.unwrap();
        assert_eq!(fitted.bands.iter().map(|b| b.from).collect::<Vec<_>>(), [0]);
        assert!(fitted.covers((10, 2000)) && !fitted.covers((10, 2100)));
        let page = want(0, Priority::Visible).page;
        assert!(engine.ready(page, Some(fitted.size), Some((0, 1000))));
        assert!(!engine.ready(page, Some(fitted.size), Some((14_000, 15_555))));
        engine.want(&tall((2000, 6200)));
        settle(&engine, &tall((2000, 6200)));
        let froms = |e: &Engine<(u32, u32)>| -> Vec<u32> {
            let fitted = e
                .view(want(0, Priority::Visible).page)
                .unwrap()
                .plain
                .fitted
                .unwrap();
            fitted.bands.iter().map(|b| b.from).collect()
        };
        assert_eq!(froms(&engine), [0, 2048, 4096, 6144]);
        // Far away the first ones are let go, and nothing is read twice.
        engine.want(&tall((12_000, 14_000)));
        settle(&engine, &tall((12_000, 14_000)));
        assert_eq!(froms(&engine), [10_240, 12_288]);
        assert_eq!(disk.reads.load(Ordering::SeqCst), 1);
        exec.shutdown(Duration::from_secs(1));
    }

    #[test]
    fn a_change_of_mind_does_not_start_over() {
        let (engine, disk, exec) = engine(30);
        for step in 0..10 {
            engine.want(&[Want {
                target: Some((50 + step, 100)),
                ..want(0, Priority::Visible)
            }]);
            std::thread::sleep(Duration::from_millis(2));
        }
        let last = [Want {
            target: Some((90, 180)),
            ..want(0, Priority::Visible)
        }];
        engine.want(&last);
        settle(&engine, &last);
        assert_eq!(disk.reads.load(Ordering::SeqCst), 1);
        let view = engine.view(last[0].page).unwrap();
        assert_eq!(view.plain.fitted.unwrap().size, (90, 180));
        // Only its size: nothing is made for the screen.
        let blind = [Want {
            target: None,
            ..want(3, Priority::Prefetch)
        }];
        let version = engine.version();
        engine.want(&blind);
        settle(&engine, &blind);
        let view = engine.view(blind[0].page).unwrap();
        assert!(view.size.is_some() && view.edge.is_some() && view.plain.is_empty());
        assert!(engine.version() > version);
        exec.shutdown(Duration::from_secs(1));
    }

    #[derive(Default)]
    struct Delayed {
        running: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }
    #[async_trait]
    impl Enhance for Delayed {
        async fn enhance(
            &self,
            _: PageId,
            _: &Picture,
            _: u8,
            _: Option<(f32, f32)>,
            progress: &(dyn Fn(f32) + Send + Sync),
            _: &Ctl,
        ) -> Result<Picture> {
            progress(0.5);
            self.running.notify_one();
            self.release.notified().await;
            // The GPU already had the submission when the network changed.
            Picture::solid(200, 400, [1, 1, 1, 255])
        }
    }
    #[test]
    fn the_visible_plain_bands_do_not_wait_for_enhancement() {
        let (engine, disk, exec) = engine(0);
        let delayed = Arc::new(Delayed::default());
        engine.set_enhancer(Some(delayed.clone()));
        let mut page = Want {
            factor: Some(2),
            target: Some((40, 5 * BAND)),
            rows: Some((0, BAND)),
            ..want(0, Priority::Visible)
        };
        let running = || {
            exec.block_on(async {
                tokio::time::timeout(Duration::from_secs(2), delayed.running.notified())
                    .await
                    .is_ok()
            })
        };
        engine.want(&[page]);
        assert!(running());
        page.rows = Some((BAND, 3 * BAND));
        engine.want(&[page]);
        let resumed = running();
        let visible = engine.ready(page.page, page.target, page.rows);
        delayed.release.notify_one();
        settle(&engine, &[page]);
        assert!(
            visible && resumed,
            "the current bands were missing while the network worked"
        );
        assert_eq!(disk.reads.load(Ordering::Relaxed), 1);
        exec.shutdown(Duration::from_secs(1));
    }

    #[test]
    fn the_enhanced_page_stays_visible_during_new_bands_and_a_factor_change() {
        let (engine, _, exec) = engine(0);
        engine.set_memory(100_000);
        let mut wish = Want {
            factor: Some(2),
            target: Some((40, 4 * BAND)),
            rows: Some((0, BAND)),
            ..want(0, Priority::Visible)
        };
        engine.want(&[wish]);
        settle(&engine, &[wish]);
        let delayed = Arc::new(Delayed::default());
        engine.set_enhancer(Some(delayed.clone()));
        for factor in [2, 4] {
            wish.rows = Some((0, 2 * BAND));
            wish.factor = Some(factor);
            engine.want(&[wish]);
            exec.block_on(async {
                tokio::time::timeout(Duration::from_secs(5), delayed.running.notified())
                    .await
                    .unwrap();
            });
            let view = engine.view(wish.page).unwrap();
            assert!(matches!(view.enhanced, Enhanced::Ready(2)));
            assert!(view.better.fitted.unwrap().covers((0, BAND)));
            delayed.release.notify_one();
            settle(&engine, &[wish]);
        }
        exec.shutdown(Duration::from_secs(1));
    }

    #[test]
    fn the_bar_reports_the_scale_actually_made_and_the_lens_uses_the_same_picture() {
        let (engine, _, exec) = engine(0);
        let limited = Arc::new(Delayed::default());
        limited.release.notify_one();
        engine.set_enhancer(Some(limited));
        let wish = Want {
            factor: Some(4),
            ..want(0, Priority::Visible)
        };
        engine.want(&[wish]);
        settle(&engine, &[wish]);
        assert!(matches!(
            engine.view(wish.page).unwrap().enhanced,
            Enhanced::Ready(2)
        ));
        let key = engine.enhancement_key(wish.page).unwrap();
        assert_eq!(
            engine
                .enhanced_picture(wish.page, false, key)
                .unwrap()
                .size(),
            (200, 400)
        );
        exec.shutdown(Duration::from_secs(1));
    }

    #[test]
    fn changing_the_network_and_returning_to_the_same_wish_discards_old_work() {
        let (engine, _, exec) = engine(0);
        let old = Arc::new(Delayed::default());
        let wanted = [Want {
            factor: Some(2),
            ..want(0, Priority::Visible)
        }];
        engine.set_enhancer(Some(old.clone()));
        engine.want(&wanted);
        exec.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), old.running.notified())
                .await
                .unwrap();
        });
        engine.set_enhancer(Some(Arc::new(Double)));
        engine.forget_better();
        engine.want(&wanted);
        old.release.notify_one();
        settle(&engine, &wanted);
        let page = wanted[0].page;
        assert!(matches!(
            engine.view(page).unwrap().enhanced,
            Enhanced::Ready(2)
        ));
        assert_eq!(
            engine.enhanced_picture(page, false, 2).unwrap().pixel(0, 0),
            [9, 9, 9, 255]
        );
        exec.shutdown(Duration::from_secs(1));
    }

    #[test]
    fn unwanted_work_stops_and_failures_stay_local() {
        let (engine, disk, exec) = engine(40);
        let before = Counter::PrefetchCancelled.get();
        engine.want(&[
            want(0, Priority::Visible),
            want(1, Priority::Prefetch),
            want(2, Priority::Prefetch),
        ]);
        std::thread::sleep(Duration::from_millis(5));
        let only = [want(0, Priority::Visible)];
        engine.want(&only);
        settle(&engine, &only);
        assert!(Counter::PrefetchCancelled.get() >= before + 2);
        assert_eq!(engine.memory().entries, 1);
        let bad = [
            Want {
                factor: Some(2),
                ..want(7, Priority::Visible)
            },
            want(99, Priority::Adjacent),
        ];
        engine.want(&bad);
        settle(&engine, &bad);
        let seven = engine.view(bad[0].page).unwrap();
        assert!(seven.failed.is_none() && matches!(seven.enhanced, Enhanced::Failed(_)));
        assert!(!seven.plain.is_empty());
        let missing = engine.view(bad[1].page).unwrap();
        assert_eq!(
            missing.failed.unwrap().kind(),
            sumiya_core::ErrorKind::NotFound
        );
        let reads = disk.reads.load(Ordering::SeqCst);
        engine.want(&bad);
        assert_eq!(disk.reads.load(Ordering::SeqCst), reads);
        engine.retry(bad[1].page);
        settle(&engine, &bad);
        assert_eq!(disk.reads.load(Ordering::SeqCst), reads + 1);
        engine.clear();
        assert_eq!(engine.memory().entries, 0);
        exec.shutdown(Duration::from_secs(1));
    }
}
