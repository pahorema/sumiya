//! Loading ONNX Runtime and opening sessions. Every session refuses the processor: a
//! network that does not fit on the graphics card entirely is an error, never a
//! slower success.
//!
//! What was measured on a GeForce RTX 5070 and left out, so that nobody tries it again
//! without a reason:
//! - Sessions for any size (minimum, usual and maximum shape): one graph for all pages,
//!   but the gray and the large colour networks run a quarter slower than with one
//!   exact shape, and every new shape costs its own compilation.
//! - CUDA graphs, on both NVIDIA providers, and keeping the context memory of
//!   TensorRT-RTX between runs: within the noise.
//! - Batches: the official files fix the first dimension at 1.
//! - Page-locked buffers: with ort 2.0.0-rc.15 the memory description of TensorRT-RTX
//!   cannot be copied, and the CUDA provider ends the process.
//! - The kernel cache of TensorRT-RTX alone: it does not hold the graph, so opening
//!   still takes seconds. Together with the compiled graph it takes half a second.
use crate::{
    gpu::{Gpu, driver_number},
    precision,
};
use ort::{
    compiler::ModelCompiler,
    environment::Environment,
    ep,
    session::{Session, builder::SessionBuilder},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::UNIX_EPOCH,
};
use sumiya_cache::DiskCache;
use sumiya_core::{
    ContentHash, Context, Error, ErrorKind, Paths, Provider, Result, bail, digest, ensure,
};
use sumiya_database::Database;

/// Where the libraries are. Whoever installs them says so; nothing is searched here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OrtRuntime {
    /// The general build of ONNX Runtime, able to host the two NVIDIA providers.
    pub ort_dll: Option<PathBuf>,
    /// Folder of the TensorRT-RTX provider.
    pub rtx_dir: Option<PathBuf>,
    /// Folder of the CUDA provider, with cuBLAS and NVRTC.
    pub cuda_dir: Option<PathBuf>,
    /// Folder of the cuDNN libraries, which the CUDA provider needs.
    pub cudnn_dir: Option<PathBuf>,
    pub directml: Option<DirectMl>,
    /// Folder of the WebGPU plugin. On Android it is built into `ort_dll`.
    pub webgpu_dir: Option<PathBuf>,
}
/// The build of ONNX Runtime with DirectML inside. It can host the NVIDIA providers as
/// well, so where it is present it is the one that gets loaded, and one provider can
/// take over from another without a restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectMl {
    pub ort_dll: PathBuf,
    pub directml_dll: PathBuf,
}
impl OrtRuntime {
    fn has(&self, provider: Provider, android: bool) -> bool {
        if android {
            return provider == Provider::Webgpu && self.ort_dll.is_some();
        }
        match provider {
            Provider::Auto => false,
            Provider::Rtx => self.rtx_dir.is_some(),
            Provider::Cuda => self.cuda_dir.is_some() && self.cudnn_dir.is_some(),
            Provider::Directml => self.directml.is_some(),
            Provider::Webgpu => self.webgpu_dir.is_some(),
        }
    }
    fn library(&self, android: bool) -> Result<&PathBuf> {
        let path = self
            .directml
            .as_ref()
            .map(|d| &d.ort_dll)
            .or(self.ort_dll.as_ref())
            .ok_or_else(|| {
                Error::new(ErrorKind::Component, "ONNX Runtime is not installed")
                    .key("error-gpu-component")
                    .arg("provider", "ONNX Runtime")
            })?;
        if android {
            let file = path.symlink_metadata()?;
            if !file.is_file() || !file.permissions().readonly() || file.len() == 0 {
                return Err(
                    Error::new(ErrorKind::Integrity, "refusing an unsafe Android library")
                        .key("error-gpu-writable"),
                );
            }
        }
        Ok(path)
    }

