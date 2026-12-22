//! Which graphics card there is and how much of its memory this process may still take.
use crate::GpuInfo;
use std::{
    process::{Command, Stdio},
    sync::{Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};
use sumiya_core::{Context, ErrorKind, Result};
use sumiya_diagnostics::Gauge;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize)]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Qualcomm,
    Other,
}
impl Vendor {
    fn from_pci(id: u32) -> Self {
        match id {
            0x10de => Self::Nvidia,
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            0x5143 | 0x4d4f_4351 => Self::Qualcomm,
            _ => Self::Other,
        }
    }
}

/// The card inference uses: the one Windows calls the fastest.
pub struct Gpu {
    adapter: dxgi::Adapter,
    fixed: GpuInfo,
    memory: Mutex<Option<(Instant, dxgi::Memory)>>,
    compute: OnceLock<Option<(u32, u32)>>,
}
/// Memory changes slowly compared with the time a tile takes.
const FRESH: Duration = Duration::from_millis(200);

impl Gpu {
    pub fn discover() -> Result<Self> {
        let (adapter, desc) = dxgi::fastest()
            .or_kind(ErrorKind::Gpu, "listing graphics cards")?
            .or_kind(ErrorKind::Gpu, "no DirectX 12 graphics card")
            .map_err(|e| e.key("error-gpu-none"))?;
        let vendor = Vendor::from_pci(desc.vendor);
        Ok(Self {
            fixed: GpuInfo {
                name: desc.name,
                vendor,
                vram_total: desc.dedicated,
                vram_free: 0,
                driver: driver_name(vendor, desc.driver),
                compute: None,
            },
            adapter,
            memory: Mutex::new(None),
            compute: OnceLock::new(),
        })
    }

    fn memory(&self) -> dxgi::Memory {
        let mut last = self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, memory)) = *last
            && at.elapsed() < FRESH
        {
            return memory;
        }
        let memory = self.adapter.memory().unwrap_or(dxgi::Memory {
            budget: self.fixed.vram_total,
            used: 0,
        });
        Gauge::GpuFreeMib.set((memory.free() >> 20) as i64);
        *last = Some((Instant::now(), memory));
        memory
    }
    /// Bytes this process can still allocate before Windows starts moving its memory
    /// out of the card. Takes other programs into account.
    pub fn free(&self) -> u64 {
        self.memory().free()
    }
    /// Bytes this process uses on the card right now.
    pub fn used(&self) -> u64 {
        *self.memory.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.memory().used
    }
    pub fn vendor(&self) -> Vendor {
        self.fixed.vendor
    }
    pub fn driver(&self) -> &str {
        &self.fixed.driver
    }
    pub fn info(&self) -> GpuInfo {
        GpuInfo {
            vram_free: self.free(),
            compute: self.compute(),
            ..self.fixed.clone()
        }
    }
    /// The CUDA compute capability. Asks `nvidia-smi` the first time, which takes about
    /// a tenth of a second.
    pub fn compute(&self) -> Option<(u32, u32)> {
        *self.compute.get_or_init(|| {
            (self.fixed.vendor == Vendor::Nvidia)
                .then(nvidia_compute)
                .flatten()
        })
    }
    /// Identifies what measurements depend on.
    pub fn identity(&self) -> String {
        format!("{} · {}", self.fixed.name, self.fixed.driver)
    }
}

