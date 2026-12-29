//! Pages made better on the graphics card: for the reader, for saved chapters while
//! nobody needs the computer, and for files that leave Sumiya.
use crate::{
    App, TaskKind,
    reading::{Enhance, Model, PageBytes},
};
use async_trait::async_trait;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::Duration,
};
use sumiya_cache::DiskCache;
use sumiya_components::{Hardware, OrtParts};
use sumiya_core::{
    CancellationToken, ChapterId, ContentHash, Ctl, Error, ErrorKind, Event, ExportFormat, PageId,
    Picture, Priority, Result, Timestamp, ensure,
};
use sumiya_downloads::{PageData, PageProcessor, PageSupplier};
use sumiya_inference::{
    Area, CalibrationStep, CustomModel, DirectMl, Engine, EngineStats, GpuInfo, GpuProfile,
    OrtRuntime, OutputLimit, Overrides, Timing, Updates, UpscaleRequest, Upscaled, Upscaler,
    driver_number, official_models,
};
use sumiya_reader::ImageFormat;

/// Work goes on this long after the page let go of it: a strip that moves asks again.
const LINGER: Duration = Duration::from_millis(700);
/// Graphics memory is given back when no network was used for this long.
const REST: i64 = if cfg!(target_os = "android") { 60 } else { 300 };
/// How long nobody may have touched the computer before saved chapters are prepared.
const QUIET: Duration = Duration::from_secs(120);
/// Chapters remembered as prepared.
const REMEMBERED: usize = 4000;
const PREPARED: &str = "enhance:prepared";

/// A picture made larger by [`App::enlarge_file`].
#[derive(Clone, Debug)]
pub struct Enlarged {
    pub width: u32,
    pub height: u32,
    pub model: String,
    pub timing: Timing,
}

/// Why a page is not being enhanced automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnhancementPause {
    NoCard,
    Installing,
    Missing,
    Battery,
    Saving,
    Hot,
}
impl EnhancementPause {
    pub fn message(self) -> &'static str {
        match self {
            Self::NoCard => "upscaling-no-gpu",
            Self::Installing => "graphics-installing",
            Self::Missing => "graphics-needed",
            Self::Battery => "graphics-on-battery",
            Self::Saving => "graphics-saving",
            Self::Hot => "error-gpu-hot",
        }
    }

    fn power(allowed: bool, saving: bool, battery: bool) -> Option<Self> {
        if allowed || !saving {
            None
        } else if battery {
            Some(Self::Battery)
        } else {
            Some(Self::Saving)
        }
    }

    pub fn allow(self) -> Option<&'static str> {
        match self {
            Self::Battery => Some("graphics-allow-battery"),
            Self::Saving => Some("graphics-allow-saving"),
            _ => None,
        }
    }
}

pub(crate) struct Gpu {
    pub engine: Engine,
    pub upscaler: Upscaler,
    /// The libraries are here and a card can run them.
    ready: AtomicBool,
    has_models: AtomicBool,
    #[cfg(target_os = "android")]
    activity: GraphicsActivity,
    /// Networks that can be chosen, for gray pages and for colour ones.
    models: Mutex<[Vec<Model>; 2]>,
    used: AtomicI64,
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// On a memory warning or when the window disappears, cancel this generation
/// only. A request on return must not inherit its cancellation.
#[cfg(any(target_os = "android", test))]
struct GraphicsActivity(tokio::sync::watch::Sender<Interruption>);

#[cfg(any(target_os = "android", test))]
#[derive(Clone, Copy)]
enum Interruption {
    Away,
    Memory,
    Heat,
}

#[cfg(any(target_os = "android", test))]
impl Interruption {
    fn error(self) -> Error {
        match self {
            Self::Away => Error::cancelled(),
            Self::Memory => {
                Error::new(ErrorKind::Busy, "Android requested memory").key("error-gpu-memory")
            }
            Self::Heat => Error::new(ErrorKind::Busy, "thermal throttling").key("error-gpu-hot"),
        }
    }

    fn notice(self) -> &'static str {
        match self {
            Self::Away => "graphics-stopped-away",
            Self::Memory => "graphics-stopped-memory",
            Self::Heat => "graphics-stopped-hot",
        }
    }
}

#[cfg(any(target_os = "android", test))]
impl Default for GraphicsActivity {
    fn default() -> Self {
        Self(tokio::sync::watch::channel(Interruption::Away).0)
    }
}

#[cfg(any(target_os = "android", test))]
impl GraphicsActivity {
    fn interrupt(&self, cause: Interruption) {
        self.0.send_replace(cause);
    }

    async fn run<T>(
        &self,
        away: impl FnOnce() -> bool,
        work: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        let mut interruption = self.0.subscribe();
        if away() {
            return Err(Error::cancelled());
        }
        tokio::select! {
            biased;
            _ = interruption.changed() => Err(interruption.borrow().error()),
            result = work => result,
        }
    }
}

pub(crate) fn runtime(parts: Option<OrtParts>) -> OrtRuntime {
    parts.map_or_else(OrtRuntime::default, |p| OrtRuntime {
        ort_dll: p.ort_dll,
        rtx_dir: p.rtx_dir,
        cuda_dir: p.cuda_dir,
        cudnn_dir: p.cudnn_dir,
        directml: p.directml.map(|(ort_dll, directml_dll)| DirectMl {
            ort_dll,
            directml_dll,
        }),
        webgpu_dir: p.webgpu_dir,
    })
}
/// A file name made fit to be read: `2x_IllustrationJaNai_V3_SPAN_S.onnx`.
fn readable(name: &str) -> String {
    let stem = name.strip_suffix(".onnx").unwrap_or(name);
    stem.strip_suffix("_fp16").unwrap_or(stem).replace('_', " ")
}