    /// The layout `xtask setup` makes, for tests and examples.
    #[doc(hidden)]
    pub fn in_folder(root: &Path) -> Self {
        let there = |name: &str| Some(root.join(name)).filter(|path| path.exists());
        if cfg!(target_os = "android") {
            Self {
                ort_dll: there("webgpu/libonnxruntime.so"),
                ..Self::default()
            }
        } else if cfg!(windows) {
            Self {
                ort_dll: there("onnxruntime-win-x64-1.31.1/lib/onnxruntime.dll"),
                rtx_dir: there("TensorRT-RTX-EP-ABI-v0.5.1-cu13"),
                cuda_dir: there("cuda"),
                cudnn_dir: there("cudnn-windows-x86_64-9.15.1.9_cuda13-archive/bin"),
                directml: there("dml/onnxruntime.dll").map(|ort_dll| DirectMl {
                    ort_dll,
                    directml_dll: root.join("dml/DirectML.dll"),
                }),
                webgpu_dir: None,
            }
        } else {
            Self {
                ort_dll: there("onnxruntime/libonnxruntime.so.1"),
                rtx_dir: there("tensorrt-rtx"),
                cuda_dir: there("cuda"),
                cudnn_dir: there("cudnn"),
                directml: None,
                webgpu_dir: there("webgpu"),
            }
        }
    }
    /// ONNX Runtime looks for relative paths beside its own library.
    fn absolute(mut self) -> Self {
        let fix = |path: &mut PathBuf| {
            if let Ok(full) = std::path::absolute(&*path) {
                *path = full;
            }
        };
        [
            &mut self.ort_dll,
            &mut self.rtx_dir,
            &mut self.cuda_dir,
            &mut self.cudnn_dir,
            &mut self.webgpu_dir,
        ]
        .into_iter()
        .flatten()
        .for_each(fix);
        if let Some(d) = &mut self.directml {
            fix(&mut d.ort_dll);
            fix(&mut d.directml_dll);
        }
        self
    }
}

/// In the order they are tried when nothing has been measured. On the card used for
/// docs/BENCHMARKS.md DirectML opens and runs these networks faster than CUDA.
/// WebGPU is what every card on Linux has, and DirectML is not there.
#[cfg(not(target_os = "android"))]
pub(crate) const PROVIDERS: [Provider; 4] = [
    Provider::Rtx,
    Provider::Directml,
    Provider::Webgpu,
    Provider::Cuda,
];
#[cfg(target_os = "android")]
pub(crate) const PROVIDERS: [Provider; 1] = [Provider::Webgpu];

/// The oldest driver and the oldest cards TensorRT-RTX 0.5 accepts.
const RTX_DRIVER: (u32, u32) = if cfg!(windows) { (580, 88) } else { (580, 65) };
const RTX_COMPUTE: (u32, u32) = (8, 6);

/// ONNX Runtime allows one environment per process and cannot be unloaded.
struct Process {
    environment: Environment,
    dll: PathBuf,
    /// Registered providers cannot be unloaded. A failed installation can be repaired.
    added: std::collections::HashSet<Provider>,
}
static PROCESS: Mutex<Option<Process>> = Mutex::new(None);

fn process() -> MutexGuard<'static, Option<Process>> {
    PROCESS.lock().unwrap_or_else(PoisonError::into_inner)
}
pub(crate) fn gpu_error<R>(e: ort::Error<R>) -> Error {
    failure(e.message())
}

fn failure(detail: &str) -> Error {
    let detail = detail.to_owned();
    if detail.contains("fallback to CPU EP has been explicitly disabled") {
        Error::new(ErrorKind::Unsupported, detail).key("error-gpu-partial")
    } else if detail.contains("Failed to get a WebGPU adapter") {
        Error::new(ErrorKind::Component, detail).key("error-gpu-none")
    } else {
        Error::new(ErrorKind::Gpu, detail)
    }
}

/// Everything a session depends on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SessionSpec {
    pub file: PathBuf,
    pub sha: ContentHash,
    pub provider: Provider,
    /// Values for the dimensions the file leaves open, by name.
    pub dimensions: Vec<(String, i64)>,
    /// The complete shape of every input, when all of them are known.
    pub shapes: Option<Vec<(String, Vec<i64>)>>,
    pub min_free: u64,
}

