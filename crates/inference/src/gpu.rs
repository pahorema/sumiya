//! Which graphics card there is and how much of its memory this process may still take.
#[cfg_attr(windows, path = "gpu/dxgi.rs")]
#[cfg_attr(not(windows), path = "gpu/vulkan.rs")]
mod card;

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

/// What the system says about a card.
struct Description {
    name: String,
    vendor: Vendor,
    /// Bytes it works in: its own, or those it may take of the computer's.
    memory: u64,
    driver: String,
    /// It has the driver of NVIDIA, which CUDA needs. Linux has another one as well.
    cuda: bool,
    /// It calculates with 16 bits as well. DirectML takes care of that itself.
    halves: bool,
}
#[derive(Clone, Copy)]
struct Memory {
    budget: u64,
    used: u64,
}
impl Memory {
    fn free(&self) -> u64 {
        self.budget.saturating_sub(self.used)
    }
}

/// The card inference uses: the one the system calls the fastest.
pub struct Gpu {
    adapter: card::Adapter,
    fixed: GpuInfo,
    memory: Mutex<Option<(Instant, Memory)>>,
    compute: OnceLock<Option<(u32, u32)>>,
}
/// Memory changes slowly compared with the time a tile takes.
const FRESH: Duration = Duration::from_millis(200);

impl Gpu {
    pub fn discover() -> Result<Self> {
        let (adapter, desc) = card::fastest()
            .or_kind(ErrorKind::Gpu, "listing graphics cards")
            .and_then(|found| found.or_kind(ErrorKind::Gpu, "no card with DirectX 12 or Vulkan"))
            .map_err(|e| e.key("error-gpu-none"))?;
        Ok(Self {
            fixed: GpuInfo {
                name: desc.name,
                vendor: desc.vendor,
                vram_total: desc.memory,
                vram_free: 0,
                halves: desc.halves,
                driver: desc.driver,
                cuda: desc.cuda,
                compute: None,
            },
            adapter,
            memory: Mutex::new(None),
            compute: OnceLock::new(),
        })
    }

    fn memory(&self) -> Memory {
        let mut last = self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, memory)) = *last
            && at.elapsed() < FRESH
        {
            return memory;
        }
        let memory = self.adapter.memory().unwrap_or(Memory {
            budget: self.fixed.vram_total,
            used: 0,
        });
        Gauge::GpuFreeMib.set((memory.free() >> 20) as i64);
        *last = Some((Instant::now(), memory));
        memory
    }
    /// Bytes this process can still allocate before the system starts moving its memory
    /// out of the card. Takes other programs into account.
    pub fn free(&self) -> u64 {
        self.memory().free()
    }
    pub fn halves(&self) -> bool {
        self.fixed.halves
    }
    /// Bytes this process uses on the card right now.
    pub fn used(&self) -> u64 {
        *self.memory.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.memory().used
    }
    /// Whether libraries made for CUDA can work with it.
    pub fn has_cuda(&self) -> bool {
        self.fixed.cuda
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
        *self
            .compute
            .get_or_init(|| self.fixed.cuda.then(nvidia_compute).flatten())
    }
    /// Identifies what measurements depend on.
    pub fn identity(&self) -> String {
        format!("{} · {}", self.fixed.name, self.fixed.driver)
    }
}

/// NVIDIA writes its own version in the last five digits of the Windows one:
/// 32.0.16.2147 is 621.47.
#[cfg(any(windows, test))]
fn windows_driver(vendor: Vendor, version: [u16; 4]) -> String {
    let [a, b, c, d] = version;
    if vendor == Vendor::Nvidia {
        let digits = (u32::from(c) % 10) * 10_000 + u32::from(d);
        return format!("{}.{:02}", digits / 100, digits % 100);
    }
    format!("{a}.{b}.{c}.{d}")
}
/// `621.47` as `(621, 47)`, for comparisons. `580.95.05` of Linux as `(580, 95)`.
pub fn driver_number(driver: &str) -> (u32, u32) {
    let mut parts = driver.split('.').map(|p| p.parse().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
}

/// The tool that comes with the driver of NVIDIA.
fn nvidia_smi() -> Option<Command> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot")?);
        let mut command = Command::new(system.join("System32").join("nvidia-smi.exe"));
        command.creation_flags(NO_WINDOW);
        Some(command)
    }
    #[cfg(not(windows))]
    Some(Command::new("nvidia-smi"))
}
fn nvidia_compute() -> Option<(u32, u32)> {
    let mut child = nvidia_smi()?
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
    // With several cards the most capable one is also the one the system prefers.
    String::from_utf8(output.stdout)
        .ok()?
        .lines()
        .filter_map(|line| {
            let (major, minor) = line.trim().split_once('.')?;
            Some((major.parse().ok()?, minor.parse().ok()?))
        })
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_versions() {
        assert_eq!(windows_driver(Vendor::Nvidia, [32, 0, 16, 2147]), "621.47");
        assert_eq!(windows_driver(Vendor::Nvidia, [32, 0, 15, 8088]), "580.88");
        assert_eq!(windows_driver(Vendor::Amd, [32, 0, 11, 5]), "32.0.11.5");
        assert_eq!(driver_number("621.47"), (621, 47));
        assert!(driver_number("580.65") < (580, 88));
        assert_eq!(driver_number("580.95.05"), (580, 95));
        assert_eq!(driver_number("Mesa 26.3.1"), (0, 3));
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