impl Gpu {
    pub fn new(engine: Engine, results: DiskCache, folders: Vec<PathBuf>) -> Self {
        Self {
            upscaler: Upscaler::new(engine.clone(), results, folders),
            engine,
            ready: AtomicBool::new(false),
            has_models: AtomicBool::new(false),
            #[cfg(target_os = "android")]
            activity: GraphicsActivity::default(),
            models: Mutex::default(),
            used: AtomicI64::new(0),
        }
    }
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Relaxed)
            && (!cfg!(target_os = "android") || self.has_models.load(Ordering::Relaxed))
    }
    /// Look again at what is installed. Blocks on the disk.
    fn look(&self, runtime: OrtRuntime, folders: Vec<PathBuf>) {
        self.engine.set_runtime(runtime);
        self.ready
            .store(self.engine.available().is_ok(), Ordering::Relaxed);
        let own = self.upscaler.custom().list().unwrap_or_else(|e| {
            tracing::warn!("networks of the reader: {e:#}");
            Vec::new()
        });
        let list = |gray: bool| -> Vec<Model> {
            let official = official_models()
                .iter()
                .filter(|m| matches!(m.purpose, sumiya_inference::Use::Gray(_)) == gray)
                .filter(|m| folders.iter().any(|f| f.join(&m.name).is_file()))
                .map(|m| m.name.clone());
            official
                .chain(own.iter().map(|m| m.name.clone()))
                .map(|id| Model {
                    name: readable(&id),
                    id,
                })
                .collect()
        };
        let models = [list(true), list(false)];
        self.has_models
            .store(models.iter().any(|m| !m.is_empty()), Ordering::Relaxed);
        *lock(&self.models) = models;
        self.upscaler.set_folders(folders);
    }
    pub(crate) fn touch(&self) {
        self.used.store(Timestamp::now().0, Ordering::Relaxed);
    }
}

/// What the results of a chapter depend on, to know when to make them again.
fn recipe(app: &App) -> String {
    let s = &app.settings().upscaling;
    let model = |m: &Option<String>| m.clone().unwrap_or_default();
    format!(
        "5/{}/{:?}/{:?}/{}/{}",
        s.download_factor,
        s.profile,
        s.noise,
        model(&s.gray_model),
        model(&s.color_model)
    )
}
/// Whether minute `now` of the day lies in a window that may span midnight.
fn within((from, to): (u16, u16), now: u16) -> bool {
    match from.cmp(&to) {
        std::cmp::Ordering::Less => (from..to).contains(&now),
        std::cmp::Ordering::Equal => true,
        std::cmp::Ordering::Greater => now >= from || now < to,
    }
}
fn minute_of_day() -> u16 {
    let now = Timestamp::now();
    let local = now.0 + i64::from(sumiya_i18n::local_offset(now));
    (local.rem_euclid(86_400) / 60) as u16
}

/// One wake-up from the first drawn frame or the first job without a window.
/// Settings can wait for the full answer without starting Vulkan themselves.
#[cfg(any(target_os = "android", test))]
#[derive(Default)]
pub(crate) struct Discovery {
    #[cfg(target_os = "android")]
    background: AtomicBool,
    requested: AtomicBool,
    begin: tokio::sync::Notify,
    finished: AtomicBool,
    done: tokio::sync::Notify,
    /// Downloads can finish while the system is still opening the first window.
    deferred: Mutex<Vec<ChapterId>>,
}

#[cfg(any(target_os = "android", test))]
impl Discovery {
    fn request(&self) {
        if !self.requested.load(Ordering::Relaxed) && !self.requested.swap(true, Ordering::Relaxed)
        {
            self.begin.notify_one();
        }
    }

    fn finish(&self) {
        self.finished.store(true, Ordering::Release);
        self.done.notify_waiters();
    }

    fn defer(&self, chapter: ChapterId) {
        let mut pending = lock(&self.deferred);
        if pending.len() < REMEMBERED && !pending.contains(&chapter) {
            pending.push(chapter);
        }
    }

    async fn wait(&self) {
        let notified = self.done.notified();
        if !self.finished.load(Ordering::Acquire) {
            notified.await;
        }
    }
}

impl App {
    /// Never on the interface thread. Android's RenderThread and a Vulkan
    /// probe must not enumerate extensions together while the surface opens.
    pub(crate) fn discover_gpu(&self) {
        self.0.gpu.get_or_init(|| {
            tracing::info!("looking for a graphics card for networks");
            let engine = Engine::new(
                self.exec().clone(),
                self.database().clone(),
                self.paths(),
                runtime(None),
            )
            .inspect_err(|e| tracing::warn!("no graphics card for networks: {e:#}"))
            .ok()?;
            #[cfg(target_os = "android")]
            engine.set_hot(sumiya_platform::activity::hot());
            self.text().ai().attach(engine.clone());
            Some(Gpu::new(
                engine,
                self.results().clone(),
                vec![self.paths().models()],
            ))
        });
    }

    #[cfg(target_os = "android")]
    pub fn first_picture(&self) {
        self.0.discovery.request();
    }

    /// Passive consumers must not mistake a pending probe for a missing card.
    pub async fn wait_for_graphics(&self) -> Result<()> {
        #[cfg(target_os = "android")]
        if !self.0.discovery.finished.load(Ordering::Acquire) {
            if !self.0.discovery.background.load(Ordering::Acquire) {
                // A profile opened quietly has no window or services to wake.
                self.find_parts().await;
            } else {
                tokio::select! {
                    () = self.0.discovery.wait() => {},
                    () = self.exec().stopping().cancelled() => return Err(Error::cancelled()),
                }
            }
        }
        Ok(())
    }

    async fn need_graphics(&self) -> Result<()> {
        #[cfg(target_os = "android")]
        if self.0.gpu.get().is_none() {
            self.0.discovery.request();
        }
        self.wait_for_graphics().await
    }

    pub(crate) fn gpu(&self) -> Option<&Gpu> {
        self.0.gpu.get()?.as_ref()
    }
    /// The card and the sessions open on it; nothing without a usable card.
    pub fn graphics(&self) -> Option<EngineStats> {
        Some(self.gpu()?.engine.stats())
    }
    pub fn graphics_card(&self) -> Option<GpuInfo> {
        Some(self.gpu()?.engine.gpu())
    }
    fn interactive_pixels(&self) -> u64 {
        self.pixel_limit(cfg!(target_os = "android"))
    }
    fn pixel_limit(&self, mobile: bool) -> u64 {
        if !mobile {
            return OutputLimit::READING;
        }
        // One RGBA result may take 1/32 of RAM, but at most 1/12 of
        // what's free. A small picture cache must not cap a single page.
        let memory = lock(&self.0.memory);
        (memory.ram_total / 128)
            .min(memory.ram_free / 48)
            .clamp(16_000_000, OutputLimit::READING)
    }

    /// The engine alone suffices for text and for trying a new model.
    pub fn can_run_networks(&self) -> bool {
        self.gpu().is_some_and(|g| g.ready.load(Ordering::Relaxed))
    }

    /// Heat applies even to a manual request. Saving power does not.
    pub fn graphics_hot(&self) -> bool {
        self.gpu().is_some_and(|gpu| gpu.engine.hot())
    }

    pub(crate) fn graphics_paused(&self) -> bool {
        self.graphics_hot() || self.is_away()
    }

