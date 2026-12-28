//! Open sessions, who may use the card next, and what stays in its memory.
use crate::{
    GpuInfo,
    engine::{Loader, OrtRuntime, SessionSpec, gpu_error},
    gpu::Gpu,
    onnx::Element,
    profiles::{GpuProfile, Profiles},
};
use half::f16;
use ort::{
    session::{Session, SessionInputValue},
    value::Tensor as OrtTensor,
};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use sumiya_core::{Context, Ctl, Error, ErrorKind, Paths, Provider, Result, ensure};
use sumiya_database::Database;
use sumiya_diagnostics::{Counter, Gauge, Metric};
use sumiya_exec::{Exec, Flights, Pool};

/// A session on the card. Only one thread runs it at a time, as ONNX Runtime requires.
pub(crate) struct Resident {
    session: Mutex<Session>,
    pub spec: SessionSpec,
    /// First input and output, after any promotion to full precision by WebGPU.
    pub io_half: [bool; 2],
    vram: u64,
    used: AtomicU64,
    /// How long opening took, compilation included.
    pub opening: Duration,
}
impl Resident {
    pub fn lock(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) fn io_half(session: &Session) -> [bool; 2] {
    [session.inputs(), session.outputs()].map(|ports| {
        ports
            .first()
            .and_then(|port| port.dtype().tensor_type())
            .map(Element::from)
            == Some(Element::F16)
    })
}

/// Sessions kept however much memory is free.
fn resident_limit(mobile: bool) -> usize {
    // Detection, balloons, letters and the panel finder must coexist on a phone.
    if mobile { 4 } else { 10 }
}
/// Guess for a network that was never open: weights, buffers and the provider itself.
const UNKNOWN_VRAM: u64 = 900 << 20;
/// Longest time a session of TensorRT-RTX waits for pages on DirectML to end.
const NEIGHBOUR_WAIT: Duration = Duration::from_secs(30);

struct Shared {
    exec: Exec,
    loader: Loader,
    profiles: Arc<Profiles>,
    /// One thread runs tiles. The most urgent page gets the next turn, so a page on
    /// screen interrupts one prepared ahead after at most one tile.
    turns: Arc<Pool>,
    /// Two threads open sessions; the second only for urgent pages, so that a slow
    /// compilation nobody waits for never holds back the page on screen.
    opening: Arc<Pool>,
    residents: Mutex<HashMap<SessionSpec, Arc<Resident>>>,
    /// Shared by openings on TensorRT-RTX, exclusive for DirectML. See `part_ways`.
    neighbours: RwLock<()>,
    /// Trials are not cached, but TensorRT-RTX must still wait for DirectML.
    trials: Mutex<Vec<std::sync::Weak<Resident>>>,
    flights: Flights<SessionSpec, Arc<Resident>>,
    /// Memory each session needed when it was opened last.
    sizes: Mutex<HashMap<SessionSpec, u64>>,
    clock: AtomicU64,
    hot: std::sync::atomic::AtomicBool,
}
impl Drop for Shared {
    fn drop(&mut self) {
        // Closing waits for the running job, and compiling a network can take half a
        // minute. Leaving the application must not wait for that.
        for pool in [&self.turns, &self.opening] {
            let pool = pool.clone();
            std::thread::spawn(move || pool.close());
        }
    }
}

/// The graphics card as every network in Sumiya sees it. Cheap to clone.
#[derive(Clone)]
pub struct Engine(Arc<Shared>);

#[derive(Clone, Debug, serde::Serialize)]
pub struct ResidentInfo {
    pub model: String,
    pub provider: Provider,
    pub vram: u64,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct EngineStats {
    pub gpu: GpuInfo,
    pub sessions: Vec<ResidentInfo>,
    /// Tiles waiting for the card, most urgent first.
    pub waiting: [usize; 5],
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Engine {
    /// Looks for a graphics card; loads no library until a network is needed.
    pub fn new(exec: Exec, db: Database, paths: &Paths, runtime: OrtRuntime) -> Result<Self> {
        Ok(Self(Arc::new(Shared {
            loader: Loader::new(db.clone(), paths, runtime, Gpu::discover()?),
            profiles: Arc::new(Profiles::new(db)),
            turns: Arc::new(Pool::new("gpu", 1)?),
            opening: Arc::new(Pool::new(
                "gpu-open",
                if cfg!(target_os = "android") { 1 } else { 2 },
            )?),
            residents: Mutex::default(),
            neighbours: RwLock::new(()),
            trials: Mutex::default(),
            flights: exec.flights(),
            sizes: Mutex::default(),
            clock: AtomicU64::new(0),
            hot: Default::default(),
            exec,
        })))
    }
    pub fn exec(&self) -> &Exec {
        &self.0.exec
    }

    pub fn set_hot(&self, hot: bool) -> bool {
        self.0.hot.swap(hot, Relaxed) != hot
    }
    pub fn hot(&self) -> bool {
        self.0.hot.load(Relaxed)
    }
    /// Check only for work that needs the driver. Disk hits stay usable while hot.
    pub fn check_temperature(&self) -> Result<()> {
        self.0.check_temperature()
    }
    pub(crate) fn loader(&self) -> &Loader {
        &self.0.loader
    }
    pub(crate) fn profiles(&self) -> &Arc<Profiles> {
        &self.0.profiles
    }
    /// Tell the engine about libraries installed or removed since it was made. A
    /// different build of ONNX Runtime takes effect at the next start.
    pub fn set_runtime(&self, runtime: OrtRuntime) {
        self.0.loader.set_runtime(runtime);
    }
    /// May take a tenth of a second the first time.
    pub fn gpu(&self) -> GpuInfo {
        self.0.loader.gpu.info()
    }
    /// Providers this computer can use, or the reason why there is none.
    pub fn available(&self) -> Result<Vec<Provider>> {
        let found = self.0.loader.providers();
        if found.is_empty() {
            // The reason that matters is the one of the provider that should work.
            return Err(crate::engine::PROVIDERS
                .iter()
                .filter_map(|p| self.0.loader.check(*p).err())
                .min_by_key(|e| e.kind() == ErrorKind::Component)
                .unwrap_or_else(|| Error::new(ErrorKind::Component, "no provider")));
        }
        Ok(found)
    }
    /// What was measured on this card, including remembered failures.
    pub async fn measurements(&self, ctl: &Ctl) -> Result<Vec<GpuProfile>> {
        self.prepare(ctl).await?;
        Ok(self.0.profiles.all())
    }
    /// Try again what failed before.
    pub async fn forget_failures(&self, ctl: &Ctl) -> Result<()> {
        self.prepare(ctl).await?;
        let shared = self.0.clone();
        self.0
            .exec
            .disk(ctl, move || shared.profiles.forget_failures())
            .await
    }

    /// Know the card and what earlier runs measured on it.
    pub(crate) async fn prepare(&self, ctl: &Ctl) -> Result<()> {
        let shared = self.0.clone();
        self.0
            .exec
            .disk(ctl, move || {
                shared.profiles.load(&shared.loader.identity())?;
                shared.loader.gpu.compute();
                Ok(())
            })
            .await
    }
    /// Providers worth trying for a network, in the order to try them.
    pub(crate) fn candidates(&self, wanted: Provider, model: &str) -> Result<Vec<Provider>> {
        if wanted != Provider::Auto {
            self.0.loader.check(wanted)?;
            return Ok(vec![wanted]);
        }
        let (mut usable, mut reason) = (Vec::new(), None);
        for provider in self.available()? {
            match self.0.profiles.failure(provider, model) {
                None => usable.push(provider),
                Some(text) => reason = reason.or(Some((provider, text))),
            }
        }
        match reason {
            Some((provider, text)) if usable.is_empty() => Err(Error::new(ErrorKind::Gpu, text)
                .key("error-gpu-failed")
                .arg("provider", provider.title())),
            _ => Ok(usable),
        }
    }
    /// Remember that a provider cannot run a network.
    pub(crate) fn remember_failure(
        &self,
        provider: Provider,
        model: &str,
        tile: u32,
        error: &Error,
    ) {
        if let Some(row) = self.0.profiles.fail(provider, model, tile, error) {
            self.save_profiles(vec![row]);
        }
    }
    pub(crate) fn save_profiles(&self, rows: Vec<GpuProfile>) {
        let shared = self.0.clone();
        let ctl = Ctl::new(sumiya_core::Priority::Background);
        self.0.exec.spawn(async move {
            let exec = shared.exec.clone();
            if let Err(e) = exec.disk(&ctl, move || shared.profiles.store(&rows)).await {
                tracing::warn!("saving GPU measurements: {e:#}");
            }
        });
    }

    /// Close a session that misbehaved.
    pub(crate) fn discard(&self, spec: &SessionSpec) {
        if lock(&self.0.residents).remove(spec).is_some() {
            Gauge::SessionsOpen.add(-1);
        }
    }
    pub(crate) fn is_resident(&self, spec: &SessionSpec) -> bool {
        lock(&self.0.residents).contains_key(spec)
    }
    /// The open session for `spec`, opening it if needed. Requests for the same one
    /// wait together.
    pub(crate) async fn session(&self, spec: &SessionSpec, ctl: &Ctl) -> Result<Arc<Resident>> {
        if let Some(found) = lock(&self.0.residents).get(spec) {
            found.used.store(self.0.tick(), Relaxed);
            Counter::SessionReused.add(1);
            return Ok(found.clone());
        }
        let (engine, wanted) = (self.clone(), spec.clone());
        self.0
            .flights
            .run(spec.clone(), ctl, move |inner| async move {
                let open = || {
                    let (worker, ctl, spec) = (engine.0.clone(), inner.clone(), wanted.clone());
                    engine
                        .0
                        .opening
                        .run(&inner, move || worker.open(spec, &ctl, true))
                };
                match open().await? {
                    // A removed device can stay alive through other sessions.
                    // Release them once per shared opening, even for explicit providers.
                    Err(e) if device_lost(&e) => {
                        engine.release(&inner).await?;
                        open().await?
                    }
                    result => result,
                }
            })
            .await
    }
    /// Opening includes a first run. A single driver failure is not a verdict
    /// on the network. For tiles a refusal concerns only this size.
    pub(crate) async fn checked_session(
        &self,
        spec: &SessionSpec,
        model: &str,
        tile: u32,
        ctl: &Ctl,
    ) -> Result<Arc<Resident>> {
        match self.session(spec, ctl).await {
            Err(e) if e.message_key() == "error-gpu-partial" => {
                // A missing operator rules out this provider for every tile size.
                self.remember_failure(spec.provider, model, 0, &e);
                Err(e)
            }
            Err(e) if e.kind() == ErrorKind::Gpu && !is_memory(&e) && !device_lost(&e) => {
                ctl.check()?;
                self.session(spec, ctl).await.inspect_err(|error| {
                    let size = if error.message_key() == "error-gpu-partial" {
                        0
                    } else {
                        tile
                    };
                    self.remember_failure(spec.provider, model, size, error);
                })
            }
            result => result,
        }
    }
    /// The trial uses a temporary file. No later request can reuse its session.
    pub(crate) async fn trial(&self, spec: SessionSpec, ctl: &Ctl) -> Result<Arc<Resident>> {
        let (worker, inner) = (self.0.clone(), ctl.clone());
        self.0
            .opening
            .run(ctl, move || worker.open(spec, &inner, false))
            .await?
    }
    /// Run something on the card when it is this request's turn.
    pub(crate) async fn turn<T: Send + 'static>(
        &self,
        ctl: &Ctl,
        resident: Arc<Resident>,
        work: impl FnOnce(&mut Session) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        resident.used.store(self.0.tick(), Relaxed);
        let shared = self.0.clone();
        self.0
            .turns
            .run(ctl, move || {
                let mut session = resident.lock();
                shared.check_temperature()?;
                let _inside = shared.loader.gate.enter()?;
                work(&mut session)
            })
            .await?
    }
    /// Close the idle session used longest ago. False if there is none.
    pub(crate) async fn yield_memory(&self, ctl: &Ctl) -> Result<bool> {
        let shared = self.0.clone();
        self.0.opening.run(ctl, move || shared.evict()).await
    }
    /// Whether a session that needs this much would stay on the card, after closing the
    /// ones nobody uses. The system moves what does not fit to ordinary memory without a
    /// word, and everything becomes many times slower.
    pub(crate) fn fits(&self, spec: &SessionSpec, guess: u64) -> bool {
        let residents = lock(&self.0.residents);
        if residents.contains_key(spec) {
            return true;
        }
        let idle: u64 = residents
            .values()
            .filter(|r| Arc::strong_count(r) == 1)
            .map(|r| r.vram)
            .sum();
        drop(residents);
        let needed = lock(&self.0.sizes).get(spec).copied().unwrap_or(guess);
        self.0.loader.gpu.free() + idle >= needed + self.0.reserve()
    }
    /// Give back the memory of every session nobody is using, for example when the
    /// window is hidden for long or a game starts.
    pub async fn release(&self, ctl: &Ctl) -> Result<()> {
        let shared = self.0.clone();
        self.0
            .opening
            .run(ctl, move || {
                while shared.evict() {}
                if cfg!(target_os = "android") {
                    shared.loader.gpu.used();
                }
            })
            .await
    }

    /// Discard even borrowed sessions. A running tile keeps its own reference
    /// until the driver returns. Do not wait for it on the activity thread.
    #[cfg(target_os = "android")]
    pub(crate) fn interrupt(&self) {
        let shared = self.0.clone();
        self.0.exec.spawn(async move {
            let ctl = Ctl::new(sumiya_core::Priority::Visible);
            let worker = shared.clone();
            if let Err(e) = shared
                .opening
                .run(&ctl, move || {
                    let removed = std::mem::take(&mut *lock(&worker.residents));
                    Gauge::SessionsOpen.add(-(removed.len() as i64));
                })
                .await
            {
                tracing::warn!("releasing graphics memory: {e:#}");
            }
        });
    }

    /// Before the process ends: nothing new starts on the card, and what is starting or
    /// running gets this long to end. False if it did not.
    pub fn close(&self, limit: Duration) -> bool {
        self.0.loader.gate.close(limit)
    }

    pub fn stats(&self) -> EngineStats {
        let mut sessions: Vec<ResidentInfo> = lock(&self.0.residents)
            .values()
            .map(|r| ResidentInfo {
                model: r
                    .spec
                    .file
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                provider: r.spec.provider,
                vram: r.vram,
            })
            .collect();
        sessions.sort_by(|a, b| (&a.model, a.provider).cmp(&(&b.model, b.provider)));
        EngineStats {
            gpu: self.gpu(),
            sessions,
            waiting: self.0.turns.stats().queued,
        }
    }
}

impl Shared {
    fn check_temperature(&self) -> Result<()> {
        if self.hot.load(Relaxed) {
            return Err(Error::new(ErrorKind::Busy, "thermal throttling").key("error-gpu-hot"));
        }
        Ok(())
    }