pub(crate) struct Loader {
    runtime: Mutex<OrtRuntime>,
    pub gpu: Gpu,
    /// The card calculates with 16 bits. Tests turn it off.
    pub halves: AtomicBool,
    /// Graphs already compiled for this card by TensorRT-RTX.
    compiled: DiskCache,
    kernels: PathBuf,
    pub gate: crate::gate::Gate,
}
/// A compiled graph contains the weights, so it is about as large as its network.
const COMPILED_LIMIT: u64 = 3 << 30;
/// Larger networks are opened from their own file: a second copy costs too much, on the disk
/// or in memory.
const COMPILED_MODEL_LIMIT: u64 = 768 << 20;

impl Loader {
    pub fn new(db: Database, paths: &Paths, runtime: OrtRuntime, gpu: Gpu) -> Self {
        let folder = paths.engines();
        Self {
            runtime: Mutex::new(runtime.absolute()),
            halves: AtomicBool::new(gpu.halves()),
            gpu,
            compiled: DiskCache::new(db, "engine", folder.join("graphs"), "onnx", COMPILED_LIMIT),
            kernels: folder.join("kernels"),
            gate: Default::default(),
        }
    }
    pub fn runtime(&self) -> OrtRuntime {
        self.runtime
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    /// Libraries were installed or removed. What the process already loaded stays.
    pub fn set_runtime(&self, runtime: OrtRuntime) {
        *self.runtime.lock().unwrap_or_else(PoisonError::into_inner) = runtime.absolute();
    }

    /// Whether a provider can work here, and if not, why.
    pub fn check(&self, provider: Provider) -> Result<()> {
        let runtime = self.runtime();
        if !runtime.has(provider, cfg!(target_os = "android")) {
            return Err(
                Error::new(ErrorKind::Component, format!("{provider} is not installed"))
                    .key("error-gpu-component")
                    .arg("provider", provider.title()),
            );
        }
        if matches!(provider, Provider::Directml | Provider::Webgpu) {
            return Ok(());
        }
        let refuse = |detail: String| {
            Err(Error::new(ErrorKind::Unsupported, detail)
                .key("error-gpu-provider")
                .arg("provider", provider.title()))
        };
        if !self.gpu.has_cuda() {
            return refuse(format!(
                "{provider} needs an NVIDIA card and NVIDIA's driver"
            ));
        }
        if provider == Provider::Rtx {
            if driver_number(self.gpu.driver()) < RTX_DRIVER {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    format!("driver {} is too old", self.gpu.driver()),
                )
                .key("error-gpu-driver")
                .arg("driver", self.gpu.driver())
                .arg("needed", format!("{}.{:02}", RTX_DRIVER.0, RTX_DRIVER.1)));
            }
            if self.gpu.compute().is_some_and(|c| c < RTX_COMPUTE) {
                return refuse("TensorRT-RTX needs a GeForce RTX 30 or newer".into());
            }
        }
        Ok(())
    }
    /// The providers that can be tried, best guess first.
    pub fn providers(&self) -> Vec<Provider> {
        PROVIDERS
            .into_iter()
            .filter(|p| self.check(*p).is_ok())
            .collect()
    }

    /// Changes whenever a measurement or a remembered failure stops being valid.
    pub fn identity(&self) -> String {
        let runtime = self.runtime();
        let files = [
            runtime
                .directml
                .as_ref()
                .map(|d| d.ort_dll.clone())
                .or(runtime.ort_dll),
            runtime.rtx_dir.map(|d| d.join(RTX_PLUGIN)),
            runtime.cuda_dir.map(|d| d.join(CUDA_PLUGIN)),
            runtime.webgpu_dir.map(|d| d.join(WEBGPU_PLUGIN)),
        ];
        let stamp: Vec<String> = files.iter().flatten().map(|f| stamp(f)).collect();
        format!(
            "{} · {}",
            self.gpu.identity(),
            &digest(stamp.join("|").as_bytes())[..12]
        )
    }

    fn environment(&self) -> Result<Environment> {
        let runtime = self.runtime();
        let mut process = process();
        let wanted = runtime.library(cfg!(target_os = "android"))?;
        if let Some(loaded) = &*process {
            if &loaded.dll != wanted {
                tracing::debug!(loaded = %loaded.dll.display(), wanted = %wanted.display(), "ONNX Runtime stays as loaded until a restart");
            }
            return Ok(loaded.environment.clone());
        }
        ensure!(
            wanted.is_file(),
            Component,
            "{} is missing",
            wanted.display()
        );
        if let Some(d) = &runtime.directml {
            preload(&d.directml_dll)?;
        }
        let environment = ort::init_from(wanted)
            .or_kind(ErrorKind::Gpu, "loading ONNX Runtime")?
            .with_telemetry(false)
            .with_logger(Arc::new(|level, category, _, place, message| {
                use ort::logging::LogLevel as L;
                match level {
                    L::Fatal | L::Error => {
                        tracing::warn!(target: "onnxruntime", category, place, "{message}");
                    }
                    L::Warning => {
                        tracing::debug!(target: "onnxruntime", category, place, "{message}");
                    }
                    _ => tracing::trace!(target: "onnxruntime", category, place, "{message}"),
                }
            }))
            .build()
            .map_err(gpu_error)?;
        environment.set_log_level(ort::logging::LogLevel::Warning);
        tracing::info!(dll = %wanted.display(), "ONNX Runtime loaded");
        *process = Some(Process {
            environment: environment.clone(),
            dll: wanted.clone(),
            added: Default::default(),
        });
        Ok(environment)
    }

    /// Load a provider that lives in its own library, once.
    fn add(&self, environment: &Environment, provider: Provider) -> Result<()> {
        let runtime = self.runtime();
        let mut process = process();
        let process = process
            .as_mut()
            .or_kind(ErrorKind::Internal, "ONNX Runtime was not loaded")?;
        if process.added.contains(&provider) {
            return Ok(());
        }
        let load = || -> Result<()> {
            let missing = || Error::new(ErrorKind::Component, format!("{provider} is missing"));
            match provider {
                Provider::Rtx => {
                    let dir = runtime.rtx_dir.ok_or_else(missing)?;
                    for name in RTX_LIBRARIES {
                        preload(&dir.join(name))?;
                    }
                    environment
                        .register_ep_library("NVRTX", dir.join(RTX_PLUGIN))
                        .map_err(gpu_error)
                }
                Provider::Cuda => {
                    let dir = runtime.cuda_dir.ok_or_else(missing)?;
                    let cudnn = runtime.cudnn_dir.ok_or_else(missing)?;
                    for name in CUDA_LIBRARIES {
                        preload(&dir.join(name))?;
                    }
                    for name in CUDNN_LIBRARIES {
                        preload(&cudnn.join(name))?;
                    }
                    environment
                        .register_ep_library("CUDA", dir.join(CUDA_PLUGIN))
                        .map_err(gpu_error)
                }
                Provider::Webgpu => {
                    let dir = runtime.webgpu_dir.ok_or_else(missing)?;
                    environment
                        .register_ep_library("WebGPU", dir.join(WEBGPU_PLUGIN))
                        .map_err(gpu_error)
                }
                Provider::Auto | Provider::Directml => Ok(()),
            }
        };
        load().map_err(|e| e.context(format!("loading {provider}")))?;
        process.added.insert(provider);
        Ok(())
    }

    /// The caller holds the driver gate through opening and the first run.
    pub fn open(&self, spec: &SessionSpec) -> Result<Session> {
        self.check(spec.provider)?;
        let environment = self.environment()?;
        if !cfg!(target_os = "android") {
            self.add(&environment, spec.provider)?;
        }
        let options = self.options(&environment, spec)?;
        let small = spec.file.metadata()?.len() <= COMPILED_MODEL_LIMIT;
        if spec.provider == Provider::Webgpu
            && small
            && let Some(changed) =
                precision::for_webgpu(&std::fs::read(&spec.file)?, self.halves.load(Relaxed))?
        {
            return options
                .clone()
                .commit_from_memory(&changed)
                .map_err(gpu_error);
        }
        if spec.provider != Provider::Rtx || spec.shapes.is_none() || !small {
            return options
                .clone()
                .commit_from_file(&spec.file)
                .map_err(gpu_error);
        }
        let key = self.compiled_key(spec);
        if let Some(file) = self.compiled.get(&key)? {
            match options.clone().commit_from_file(&file) {
                Ok(session) => return Ok(session),
                Err(e) => {
                    let e = gpu_error(e);
                    // Recompiling the same graph needs even more memory. Let the caller
                    // release idle sessions before trying again.
                    if crate::sessions::is_memory(&e) {
                        return Err(e);
                    }
                    tracing::warn!("a compiled graph no longer opens, making it again: {e}");
                }
            }
        }
        let graph = ModelCompiler::new(options.clone())
            .and_then(|c| c.with_model_from_file(&spec.file))
            .and_then(ModelCompiler::with_embed_ep_context)
            .and_then(|c| c.compile_to_buffer())
            .map_err(gpu_error)?;
        let saved = self.compiled.put(&key, &graph);
        if let Err(e) = self.compiled.trim() {
            tracing::warn!("trimming compiled graphs: {e:#}");
        }
        match saved {
            Ok(file) => {
                drop(graph);
                options.clone().commit_from_file(file)
            }
            Err(e) => {
                // The session does not depend on the copy for next time.
                tracing::warn!("saving a compiled graph: {e:#}");
                options.clone().commit_from_memory(&graph)
            }
        }
        .map_err(gpu_error)
    }
    /// Whether opening `spec` skips the long compilation.
    pub fn is_compiled(&self, spec: &SessionSpec) -> bool {
        spec.provider != Provider::Rtx
            || self
                .compiled
                .dir()
                .join(format!("{}.onnx", self.compiled_key(spec)))
                .is_file()
    }
    fn compiled_key(&self, spec: &SessionSpec) -> String {
        let shapes = format!("{:?}{:?}", spec.shapes, spec.dimensions);
        ContentHash::of_parts([
            b"graph-1".as_slice(),
            spec.sha.bytes(),
            self.identity().as_bytes(),
            shapes.as_bytes(),
        ])
        .to_string()
    }

    fn options(&self, environment: &Environment, spec: &SessionSpec) -> Result<SessionBuilder> {
        let mut builder = Session::builder(environment)
            .map_err(gpu_error)?
            .with_disable_cpu_fallback()
            .map_err(gpu_error)?
            // All the work happens on the card; idle helper threads would only spin.
            .with_intra_threads(1)
            .map_err(gpu_error)?
            .with_intra_op_spinning(false)
            .map_err(gpu_error)?;
        // Fixing the dimensions lets the runtime compute shapes ahead of time. Without
        // it some shape arithmetic would need the processor and the session is refused.
        // TensorRT-RTX wants the same facts as profiles instead.
        if spec.provider != Provider::Rtx {
            for (name, value) in &spec.dimensions {
                builder = builder
                    .with_dimension_override(name, *value)
                    .map_err(gpu_error)?;
            }
        }
        if spec.provider == Provider::Directml {
            return builder
                .with_parallel_execution(false)
                .map_err(gpu_error)?
                .with_memory_pattern(false)
                .map_err(gpu_error)?
                .with_execution_providers([ep::DirectML::default()
                    .with_device_filter(ep::directml::DeviceFilter::Gpu)
                    .with_performance_preference(
                        ep::directml::PerformancePreference::HighPerformance,
                    )
                    .build()
                    .error_on_failure()])
                .map_err(gpu_error);
        }
        #[cfg(target_os = "android")]
        if spec.provider == Provider::Webgpu {
            use ep::ArbitrarilyConfigurableExecutionProvider;
            // Android's built-in provider asks Dawn for the card instead of looking on PCI.
            let webgpu = ep::WebGPU::default()
                .with_dawn_backend_type(ep::webgpu::DawnBackendType::Vulkan)
                .with_arbitrary_config("powerPreference", "high-performance")
                .with_arbitrary_config("enableMatmulFp32Accumulation", "1")
                .with_arbitrary_config("enableInt64", "1")
                .with_arbitrary_config("sessionBufferPoolGenerations", "1");
            return builder
                .with_execution_providers([webgpu.build().error_on_failure()])
                .map_err(gpu_error);
        }
        let wanted = match spec.provider {
            Provider::Rtx => "rtx",
            Provider::Cuda => "cuda",
            Provider::Webgpu => "webgpu",
            other => bail!(Internal, "{other} has no device"),
        };
        let device = environment
            .devices()
            .find(|d| {
                d.ep()
                    .is_ok_and(|name| name.to_ascii_lowercase().contains(wanted))
            })
            // The system can still list a card after a driver crash. This is not a
            // failure of any model or tile size, and another provider may work.
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::Component,
                    format!("{} found no usable card", spec.provider),
                )
                .key("error-gpu-none")
            })?;
        let prefix = device.ep().map_err(gpu_error)?.to_owned();
        let mut settings: Vec<(String, String)> = Vec::new();
        let mut set = |key: &str, value: String| settings.push((format!("{prefix}.{key}"), value));
        if spec.provider == Provider::Cuda {
            // Convolutions run a quarter faster with channels last (docs/BENCHMARKS.md).
            set("prefer_nhwc", "1".into());
        } else if spec.provider == Provider::Webgpu {
            // The card `Gpu` describes: the one with memory of its own, where there are two.
            set("powerPreference", "high-performance".into());
            // Attention adds up a product for every pixel of a tile. In half precision a
            // third of the value got lost, and one pixel in five had another colour. This
            // costs the transformers 6 % of their time and the others nothing.
            set("enableMatmulFp32Accumulation", "1".into());
            // Networks that look for things count places in 64 bits. WebGPU has to do that in
            // steps, and does so only when it is told to.
            set("enableInt64", "1".into());
        } else {
            std::fs::create_dir_all(&self.kernels)?;
            set("nv_runtime_cache_path", self.kernels.display().to_string());
            if let Some(shapes) = &spec.shapes {
                let list: Vec<String> = shapes
                    .iter()
                    .map(|(name, shape)| {
                        let sides: Vec<String> = shape.iter().map(i64::to_string).collect();
                        format!("{name}:{}", sides.join("x"))
                    })
                    .collect();
                // Equal bounds mean one exact shape, the fastest kind of engine.
                for bound in ["min", "opt", "max"] {
                    set(&format!("nv_profile_{bound}_shapes"), list.join(";"));
                }
            }
        }
        builder
            .with_devices([device], Some(&settings))
            .map_err(gpu_error)
    }
}