    /// Uses only the last readings and component events, never the disk.
    pub fn enhancement_pause(&self) -> Option<EnhancementPause> {
        use sumiya_core::ComponentPhase;
        let Some(gpu) = self.0.gpu.get()? else {
            return Some(EnhancementPause::NoCard);
        };
        if self.graphics_hot() {
            return Some(EnhancementPause::Hot);
        }
        if !gpu.is_ready() {
            let installing = ["webgpu", "models-manga", "models-illustration"]
                .iter()
                .any(|id| {
                    matches!(
                        self.component_phase(id),
                        Some(
                            ComponentPhase::Downloading { .. }
                                | ComponentPhase::Installing
                                | ComponentPhase::Verifying
                        )
                    )
                });
            return Some(if installing {
                EnhancementPause::Installing
            } else {
                EnhancementPause::Missing
            });
        }
        let settings = self.settings();
        if settings.upscaling.mode == sumiya_core::AutoMode::Off {
            return None;
        }
        EnhancementPause::power(
            settings.upscaling.on_battery,
            self.is_saving(),
            self.conditions().power.on_battery,
        )
    }

    pub(crate) async fn on_graphics<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        self.need_graphics().await?;
        #[cfg(target_os = "android")]
        if let Some(gpu) = self.gpu() {
            return gpu
                .activity
                .run(|| self.is_away(), work)
                .await
                .map_err(|e| {
                    if e.kind() == ErrorKind::Gpu
                        && matches!(
                            e.message_key(),
                            "error-gpu-memory" | "error-translation-memory"
                        )
                    {
                        e.with_kind(ErrorKind::Busy)
                    } else {
                        e
                    }
                });
        }
        work.await
    }

    #[cfg(target_os = "android")]
    pub(crate) fn spare_graphics_memory(&self) {
        self.interrupt_graphics(Interruption::Memory);
    }

    #[cfg(target_os = "android")]
    fn interrupt_graphics(&self, reason: Interruption) {
        if let Some(gpu) = self.gpu() {
            self.interrupt_tasks(reason);
            gpu.activity.interrupt(reason);
            gpu.upscaler.interrupt();
        }
    }

    #[cfg(any(target_os = "android", test))]
    fn interrupt_tasks(&self, reason: Interruption) {
        let mut stopped = false;
        for kind in [TaskKind::Enhance, TaskKind::Calibrate] {
            if self.task(kind).is_some() {
                stopped = true;
                self.stop_task(kind);
            }
        }
        let text = self.text();
        if text.progress().is_some() {
            text.stop();
            stopped = true;
        }
        if stopped {
            self.exec().emit(Event::Notice(sumiya_core::Notice::new(
                sumiya_core::NoticeLevel::Info,
                reason.notice(),
            )));
        }
    }

    #[cfg(target_os = "android")]
    fn watch_graphics(&self) {
        use sumiya_platform::activity::{self, Signal};
        if self.gpu().is_none() {
            return;
        }
        let app = self.clone();
        self.exec().service("graphics", move |stop| async move {
            let news = Arc::new(tokio::sync::Notify::new());
            let wake = news.clone();
            let look = app.clone();
            let _ear = activity::listen(move |signal| match signal {
                Signal::Hidden => look.interrupt_graphics(Interruption::Away),
                Signal::Power | Signal::Shown => wake.notify_one(),
                _ => {}
            });
            let gpu = app.gpu().unwrap();
            loop {
                let hot = activity::hot();
                if gpu.engine.set_hot(hot) {
                    if hot {
                        app.interrupt_graphics(Interruption::Heat);
                    }
                    app.exec().emit(Event::Settings);
                }
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = news.notified() => {}
                }
            }
        });
    }
    /// What makes pages better, while an engine for it is installed.
    pub fn enhancer(&self) -> Option<Arc<dyn Enhance>> {
        self.gpu().filter(|g| g.is_ready())?;
        Some(Arc::new(self.clone()))
    }
    /// Whether a page may be made better without being asked, as things stand now.
    pub fn may_enhance(&self) -> bool {
        !self.graphics_paused() && (self.settings().upscaling.on_battery || !self.is_saving())
    }

    async fn make_request(
        &self,
        picture: &Picture,
        factor: u8,
        ctl: &Ctl,
    ) -> Result<UpscaleRequest> {
        let source = picture.clone();
        let content = self
            .exec()
            .cpu(ctl, move || {
                let size = [source.width().to_le_bytes(), source.height().to_le_bytes()];
                Ok(ContentHash::of_parts([
                    size.as_flattened(),
                    source.pixels(),
                ]))
            })
            .await?;
        let s = &self.settings().upscaling;
        Ok(UpscaleRequest {
            content,
            picture: picture.clone(),
            factor,
            profile: s.profile,
            noise: s.noise,
            overrides: Overrides {
                gray_model: s.gray_model.clone(),
                color_model: s.color_model.clone(),
                provider: s.provider,
                tile: s.tile,
            },
            focus: None,
        })
    }
    async fn enlarge(
        &self,
        request: UpscaleRequest,
        limit: OutputLimit,
        partial: &(dyn Fn(f32) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<Arc<Upscaled>> {
        self.need_graphics().await?;
        let gpu = self
            .gpu()
            .ok_or_else(|| Error::new(ErrorKind::Gpu, "no graphics card"))?;
        gpu.touch();
        let (tell, mut heard) = tokio::sync::watch::channel(0f32);
        let own = Ctl {
            cancel: CancellationToken::new(),
            ..ctl.clone()
        };
        let cancel = own.cancel.clone();
        let upscaler = gpu.upscaler.clone();
        let app = self.clone();
        let mut work = self.exec().spawn(async move {
            app.on_graphics(upscaler.upscale_with_limit(
                &request,
                limit,
                &own,
                Updates::Progress(tell),
            ))
            .await
        });
        let mut told = true;
        loop {
            tokio::select! {
                result = &mut work => {
                    return result.map_err(|e| Error::new(ErrorKind::Internal, e.to_string()))?;
                }
                news = heard.changed(), if told => {
                    told = news.is_ok();
                    partial(*heard.borrow_and_update());
                }
                () = ctl.cancel.cancelled() => {
                    if cfg!(target_os = "android") {
                        cancel.cancel();
                    } else {
                        self.exec().spawn(async move {
                            tokio::time::sleep(LINGER).await;
                            cancel.cancel();
                        });
                    }
                    return Err(Error::cancelled());
                }
            }
        }
    }
    async fn whole(&self, made: Arc<Upscaled>, ctl: &Ctl) -> Result<Picture> {
        if let Some(one) = made.picture() {
            return Ok(one.clone());
        }
        self.exec()
            .cpu(ctl, move || made.rows(0, made.size().1))
            .await
    }

    /// Whether this is the moment to say, once and never again, that pages can be made
    /// better on this computer after a download.
    pub async fn offer_enhancement(&self) -> Result<bool> {
        const ASKED: &str = "enhance:offered";
        self.wait_for_graphics().await?;
        if self.can_enhance() || self.settings().upscaling.mode == sumiya_core::AutoMode::Off {
            return Ok(false);
        }
        let app = self.clone();
        self.exec()
            .disk(&Ctl::new(Priority::Background), move || {
                if app.graphics_card().is_none() || app.database().get::<bool>(ASKED)?.is_some() {
                    return Ok(false);
                }
                app.database().set(ASKED, &true)?;
                Ok(true)
            })
            .await
    }

    // ── What the reader chooses ──────────────────────────────────────────────────────
    /// Measure the card with the networks that are installed.
    pub async fn calibrate(&self) -> Result<Vec<GpuProfile>> {
        self.need_graphics().await?;
        let app = self.clone();
        self.run_task(TaskKind::Calibrate, |ctl, step| async move {
            let gpu = app.ready_gpu()?;
            gpu.touch();
            app.on_graphics(
                gpu.upscaler
                    .calibrate(&ctl, |s: CalibrationStep| step(s.done, s.total)),
            )
            .await
        })
        .await
    }
    pub async fn measurements(&self) -> Result<Vec<GpuProfile>> {
        self.need_graphics().await?;
        match self.gpu() {
            Some(gpu) => gpu.engine.measurements(&Ctl::new(Priority::Visible)).await,
            None => Ok(Vec::new()),
        }
    }
    /// Try again the networks and engines that failed before.
    pub async fn forget_gpu_failures(&self) -> Result<()> {
        self.need_graphics().await?;
        self.ready_gpu()?
            .engine
            .forget_failures(&Ctl::new(Priority::Visible))
            .await
    }
    pub async fn custom_models(&self) -> Result<Vec<CustomModel>> {
        self.need_graphics().await?;
        let app = self.clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                app.gpu()
                    .map_or_else(|| Ok(Vec::new()), |g| g.upscaler.custom().list())
            })
            .await
    }
    /// Take in a network of the reader, after trying it on this card.
    pub async fn add_model(&self, file: PathBuf) -> Result<CustomModel> {
        self.need_graphics().await?;
        let gpu = self.ready_gpu()?;
        let made = self
            .on_graphics(gpu.upscaler.add_model(&file, &Ctl::new(Priority::Visible)))
            .await?;
        self.look_at_parts().await;
        Ok(made)
    }
    pub async fn remove_model(&self, name: String) -> Result<()> {
        self.need_graphics().await?;
        let app = self.clone();
        let gone = name.clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                app.ready_gpu()?.upscaler.custom().remove(&gone)
            })
            .await?;
        self.change_settings(|s| {
            for chosen in [&mut s.upscaling.gray_model, &mut s.upscaling.color_model] {
                if chosen.as_deref() == Some(&name) {
                    *chosen = None;
                }
            }
        });
        self.look_at_parts().await;
        Ok(())
    }
    /// The networks to choose from, for gray pages or for colour ones. Cheap.
    pub fn enhance_models(&self, gray: bool) -> Vec<Model> {
        self.gpu()
            .map(|g| lock(&g.models)[usize::from(!gray)].clone())
            .unwrap_or_default()
    }
    fn ready_gpu(&self) -> Result<&Gpu> {
        self.gpu()
            .filter(|g| g.ready.load(Ordering::Relaxed))
            .ok_or_else(|| {
                Error::new(ErrorKind::Component, "nothing to run networks with")
                    .key("error-component")
            })
    }

    /// Enlarge a picture file into a PNG.
    pub async fn enlarge_file(
        &self,
        input: PathBuf,
        output: PathBuf,
        factor: u8,
        profile: Option<sumiya_core::Profile>,
        provider: Option<sumiya_core::Provider>,
    ) -> Result<Enlarged> {
        ensure!(matches!(factor, 2 | 4), Invalid, "2 or 4, not {factor}");
        self.need_graphics().await?;
        let gpu = self.ready_gpu()?;
        let ctl = Ctl::new(Priority::Visible);
        let picture = self.decode_file(input, &ctl).await?;
        // File export handles disk-backed results. Do not silently downgrade an
        // explicit 4× request to 2× just to fit the interactive reader's budget.
        let mut request = self.make_request(&picture, factor, &ctl).await?;
        request.profile = profile.unwrap_or(request.profile);
        request.overrides.provider = provider.unwrap_or(request.overrides.provider);
        let made = gpu.upscaler.refresh(&request, &ctl, Updates::None).await?;
        let (model, (width, height)) = (made.model.clone(), made.size());
        self.exec()
            .disk(&ctl, move || {
                crate::reading::write_picture(&output, |out| made.write_png(out))
            })
            .await?;
        Ok(Enlarged {
            width,
            height,
            model,
            timing: gpu.upscaler.timing(),
        })
    }

    // ── Many pages ───────────────────────────────────────────────────────────────────
    /// Make every page of these saved chapters now, so that reading them does not wait.
    /// Returns how many pages there are.
    pub async fn prepare_chapters(&self, chapters: Vec<ChapterId>) -> Result<u32> {
        self.need_graphics().await?;
        ensure!(self.can_enhance(), Component, "no engine");
        let app = self.clone();
        self.run_task(TaskKind::Enhance, |ctl, step| async move {
            let sizes = app.saved_pages(chapters, &ctl).await?;
            prepare_batch(
                sizes,
                |page| app.prepare_page(page, &ctl),
                |chapter| app.remember_prepared(chapter),
                move |done, total| step(done, total),
            )
            .await
        })
        .await
    }
    async fn saved_pages(
        &self,
        chapters: Vec<ChapterId>,
        ctl: &Ctl,
    ) -> Result<Vec<(ChapterId, u32)>> {
        self.query_with(ctl, move |library| {
            let mut out = Vec::new();
            for id in chapters {
                let chapter = library.chapter(id)?;
                if let Some(pages) = chapter.pages.filter(|_| chapter.offline) {
                    out.push((id, pages));
                }
            }
            Ok(out)
        })
        .await
    }
    async fn prepare_page(&self, page: PageId, ctl: &Ctl) -> Result<()> {
        let bytes = self.bytes(page, ctl).await?;
        let picture = self
            .exec()
            .cpu(ctl, move || crate::decode_picture(&bytes))
            .await?;
        self.prepare_picture(&picture, ctl).await
    }
    async fn prepare_picture(&self, picture: &Picture, ctl: &Ctl) -> Result<()> {
        let factor = self.settings().upscaling.download_factor;
        let request = self.make_request(picture, factor, ctl).await?;
        // Even the smallest result cannot fit. Keep the original and continue
        // with the next page, both on download and during preparation.
        match self
            .enlarge(
                request,
                OutputLimit::Fit(self.interactive_pixels()),
                &|_| {},
                ctl,
            )
            .await
        {
            Err(e) if e.message_key() == "error-page-too-tall" => Ok(()),
            result => result.map(drop),
        }
    }
    async fn prepared(&self) -> Result<Vec<(ChapterId, String)>> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Background), move || {
                Ok(db.get(PREPARED)?.unwrap_or_default())
            })
            .await
    }
    async fn remember_prepared(&self, chapter: ChapterId) -> Result<()> {
        self.note_prepared(chapter, Some(recipe(self))).await
    }
    /// The pages of this chapter are other pixels now.
    pub(crate) async fn forget_prepared(&self, chapter: ChapterId) -> Result<()> {
        self.note_prepared(chapter, None).await
    }
    async fn note_prepared(&self, chapter: ChapterId, recipe: Option<String>) -> Result<()> {
        let mut list = self.prepared().await?;
        list.retain(|(c, _)| *c != chapter);
        list.extend(recipe.map(|recipe| (chapter, recipe)));
        let extra = list.len().saturating_sub(REMEMBERED);
        list.drain(..extra);
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Background), move || {
                db.set(PREPARED, &list)
            })
            .await
    }
    /// The pages of an export, made better.
    pub fn enhanced_pages(&self) -> PageSupplier {
        let app = self.clone();
        Arc::new(move |page: PageId, ctl: Ctl| {
            let app = app.clone();
            Box::pin(async move {
                let original = app.bytes(page, &ctl).await?;
                let bytes = original.clone();
                let picture = app
                    .exec()
                    .cpu(&ctl, move || crate::decode_picture(&bytes))
                    .await?;
                let factor = app.settings().upscaling.download_factor;
                let mut request = app.make_request(&picture, factor, &ctl).await?;
                loop {
                    let made = match app
                        .enlarge(
                            request.clone(),
                            OutputLimit::Export(OutputLimit::READING),
                            &|_| {},
                            &ctl,
                        )
                        .await
                    {
                        Ok(made) => made,
                        Err(e) if e.message_key() == "error-page-too-tall" => break,
                        Err(e) => return Err(e),
                    };
                    let factor = made.factor;
                    let raw = app.export_bytes(made, &ctl).await?;
                    if raw.len() as u64 <= sumiya_reader::MAX_PAGE_BYTES {
                        return Ok(PageData::Bytes(raw.into()));
                    }
                    // CBZ limits the encoded bytes too. Try 2× before keeping
                    // the original page rather than losing the whole chapter.
                    if factor <= 2 {
                        break;
                    }
                    request.factor = 2;
                    request.overrides.gray_model = None;
                    request.overrides.color_model = None;
                }
                Ok(PageData::Bytes(original))
            })
        })
    }

    async fn export_bytes(&self, made: Arc<Upscaled>, ctl: &Ctl) -> Result<Vec<u8>> {
        if made.bands().is_empty() {
            // A disk-backed result is already a PNG. Do not join its bands.
            return self
                .exec()
                .disk(ctl, move || {
                    let mut png = Vec::new();
                    made.write_png(&mut png)?;
                    Ok(png)
                })
                .await;
        }
        let chosen = self.settings().downloads.export_format;
        let whole = self.whole(made, ctl).await?;
        self.exec()
            .cpu(ctl, move || {
                // Colours without loss would take three times as much. JPEG XL at 95 is
                // smaller than JPEG at 95, and closer to the page.
                let colour = !whole.is_gray() && whole.is_opaque();
                let (format, quality) = match (chosen, colour) {
                    (ExportFormat::Jxl, true) => (ImageFormat::Jxl, 95),
                    (ExportFormat::Jxl, false) => (ImageFormat::Jxl, 100),
                    (ExportFormat::Webp, false) => (ImageFormat::Webp, 100),
                    (_, true) => return crate::reading::jpeg(&whole),
                    (ExportFormat::Png, false) => return crate::reading::png(&whole),
                };
                match sumiya_reader::encode(&whole, format, quality) {
                    // Too tall for WebP.
                    Err(e) if e.kind() == ErrorKind::Unsupported => crate::reading::png(&whole),
                    written => written,
                }
            })
            .await
    }

    // ── Looking after it ─────────────────────────────────────────────────────────────
    /// Know the card and the installed parts, for those who do not run in the background.
    pub async fn find_parts(&self) {
        self.tell_hardware().await;
        self.look_at_parts().await;
        #[cfg(any(target_os = "android", test))]
        self.0.discovery.finish();
    }
    /// Libraries or networks came or went.
    pub(crate) async fn look_at_parts(&self) {
        let app = self.clone();
        let looked = self
            .exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                let parts = app.components();
                if let Some(gpu) = app.gpu() {
                    gpu.look(runtime(parts.ort()), parts.models());
                }
                app.0.text.refresh();
                Ok(())
            })
            .await;
        if let Err(e) = looked {
            tracing::warn!("looking at the installed parts: {e:#}");
        }
        let ready = self.can_enhance();
        let processor: Option<Arc<dyn PageProcessor>> = if ready {
            Some(Arc::new(self.clone()))
        } else {
            None
        };
        self.downloads().set_processor(processor);
        self.exec().emit(Event::Settings);
    }
    pub(crate) fn start_enhancement(&self) {
        // A notification can start a download before there is a window.
        #[cfg(target_os = "android")]
        {
            self.0.discovery.background.store(true, Ordering::Release);
            self.downloads().set_processor(Some(Arc::new(self.clone())));
        }
        let app = self.clone();
        self.exec().service("enhancement", move |stop| async move {
            #[cfg(target_os = "android")]
            tokio::select! {
                () = stop.cancelled() => return,
                () = app.0.discovery.begin.notified() => {}
            }
            app.find_parts().await;
            #[cfg(target_os = "android")]
            app.watch_graphics();
            let mut failed: Vec<ChapterId> = Vec::new();
            let mut compiled = false;
            loop {
                #[cfg(target_os = "android")]
                if app.can_enhance() && app.may_enhance() {
                    let ctl = Ctl::new(Priority::Background).cancel_with(stop.clone());
                    if let Err(e) = app.prepare_deferred(&ctl).await
                        && !e.is_cancelled()
                    {
                        tracing::warn!("preparing a download from startup: {e:#}");
                    }
                }
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = tokio::time::sleep(Duration::from_secs(60)) => {}
                }
                let ctl = Ctl::new(Priority::Background).cancel_with(stop.clone());
                // Reuse the maintenance wake-up, including on machines without ONNX.
                if let Ok((total, free)) =
                    app.exec().disk(&ctl, sumiya_platform::system_memory).await
                {
                    app.update_ram(total, free);
                }
                let Some(gpu) = app.gpu().filter(|g| g.ready.load(Ordering::Relaxed)) else {
                    continue;
                };
                let settings = app.settings();
                // Compiling takes seconds for each network, and spares them later.
                if !compiled
                    && !cfg!(target_os = "android")
                    && settings.upscaling.mode != sumiya_core::AutoMode::Off
                    && app.may_enhance()
                    && app.is_idle(QUIET).await
                {
                    compiled = true;
                    gpu.touch();
                    match gpu.upscaler.compile_ahead(2, &ctl).await {
                        Ok(made) if made > 0 => tracing::info!(made, "graphs compiled"),
                        Ok(_) => {}
                        Err(e) if e.is_cancelled() => return,
                        Err(e) => tracing::debug!("compiling ahead: {e:#}"),
                    }
                }
                if gpu.is_ready()
                    && let Err(e) = app.prepare_some(&mut failed, &ctl).await
                    && !e.is_cancelled()
                {
                    tracing::warn!("preparing saved chapters: {e:#}");
                }
                let used = gpu.used.load(Ordering::Relaxed);
                if used > 0
                    && Timestamp::now().0 - used >= REST
                    && gpu
                        .used
                        .compare_exchange(used, 0, Ordering::Relaxed, Ordering::Relaxed)
                        .is_ok()
                    && let Err(e) = gpu.engine.release(&ctl).await
                {
                    tracing::debug!("giving back graphics memory: {e:#}");
                }
            }
        });
    }
    async fn tell_hardware(&self) {
        let app = self.clone();
        let _ = self
            .exec()
            .disk(&Ctl::new(Priority::Adjacent), move || {
                app.discover_gpu();
                let found = app.graphics_card().map(hardware).unwrap_or_default();
                app.components().set_hardware(found);
                Ok(())
            })
            .await;
    }
    /// Wait for publication, not just for the last page to arrive. A chapter
    /// that is still being published is picked up on the next maintenance pass.
    #[cfg(any(target_os = "android", test))]
    async fn prepare_deferred(&self, ctl: &Ctl) -> Result<()> {
        let pending = &self.0.discovery.deferred;
        let chapters = lock(pending).clone();
        for chapter in chapters {
            let saved = self.query_with(ctl, move |library| {
                library.database().read(|db| {
                    let pages = db.query_row(
                        "SELECT coalesce(max(c.pages),0) FROM download d JOIN chapter c ON c.id=d.chapter
                         WHERE d.chapter=? AND d.state='done' AND d.upscale AND c.offline",
                        [chapter.0], |row| row.get::<_, u32>(0))?;
                    Ok(pages)
                })
            }).await?;
            if saved == 0 {
                continue;
            }
            for index in 0..saved {
                if !self.may_enhance() {
                    return Ok(());
                }
                if let Err(e) = self.prepare_page(PageId::new(chapter, index), ctl).await {
                    if e.is_cancelled() || e.kind().is_transient() {
                        return Err(e);
                    }
                    tracing::warn!(%chapter, "preparing a page after startup: {e:#}");
                    break;
                }
            }
            lock(pending).retain(|id| *id != chapter);
        }
        Ok(())
    }

    /// Make saved chapters while the moment is good for it.
    async fn prepare_some(&self, failed: &mut Vec<ChapterId>, ctl: &Ctl) -> Result<()> {
        let good = || async {
            let s = self.settings();
            let hours = s
                .upscaling
                .schedule
                .is_some_and(|w| within(w, minute_of_day()));
            self.may_enhance()
                && self.task(TaskKind::Enhance).is_none()
                && (hours || s.upscaling.idle && self.is_idle(QUIET).await)
        };
        while good().await {
            // Results beyond the limit would push each other out for ever.
            let results = self.results().clone();
            let usage = self.exec().disk(ctl, move || results.usage()).await?;
            if usage.bytes > self.budgets().results / 10 * 9 {
                return Ok(());
            }
            let (recipe, done) = (recipe(self), self.prepared().await?);
            let skip: Vec<ChapterId> = done
                .into_iter()
                .filter(|(_, r)| *r == recipe)
                .map(|(c, _)| c)
                .chain(failed.iter().copied())
                .collect();
            let next = self
                .query_with(ctl, move |library| {
                    library.database().read(|db| {
                        let ids: Vec<i64> = db
                            .prepare_cached(
                                "SELECT c.id FROM chapter c JOIN manga m ON m.id=c.manga
                                 JOIN manga_stat s ON s.manga=m.id
                                 WHERE c.offline AND NOT c.finished AND c.pages>0
                                   AND (m.favorite OR s.visited IS NOT NULL)
                                 ORDER BY s.visited IS NULL,s.visited DESC,c.number,c.position DESC LIMIT 500",
                            )?
                            .query_map([], |r| r.get(0))?
                            .collect::<std::result::Result<_, _>>()?;
                        Ok(ids)
                    })
                })
                .await?
                .into_iter()
                .map(ChapterId)
                .find(|c| !skip.contains(c));
            let Some(chapter) = next else { return Ok(()) };
            for (id, pages) in self.saved_pages(vec![chapter], ctl).await? {
                for index in 0..pages {
                    if !good().await {
                        return Ok(());
                    }
                    if let Err(e) = self.prepare_page(PageId::new(id, index), ctl).await {
                        if e.is_cancelled() || e.kind() == ErrorKind::Busy {
                            return Err(e);
                        }
                        tracing::warn!(chapter = id.0, "a page was not prepared: {e:#}");
                        failed.push(id);
                        break;
                    }
                }
            }
            if !failed.contains(&chapter) {
                self.remember_prepared(chapter).await?;
            }
        }
        Ok(())
    }
    pub(crate) fn results(&self) -> &DiskCache {
        &self.0.results
    }
    /// Open the networks used last, so that the first page does not wait for them.
    pub(crate) fn warm_enhancement(&self) {
        let wanted = self.settings().upscaling.mode != sumiya_core::AutoMode::Off;
        if !wanted || !self.may_enhance() || !self.can_enhance() {
            return;
        }
        let app = self.clone();
        self.exec().spawn(async move {
            if let Some(gpu) = app.gpu() {
                gpu.touch();
                if let Err(e) = app
                    .on_graphics(gpu.upscaler.warm_up(&Ctl::new(Priority::Prefetch)))
                    .await
                {
                    tracing::debug!("warming up: {e:#}");
                }
            }
        });
    }
}