/// NVIDIA writes its own version in the last five digits of the Windows one:
/// 32.0.16.2147 is 621.47.
fn driver_name(vendor: Vendor, version: [u16; 4]) -> String {
    let [a, b, c, d] = version;
    if vendor == Vendor::Nvidia {
        let digits = (u32::from(c) % 10) * 10_000 + u32::from(d);
        return format!("{}.{:02}", digits / 100, digits % 100);
    }
    format!("{a}.{b}.{c}.{d}")
}
/// `621.47` as `(621, 47)`, for comparisons.
pub(crate) fn driver_number(driver: &str) -> (u32, u32) {
    let mut parts = driver.split('.').map(|p| p.parse().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
}

fn nvidia_compute() -> Option<(u32, u32)> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let tool = std::path::PathBuf::from(std::env::var_os("SystemRoot")?)
        .join("System32")
        .join("nvidia-smi.exe");
    let mut child = Command::new(tool)
        .creation_flags(NO_WINDOW)
        .args(["--query-gpu=compute_cap", "--format=csv,noheader"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // It waits for a driver in trouble, or busy with another program, without an end.
    let start = Instant::now();
    while child.try_wait().ok()?.is_none() {
        if start.elapsed() > Duration::from_secs(3) {
            tracing::warn!("nvidia-smi does not answer");
            let _ = child.kill();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().ok()?;
    // With several cards the most capable one is also the one Windows prefers.
    String::from_utf8(output.stdout)
        .ok()?
        .lines()
        .filter_map(|line| {
            let (major, minor) = line.trim().split_once('.')?;
            Some((major.parse().ok()?, minor.parse().ok()?))
        })
        .max()
}

/// The only place that talks to DXGI.
mod dxgi {
    #![allow(unsafe_code)]
    use windows::{
        Win32::Graphics::Dxgi::{
            CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3,
            IDXGIDevice, IDXGIFactory6,
        },
        core::{Interface, Result},
    };

    pub struct Adapter(IDXGIAdapter3);
    pub struct Description {
        pub name: String,
        pub vendor: u32,
        pub dedicated: u64,
        pub driver: [u16; 4],
    }
    #[derive(Clone, Copy)]
    pub struct Memory {
        pub budget: u64,
        pub used: u64,
    }
    impl Memory {
        pub fn free(&self) -> u64 {
            self.budget.saturating_sub(self.used)
        }
    }

    pub fn fastest() -> Result<Option<(Adapter, Description)>> {
        // SAFETY: a plain COM factory call without arguments to get wrong.
        let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory1() }?;
        for index in 0.. {
            // SAFETY: the factory is alive; an index past the end is reported as an error.
            let found = unsafe {
                factory.EnumAdapterByGpuPreference::<IDXGIAdapter3>(
                    index,
                    DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
                )
            };
            let Ok(adapter) = found else { break };
            // SAFETY: the adapter is alive and returns the description by value.
            let desc = unsafe { adapter.GetDesc1() }?;
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            // SAFETY: the interface identifier is a constant that outlives the call.
            let version =
                unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.unwrap_or(0) as u64;
            let length = desc
                .Description
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(desc.Description.len());
            return Ok(Some((
                Adapter(adapter),
                Description {
                    name: String::from_utf16_lossy(&desc.Description[..length]),
                    vendor: desc.VendorId,
                    dedicated: desc.DedicatedVideoMemory as u64,
                    driver: [48, 32, 16, 0].map(|shift| (version >> shift) as u16),
                },
            )));
        }
        Ok(None)
    }

    impl Adapter {
        pub fn memory(&self) -> Result<Memory> {
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            // SAFETY: `info` is a valid place for the one structure the call fills in.
            unsafe {
                self.0
                    .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &raw mut info)
            }?;
            Ok(Memory {
                budget: info.Budget,
                used: info.CurrentUsage,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_versions() {
        assert_eq!(driver_name(Vendor::Nvidia, [32, 0, 16, 2147]), "621.47");
        assert_eq!(driver_name(Vendor::Nvidia, [32, 0, 15, 8088]), "580.88");
        assert_eq!(driver_name(Vendor::Amd, [32, 0, 11, 5]), "32.0.11.5");
        assert_eq!(driver_number("621.47"), (621, 47));
        assert!(driver_number("580.65") < (580, 88));
    }

    #[test]
    fn sees_this_machine() {
        // A build server may have no card at all; then the error must say so.
        match Gpu::discover() {
            Ok(gpu) => {
                let info = gpu.info();
                assert!(!info.name.is_empty());
                // A card of its own. Others, those of virtual machines too, lend out the
                // memory of the computer and say they have next to none.
                if info.vram_total >= 1 << 30 {
                    assert!(info.vram_free <= info.vram_total * 2);
                }
            }
            Err(e) => assert_eq!(e.message_key(), "error-gpu-none"),
        }
    }
}