/// The libraries of each provider, in the order they need each other.
#[cfg(windows)]
mod files {
    pub const RTX_PLUGIN: &str = "onnxruntime_providers_nv_tensorrt_rtx.dll";
    pub const RTX_LIBRARIES: [&str; 3] = [
        "tensorrt_rtx_1_8.dll",
        "tensorrt_onnxparser_rtx_1_8.dll",
        "tensorrt_plugins.dll",
    ];
    pub const CUDA_PLUGIN: &str = "onnxruntime_providers_cuda.dll";
    pub const CUDA_LIBRARIES: [&str; 4] = [
        "nvrtc-builtins64_131.dll",
        "nvrtc64_130_0.dll",
        "cublasLt64_13.dll",
        "cublas64_13.dll",
    ];
    pub const CUDNN_LIBRARIES: [&str; 8] = [
        "cudnn64_9.dll",
        "cudnn_graph64_9.dll",
        "cudnn_ops64_9.dll",
        "cudnn_cnn64_9.dll",
        "cudnn_adv64_9.dll",
        "cudnn_heuristic64_9.dll",
        "cudnn_engines_precompiled64_9.dll",
        "cudnn_engines_runtime_compiled64_9.dll",
    ];
    pub const WEBGPU_PLUGIN: &str = "onnxruntime_providers_webgpu.dll";
}
#[cfg(not(windows))]
mod files {
    pub const RTX_PLUGIN: &str = "libonnxruntime_providers_nv_tensorrt_rtx.so";
    pub const RTX_LIBRARIES: [&str; 5] = [
        "libcudart.so.13",
        "libtensorrt_rtx.so.1",
        "libtensorrt_onnxparser_rtx.so.1",
        "libtensorrt_shim.so",
        "libtensorrt_plugins.so",
    ];
    pub const CUDA_PLUGIN: &str = "libonnxruntime_providers_cuda.so";
    pub const CUDA_LIBRARIES: [&str; 5] = [
        "libcudart.so.13",
        "libnvrtc-builtins.so.13.1",
        "libnvrtc.so.13",
        "libcublasLt.so.13",
        "libcublas.so.13",
    ];
    pub const CUDNN_LIBRARIES: [&str; 8] = [
        "libcudnn.so.9",
        "libcudnn_graph.so.9",
        "libcudnn_ops.so.9",
        "libcudnn_cnn.so.9",
        "libcudnn_adv.so.9",
        "libcudnn_heuristic.so.9",
        "libcudnn_engines_precompiled.so.9",
        "libcudnn_engines_runtime_compiled.so.9",
    ];
    pub const WEBGPU_PLUGIN: &str = "libonnxruntime_providers_webgpu.so";
}
use files::*;