/// Finish the other pages before reporting the first failure. Only complete
/// chapters may be skipped next time.
async fn prepare_batch<P, R>(
    sizes: Vec<(ChapterId, u32)>,
    mut prepare: impl FnMut(PageId) -> P + Send,
    mut remember: impl FnMut(ChapterId) -> R + Send,
    step: impl Fn(u32, u32) + Send,
) -> Result<u32>
where
    P: Future<Output = Result<()>> + Send,
    R: Future<Output = Result<()>> + Send,
{
    let total = sizes.iter().map(|s| s.1).sum();
    let mut done = 0;
    let mut first = None;
    step(0, total);
    for (chapter, pages) in sizes {
        let mut complete = true;
        for index in 0..pages {
            if let Err(e) = prepare(PageId::new(chapter, index)).await {
                if e.is_cancelled() || e.kind() == ErrorKind::Busy {
                    return Err(e);
                }
                tracing::warn!(%chapter, index, "a page was not prepared: {e:#}");
                first.get_or_insert(e);
                complete = false;
            }
            done += 1;
            step(done, total);
        }
        if complete && let Err(e) = remember(chapter).await {
            if e.is_cancelled() {
                return Err(e);
            }
            first.get_or_insert(e);
        }
    }
    first.map_or(Ok(total), Err)
}