    fn tick(&self) -> u64 {
        self.clock.fetch_add(1, Relaxed)
    }
    /// Memory the desktop, the interface and other programs should keep.
    fn reserve(&self) -> u64 {
        (self.loader.gpu.info().vram_total / 12).clamp(256 << 20, 1 << 30)
    }
    fn make_room(&self, needed: u64, mobile: bool) {
        loop {
            let crowded = lock(&self.residents).len() >= resident_limit(mobile);
            if !crowded && self.loader.gpu.free() >= needed.saturating_add(self.reserve()) {
                return;
            }
            if !self.evict() {
                return;
            }
            // Ask the system again instead of trusting the last answer.
            self.loader.gpu.used();
        }
    }
    /// Close the idle session used longest ago.
    fn evict(&self) -> bool {
        let gone = {
            let mut residents = lock(&self.residents);
            let oldest = residents
                .iter()
                .filter(|(_, r)| Arc::strong_count(r) == 1)
                .min_by_key(|(_, r)| r.used.load(Relaxed))
                .map(|(spec, _)| spec.clone());
            oldest.and_then(|spec| residents.remove(&spec))
        };
        // Dropped outside the lock: releasing a session takes a moment.
        let found = gone.is_some();
        if let Some(gone) = gone {
            tracing::debug!(model = %gone.spec.file.display(), provider = %gone.spec.provider, "session closed");
            drop(gone);
            Gauge::SessionsOpen.add(-1);
        }
        found
    }
    /// Close the DirectML sessions before one of TensorRT-RTX opens. While they live,
    /// the driver refuses to start some of its kernels (`cuKernelSetAttribute`: invalid
    /// argument; TensorRT-RTX 1.8, driver 621.47). In the other order both work, and a
    /// Direct3D device of the interface does no harm.
    fn part_ways(&self, ctl: &Ctl) -> Result<()> {
        let deadline = Instant::now() + NEIGHBOUR_WAIT;
        loop {
            let (gone, busy) = {
                let mut residents = lock(&self.residents);
                let gone: Vec<_> = residents
                    .extract_if(|spec, r| {
                        spec.provider == Provider::Directml && Arc::strong_count(r) == 1
                    })
                    .collect();
                let busy = residents
                    .keys()
                    .any(|spec| spec.provider == Provider::Directml);
                (gone, busy)
            };
            Gauge::SessionsOpen.add(-(gone.len() as i64));
            drop(gone);
            if !busy
                && !lock(&self.trials)
                    .iter()
                    .any(|trial| trial.strong_count() > 0)
            {
                return Ok(());
            }
            // A page is being made on DirectML. It ends soon.
            ctl.check()?;
            ensure!(
                Instant::now() < deadline,
                Busy,
                "DirectML is still in use, TensorRT-RTX has to wait"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn open(&self, spec: SessionSpec, ctl: &Ctl, keep: bool) -> Result<Arc<Resident>> {
        self.open_with(spec, ctl, keep, |spec| self.loader.open(spec))
    }

    fn open_with(
        &self,
        spec: SessionSpec,
        ctl: &Ctl,
        keep: bool,
        open: impl Fn(&SessionSpec) -> Result<Session>,
    ) -> Result<Arc<Resident>> {
        // Someone else may have finished the same work while this waited.
        if let Some(found) = lock(&self.residents).get(&spec) {
            return Ok(found.clone());
        }
        let (_shared, _alone);
        match spec.provider {
            Provider::Rtx => {
                _shared = self
                    .neighbours
                    .read()
                    .unwrap_or_else(PoisonError::into_inner);
                self.part_ways(ctl)?;
            }
            Provider::Directml => {
                _alone = self
                    .neighbours
                    .write()
                    .unwrap_or_else(PoisonError::into_inner);
            }
            Provider::Auto | Provider::Cuda | Provider::Webgpu => {}
        }
        let attempt = || -> Result<(Session, u64, Duration)> {
            ctl.check()?;
            let before = self.loader.gpu.used();
            let timer = Metric::SessionOpen.timer();
            let start = Instant::now();
            let mut session = open(&spec)?;
            self.check_temperature()?;
            // The first run compiles kernels and reserves memory. Better here than
            // while a page waits for its first tile.
            warm(&mut session, &spec)?;
            drop(timer);
            let vram = self.loader.gpu.used().saturating_sub(before);
            Ok((session, vram, start.elapsed()))
        };
        // Opening includes the first run. Closing the gate must wait for that call
        // into the driver too, but prevent another attempt after an allocation fails.
        ctl.check()?;
        let mut outcome = {
            self.check_temperature()?;
            let _inside = self.loader.gate.enter()?;
            let expected = lock(&self.sizes).get(&spec).copied();
            let mobile = cfg!(target_os = "android");
            let minimum = opening_floor(spec.min_free, mobile);
            self.make_room(expected.unwrap_or(UNKNOWN_VRAM).max(minimum), mobile);
            if minimum > 0 && self.loader.gpu.free() < minimum {
                return Err(
                    Error::new(ErrorKind::Busy, "not enough memory to open the network")
                        .key("error-gpu-memory"),
                );
            }
            attempt()
        };
        while outcome.as_ref().is_err_and(is_memory) {
            ctl.check()?;
            let _inside = self.loader.gate.enter()?;
            if !self.evict() {
                break;
            }
            outcome = attempt();
        }
        let (session, vram, opening) = outcome.map_err(|e| {
            if is_memory(&e) {
                e.key("error-gpu-memory")
            } else {
                e
            }
        })?;
        tracing::info!(
            model = %spec.file.file_name().unwrap_or_default().display(),
            provider = %spec.provider,
            dimensions = ?spec.dimensions,
            ms = opening.as_millis(),
            vram_mib = vram >> 20,
            "session opened"
        );
        let resident = Arc::new(Resident {
            io_half: io_half(&session),
            session: Mutex::new(session),
            vram,
            used: AtomicU64::new(self.tick()),
            opening,
            spec,
        });
        if keep {
            return self.keep(resident, ctl);
        }
        if resident.spec.provider == Provider::Directml {
            let mut trials = lock(&self.trials);
            trials.retain(|trial| trial.strong_count() > 0);
            trials.push(Arc::downgrade(&resident));
        }
        ctl.check()?;
        Ok(resident)
    }
    fn keep(&self, resident: Arc<Resident>, ctl: &Ctl) -> Result<Arc<Resident>> {
        // The page can turn while the driver works. Keep the session for
        // the next page unless another opening has already finished.
        let mut residents = lock(&self.residents);
        if let Some(found) = residents.get(&resident.spec) {
            ctl.check()?;
            return Ok(found.clone());
        }
        residents.insert(resident.spec.clone(), resident.clone());
        drop(residents);
        lock(&self.sizes).insert(resident.spec.clone(), resident.vram);
        Gauge::SessionsOpen.add(1);
        ctl.check()?;
        Ok(resident)
    }
}

/// On a phone an opening competes with the window and Android itself.
fn opening_floor(network: u64, mobile: bool) -> u64 {
    if mobile {
        network.max(384 << 20)
    } else {
        network
    }
}

/// The driver stopped accepting work, independently of the network or tile.
pub(crate) fn device_lost(e: &Error) -> bool {
    if e.kind() != ErrorKind::Gpu {
        return false;
    }
    let text = e.detail().to_ascii_lowercase();
    [
        "device_lost",
        "device lost",
        "device is lost",
        "[device] is lost",
        "device_removed",
        "device_reset",
        "device_hung",
        "887a0005",
        "887a0006",
        "887a0007",
        "887a0020",
    ]
    .iter()
    .any(|m| text.contains(m))
}

/// The card refused an allocation.
pub(crate) fn is_memory(e: &Error) -> bool {
    if e.kind() != ErrorKind::Gpu {
        return false;
    }
    let text = e.detail().to_ascii_lowercase();
    [
        "out of memory",
        "out_of_memory",
        "outofmemory",
        "out_of_device_memory",
        "out_of_host_memory",
        "failed to allocate",
        "not enough memory",
        "8007000e",
        "memory allocation",
    ]
    .iter()
    .any(|m| text.contains(m))
}

/// Dimensions come from the file. Check both the number of elements and the
/// allocation in bytes before filling the buffer.
fn warm_input<T: Copy>(shape: &[i64], zero: T) -> Result<(Vec<i64>, Vec<T>)> {
    let count = shape
        .iter()
        .try_fold(1usize, |n, &d| n.checked_mul(usize::try_from(d).ok()?))
        .or_kind(ErrorKind::Unsupported, "invalid input size for warm-up")?;
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .or_kind(ErrorKind::Gpu, "allocating warm-up input")?;
    values.resize(count, zero);
    Ok((shape.to_vec(), values))
}

/// Run once on zeros when every shape is known.
fn warm(session: &mut Session, spec: &SessionSpec) -> Result<()> {
    let Some(shapes) = &spec.shapes else {
        return Ok(());
    };
    let mut inputs: Vec<(String, SessionInputValue<'static>)> = Vec::new();
    for (name, shape) in shapes {
        let Some(port) = session.inputs().iter().find(|i| i.name() == name) else {
            return Ok(());
        };
        let element = port.dtype().tensor_type().map(Element::from);
        let value = match element {
            Some(Element::F16) => {
                OrtTensor::from_array(warm_input(shape, f16::ZERO)?).map(|t| t.into_dyn())
            }
            Some(Element::F32) => {
                OrtTensor::from_array(warm_input(shape, 0f32)?).map(|t| t.into_dyn())
            }
            Some(Element::I64) => {
                OrtTensor::from_array(warm_input(shape, 0i64)?).map(|t| t.into_dyn())
            }
            _ => return Ok(()),
        }
        .map_err(gpu_error)?;
        inputs.push((name.clone(), value.into()));
    }
    session.run(inputs).map_err(gpu_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vulkan_allocation_failures_can_be_retried() {
        for detail in [
            "vkAllocateMemory: VK_ERROR_OUT_OF_DEVICE_MEMORY",
            "VK_ERROR_OUT_OF_HOST_MEMORY",
        ] {
            assert!(is_memory(&Error::new(ErrorKind::Gpu, detail)));
        }
        assert!(!is_memory(&Error::new(
            ErrorKind::Gpu,
            "VK_ERROR_DEVICE_LOST"
        )));
    }

    #[test]
    #[ignore = "needs a GPU, the runtime and the official networks"]
    fn a_page_turn_during_opening_leaves_the_session_for_the_next_page() {
        let bench = crate::gpu_tests::setup();
        let engine = bench.upscaler.engine();
        let ctl = Ctl::new(sumiya_core::Priority::Visible);
        let spec = bench
            .network(crate::gpu_tests::model("detail_SPAN"))
            .spec(crate::gpu_tests::provider(), 256);
        bench.exec.block_on(async {
            engine.prepare(&ctl).await.unwrap();
            let abandoned = Ctl::new(sumiya_core::Priority::Prefetch);
            let result = engine.0.open_with(spec.clone(), &abandoned, true, |spec| {
                let session = engine.loader().open(spec)?;
                abandoned.cancel.cancel();
                Ok(session)
            });
            assert!(result.is_err_and(|e| e.is_cancelled()));
            let kept = lock(&engine.0.residents)
                .get(&spec)
                .cloned()
                .expect("finished opening");
            let next = engine.session(&spec, &ctl).await.unwrap();
            assert!(Arc::ptr_eq(&kept, &next));
        });
    }

    #[test]
    #[ignore = "needs a GPU, the runtime and the official networks"]
    fn phone_reuses_the_three_reading_stages_between_pages() {
        let bench = crate::gpu_tests::setup();
        let engine = bench.upscaler.engine();
        let ctl = Ctl::new(sumiya_core::Priority::Visible);
        let net = bench.network(crate::gpu_tests::model("detail_SPAN"));
        let specs = [160, 192, 256].map(|size| net.spec(crate::gpu_tests::provider(), size));
        bench.exec.block_on(async {
            let mut first = Vec::new();
            for spec in &specs {
                engine.0.make_room(0, true);
                let session = engine.session(spec, &ctl).await.unwrap();
                first.push(Arc::downgrade(&session));
            }
            engine.0.make_room(0, true);
            for (spec, original) in specs.iter().zip(&first) {
                let on_next_page = engine.session(spec, &ctl).await.unwrap();
                assert!(
                    original
                        .upgrade()
                        .is_some_and(|s| Arc::ptr_eq(&s, &on_next_page))
                );
            }
        });
    }

    #[test]
    fn warm_up_checks_dimensions_and_byte_size() {
        let (_, values) = warm_input(&[1, 3, 2, 2], f16::ZERO).unwrap();
        assert_eq!(values, [f16::ZERO; 12]);
        assert!(warm_input(&[-1, -1], 0f32).is_err());
        assert!(warm_input(&[i64::MAX, 3], 0f32).is_err());
        assert!(warm_input(&[i64::MAX / 2], 0i64).is_err());
    }
}
