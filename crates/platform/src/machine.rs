//! Memory, processor, graphics adapters, screens.
use crate::os;
use serde::Serialize;
use sumiya_cache::MachineMemory;
use sumiya_core::Result;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Cpu {
    pub name: String,
    pub cores: usize,
    pub threads: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Adapter {
    pub name: String,
    /// PCI vendor: `0x10de` NVIDIA, `0x1002` AMD, `0x8086` Intel.
    pub vendor: u32,
    pub device: u32,
    /// Identifies the adapter until the computer restarts.
    pub luid: i64,
    /// Bytes of its own memory. Little or none when it shares that of the processor.
    pub dedicated: u64,
    /// Bytes of system memory it may borrow.
    pub shared: u64,
    /// Bytes the system lets this process use now; shrinks when other programs need them.
    pub budget: u64,
    /// Bytes this process uses now.
    pub used: u64,
    pub software: bool,
}
impl Adapter {
    /// Bytes it can work with: its own, or those it shares with the processor.
    pub fn memory(&self) -> u64 {
        self.dedicated.max(self.budget)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Display {
    /// `\\.\DISPLAY1`, `eDP-1`
    pub device: String,
    pub adapter: String,
    pub x: i32,
    pub y: i32,
    /// Physical pixels.
    pub width: u32,
    pub height: u32,
    /// Zero when unknown.
    pub refresh_hz: u32,
    /// 1.5 for 150 %.
    pub scale: f32,
    pub primary: bool,
    pub bits: u32,
    /// HDR is switched on, not merely possible.
    pub hdr: bool,
    pub peak_nits: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ProcessMemory {
    /// Bytes in physical memory, shared libraries included.
    pub working_set: u64,
    /// Bytes nobody else can use.
    pub private: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Machine {
    pub cpu: Cpu,
    pub memory: MachineMemory,
    pub adapters: Vec<Adapter>,
    pub displays: Vec<Display>,
}

pub fn cpu() -> Cpu {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    Cpu {
        name: os::machine::cpu_name().unwrap_or_default(),
        cores: os::machine::physical_cores().unwrap_or(threads),
        threads,
    }
}

/// Everything at once, for the diagnostics panel.
pub fn machine() -> Result<Machine> {
    let (adapters, displays) = os::machine::graphics()?;
    Ok(Machine {
        cpu: cpu(),
        memory: with_adapters(&adapters)?,
        adapters,
        displays,
    })
}

/// Bytes of memory installed and free. Cheap, unlike asking for the graphics cards too.
pub fn system_memory() -> Result<(u64, u64)> {
    os::machine::memory()
}
/// What the cache budgets need. The video memory is that of the adapter with the most.
pub fn memory() -> Result<MachineMemory> {
    // A machine without a usable adapter still has memory to share out.
    let adapters = os::machine::graphics().map_or_else(|_| Vec::new(), |(a, _)| a);
    with_adapters(&adapters)
}
fn with_adapters(adapters: &[Adapter]) -> Result<MachineMemory> {
    let (ram_total, ram_free) = os::machine::memory()?;
    let best = adapters
        .iter()
        .filter(|a| !a.software)
        .max_by_key(|a| (a.dedicated, a.budget));
    Ok(MachineMemory {
        ram_total,
        ram_free,
        vram_total: best.map_or(0, |a| a.dedicated),
        // Shared heaps already count towards system RAM, not dedicated VRAM.
        vram_free: best.map_or(0, |a| a.budget.saturating_sub(a.used).min(a.dedicated)),
    })
}

pub fn process_memory() -> ProcessMemory {
    os::machine::process_memory()
        .map(|(working_set, private)| ProcessMemory {
            working_set,
            private,
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machine_makes_sense() {
        let started = std::time::Instant::now();
        let m = machine().unwrap();
        println!("{m:#?} in {:?}", started.elapsed());
        assert!(!m.cpu.name.is_empty());
        assert!(m.cpu.cores >= 1 && m.cpu.cores <= m.cpu.threads);
        assert!(m.memory.ram_free <= m.memory.ram_total && m.memory.ram_total > 1 << 30);
        assert!(m.memory.vram_free <= m.memory.vram_total);
        for d in &m.displays {
            assert!(d.width > 0 && d.height > 0 && d.scale >= 1.);
        }
        assert!(m.displays.is_empty() || m.displays.iter().filter(|d| d.primary).count() == 1);
        let p = process_memory();
        assert!(p.working_set > 0 && p.private > 0);
    }
}