fn hardware(card: GpuInfo) -> Hardware {
    let driver = driver_number(&card.driver);
    Hardware {
        gpu: true,
        halves: card.halves,
        nvidia: card.cuda,
        driver: (driver.0 != 0).then_some(driver),
        compute: card.compute,
    }
}

#[async_trait]
impl Enhance for App {
    async fn enhance(
        &self,
        _page: PageId,
        picture: &Picture,
        factor: u8,
        rows: Option<(f32, f32)>,
        partial: &(dyn Fn(f32) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<Picture> {
        let mut request = self.make_request(picture, factor, ctl).await?;
        let (w, h) = picture.size();
        request.focus = rows.map(|(from, to)| {
            let top = (from.clamp(0., 1.) * h as f32) as u32;
            let bottom =
                ((to.clamp(0., 1.) * h as f32).ceil() as u32).clamp(top + 1, h.max(top + 1));
            Area::new(0, top, w, bottom - top)
        });
        let made = self
            .enlarge(
                request,
                OutputLimit::Fit(self.interactive_pixels()),
                partial,
                ctl,
            )
            .await?;
        self.whole(made, ctl).await
    }
    fn models(&self, gray: bool) -> Vec<Model> {
        self.enhance_models(gray)
    }
    async fn enhance_with(
        &self,
        model: &str,
        picture: &Picture,
        factor: u8,
        ctl: &Ctl,
    ) -> Result<Picture> {
        let mut request = self.make_request(picture, factor, ctl).await?;
        request.overrides.gray_model = Some(model.to_owned());
        request.overrides.color_model = Some(model.to_owned());
        let made = self
            .enlarge(
                request,
                OutputLimit::Exact(self.interactive_pixels()),
                &|_| {},
                ctl,
            )
            .await?;
        self.whole(made, ctl).await
    }
}
/// A phone can stop using its graphics processor without stopping the download
/// service. Only cancellation of the download should prevent publication.
fn downloaded(result: Result<()>, ctl: &Ctl) -> Result<()> {
    match result {
        Err(e) if e.is_cancelled() => ctl.check(),
        other => other,
    }
}

#[async_trait]
impl PageProcessor for App {
    async fn process(&self, page: PageId, file: PathBuf, ctl: &Ctl) -> Result<()> {
        ctl.check()?;
        #[cfg(any(target_os = "android", test))]
        if !self.0.discovery.finished.load(Ordering::Acquire) {
            self.0.discovery.defer(page.chapter);
            return ctl.check();
        }
        #[cfg(not(any(target_os = "android", test)))]
        let _ = page;
        if cfg!(target_os = "android") && (!self.may_enhance() || !self.can_enhance()) {
            return ctl.check();
        }
        let picture = self.decode_file(file, ctl).await?;
        let result = self.prepare_picture(&picture, ctl).await;
        if cfg!(target_os = "android") {
            downloaded(result, ctl)
        } else {
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_linux_driver_with_a_patch_number_must_still_meet_the_minimum() {
        let card = hardware(GpuInfo {
            name: String::new(),
            vendor: sumiya_inference::Vendor::Nvidia,
            vram_total: 0,
            vram_free: 0,
            halves: true,
            driver: "580.95.05".into(),
            cuda: true,
            compute: None,
        });
        let needs = sumiya_components::Needs {
            driver: Some("580.96".into()),
            ..Default::default()
        };
        assert_eq!(needs.unmet(&card), Some("component-needs-driver"));
    }

    #[test]
    fn a_leftover_download_does_not_read_a_page_or_open_the_card() {
        let home = tempfile::tempdir().unwrap();
        let mut app = App::open_quietly(sumiya_core::Paths::single(home.path())).unwrap();
        Arc::get_mut(&mut app.0).unwrap().gpu.take();
        let page = PageId::new(ChapterId(17), 0);
        let ctl = Ctl::new(Priority::Background);
        let missing = home.path().join("unpublished.img");
        app.exec()
            .block_on(app.process(page, missing.clone(), &ctl))
            .unwrap();
        assert!(app.0.gpu.get().is_none());
        assert!(!app.0.discovery.requested.load(Ordering::Relaxed));
        app.exec().block_on(app.prepare_deferred(&ctl)).unwrap();
        assert_eq!(*lock(&app.0.discovery.deferred), [page.chapter]);
        ctl.cancel.cancel();
        assert!(
            app.exec()
                .block_on(app.process(page, missing, &ctl))
                .unwrap_err()
                .is_cancelled()
        );
        app.shutdown();
    }

    #[tokio::test]
    async fn early_requests_wait_for_one_complete_graphics_probe() {
        let start = Discovery::default();
        let mut settings = std::pin::pin!(start.wait());
        let mut reader = std::pin::pin!(start.wait());
        let mut begin = std::pin::pin!(start.begin.notified());
        tokio::select! {
            biased;
            () = &mut settings => panic!("missing card reported before discovery"),
            () = &mut begin => panic!("a passive request started the probe"),
            () = std::future::ready(()) => {}
        }
        start.request();
        start.request();
        begin.await;
        tokio::select! {
            biased;
            () = &mut reader => panic!("the card was not known yet"),
            () = start.begin.notified() => panic!("duplicate probe"),
            () = std::future::ready(()) => {}
        }
        start.finish();
        tokio::join!(settings, reader, start.wait());
    }

    #[test]
    fn one_enhanced_page_is_not_limited_by_the_picture_cache() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        app.change_settings_here(|s| s.cache.ram_mib = Some(128));
        app.update_ram(4 << 30, 2 << 30);
        let limit = app.pixel_limit(true);
        assert!(limit >= 1500 * 2200 * 4);
        app.change_settings_here(|s| s.cache.ram_mib = Some(512));
        assert_eq!(limit, app.pixel_limit(true));
        app.update_ram(4 << 30, 96 << 20);
        assert!(app.pixel_limit(true) < limit);
        assert!(app.pixel_limit(true) >= 16_000_000);
        app.shutdown();
    }

    #[tokio::test]
    async fn a_busy_card_defers_the_whole_batch() {
        let mut pages = Vec::new();
        let result = prepare_batch(
            vec![(ChapterId(17), 3)],
            |page| {
                pages.push(page);
                std::future::ready(Err(Error::new(ErrorKind::Busy, "memory")))
            },
            |_| std::future::ready(Ok(())),
            |_, _| {},
        )
        .await;
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Busy);
        assert_eq!(pages, [PageId::new(ChapterId(17), 0)]);
    }

    #[test]
    fn the_battery_action_only_appears_while_automatic_work_is_held() {
        let battery = EnhancementPause::power(false, true, true).unwrap();
        assert_eq!(battery, EnhancementPause::Battery);
        assert!(battery.allow().is_some());
        assert_eq!(EnhancementPause::power(true, true, true), None);
        assert_eq!(EnhancementPause::power(false, false, true), None);
        assert_eq!(
            EnhancementPause::power(false, true, false),
            Some(EnhancementPause::Saving)
        );
        assert!(EnhancementPause::Hot.allow().is_none());
    }

    #[test]
    fn an_interrupted_user_task_has_a_reason_even_after_its_ticket_goes() {
        let home = tempfile::tempdir().unwrap();
        let app = App::open_quietly(sumiya_core::Paths::single(home.path())).unwrap();
        let events = app.exec().bus().subscribe(None);
        for (kind, reason) in [
            (TaskKind::Enhance, Interruption::Away),
            (TaskKind::Calibrate, Interruption::Heat),
        ] {
            let result = app.exec().block_on(app.run_task(kind, |ctl, _| {
                app.interrupt_tasks(reason);
                std::future::ready(ctl.check())
            }));
            assert!(result.unwrap_err().is_cancelled());
            assert!(app.task(kind).is_none());
            assert!(
                events
                    .drain()
                    .iter()
                    .any(|e| matches!(e, Event::Notice(n) if n.key == reason.notice()))
            );
        }
        app.shutdown();
    }

    #[test]
    fn putting_the_card_away_does_not_cancel_a_download() {
        let download = Ctl::new(Priority::Background);
        assert!(downloaded(Err(Error::cancelled()), &download).is_ok());
        let lost = Error::new(ErrorKind::Gpu, "device lost");
        assert_eq!(
            downloaded(Err(lost), &download).unwrap_err().kind(),
            ErrorKind::Gpu
        );
        download.cancel.cancel();
        assert!(
            downloaded(Err(Error::cancelled()), &download)
                .unwrap_err()
                .is_cancelled()
        );
    }

    #[tokio::test]
    async fn memory_pressure_cancels_the_page_but_not_the_next_one() {
        let activity = GraphicsActivity::default();
        let mut page = std::pin::pin!(activity.run(|| false, std::future::pending::<Result<()>>()));
        tokio::select! {
            biased;
            result = &mut page => panic!("unexpected completion: {result:?}"),
            () = std::future::ready(()) => {}
        }
        activity.interrupt(Interruption::Memory);
        let error = page.await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Busy);
        assert_eq!(error.message_key(), "error-gpu-memory");
        let next = |away| activity.run(move || away, async { Ok(42) });
        assert!(next(true).await.unwrap_err().is_cancelled());
        activity.interrupt(Interruption::Heat);
        assert_eq!(
            next(false).await.unwrap(),
            42,
            "a cached answer needs no GPU"
        );
    }

    #[tokio::test]
    async fn a_damaged_page_does_not_stop_the_other_pages_or_chapters() {
        let mut attempted = Vec::new();
        let mut complete = Vec::new();
        let result = prepare_batch(
            vec![(ChapterId(1), 2), (ChapterId(2), 1)],
            |page| {
                attempted.push(page);
                std::future::ready(if attempted.len() == 1 {
                    Err(Error::new(ErrorKind::Corrupt, "damaged"))
                } else {
                    Ok(())
                })
            },
            |chapter| {
                complete.push(chapter);
                std::future::ready(Ok(()))
            },
            |_, _| {},
        )
        .await;
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Corrupt);
        assert_eq!(attempted[1], PageId::new(ChapterId(1), 1));
        assert_eq!(attempted[2], PageId::new(ChapterId(2), 0));
        assert_eq!(complete, [ChapterId(2)]);
    }

    #[tokio::test]
    async fn cancellation_stops_preparation_even_after_a_damaged_page() {
        let mut attempted = Vec::new();
        let mut complete = Vec::new();
        let result = prepare_batch(
            vec![(ChapterId(1), 3), (ChapterId(2), 1)],
            |page| {
                attempted.push(page);
                std::future::ready(Err(if page.index == 0 {
                    Error::new(ErrorKind::Corrupt, "damaged")
                } else {
                    Error::cancelled()
                }))
            },
            |chapter| {
                complete.push(chapter);
                std::future::ready(Ok(()))
            },
            |_, _| {},
        )
        .await;
        assert!(result.unwrap_err().is_cancelled());
        assert_eq!(
            attempted,
            [PageId::new(ChapterId(1), 0), PageId::new(ChapterId(1), 1)]
        );
        assert!(complete.is_empty());
    }

    #[test]
    fn names_and_hours() {
        assert_eq!(
            readable("2x_Illustration_V3_SPAN_S_fp16.onnx"),
            "2x Illustration V3 SPAN S"
        );
        assert!(within((1380, 360), 10) && !within((1380, 360), 700) && within((60, 120), 60));
        assert!(minute_of_day() < 1440);
    }
}