/// Loaded by full path, so nothing on the search path can take its place.
fn preload(dll: &Path) -> Result<()> {
    ensure!(dll.is_file(), Component, "{} is missing", dll.display());
    ort::util::preload_dylib(dll).or_kind(
        ErrorKind::Gpu,
        format!("loading {}", dll.file_name().unwrap_or_default().display()),
    )
}
/// Size and time of a library stand for its version.
fn stamp(file: &Path) -> String {
    file.metadata().map_or_else(
        |_| String::new(),
        |m| {
            let time = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            format!("{}-{time}", m.len())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_graph_is_not_a_transient_driver_error() {
        let detail = "This session contains graph nodes that are assigned to the default CPU EP, but fallback to CPU EP has been explicitly disabled by the user.";
        let error = failure(detail);
        assert_eq!(error.kind(), ErrorKind::Unsupported);
        assert_eq!(error.message_key(), "error-gpu-partial");
        assert_eq!(error.detail(), detail);
        assert_eq!(
            failure("Failed to get a WebGPU adapter: no matching devices").message_key(),
            "error-gpu-none"
        );
        assert!(crate::sessions::device_lost(&failure(
            "WebGPU device lost (1)"
        )));
    }

    #[cfg(unix)]
    #[test]
    fn a_restored_library_must_be_read_only_and_not_a_link() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("libonnxruntime.so");
        std::fs::write(&file, b"library").unwrap();
        let mut runtime = OrtRuntime {
            ort_dll: Some(file.clone()),
            ..Default::default()
        };
        assert_eq!(
            runtime.library(true).unwrap_err().message_key(),
            "error-gpu-writable"
        );
        let mut permissions = file.metadata().unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&file, permissions).unwrap();
        assert_eq!(runtime.library(true).unwrap(), &file);
        let link = home.path().join("link.so");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        runtime.ort_dll = Some(link);
        assert_eq!(
            runtime.library(true).unwrap_err().kind(),
            ErrorKind::Integrity
        );
    }

    #[test]
    fn only_android_uses_webgpu_with_the_runtime_alone() {
        let mut runtime = OrtRuntime::default();
        assert!(!runtime.has(Provider::Webgpu, true));
        runtime.ort_dll = Some("libonnxruntime.so".into());
        assert!(runtime.has(Provider::Webgpu, true));
        assert!(!runtime.has(Provider::Webgpu, false));
        runtime.webgpu_dir = Some("webgpu".into());
        runtime.rtx_dir = Some("rtx".into());
        assert!(runtime.has(Provider::Webgpu, false));
        assert!(!runtime.has(Provider::Rtx, true));
    }
}
