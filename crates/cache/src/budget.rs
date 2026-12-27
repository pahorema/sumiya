//! How much each cache may take on this machine.
use sumiya_core::CacheSettings;

const MIB: u64 = 1 << 20;

/// Measured by the platform layer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct MachineMemory {
    pub ram_total: u64,
    pub ram_free: u64,
    /// Zero when unknown.
    pub vram_total: u64,
    pub vram_free: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Budgets {
    /// Pictures kept by the page engine. Solid archives have their own limits.
    pub ram: u64,
    /// Textures Rune may keep on the GPU.
    pub textures: u64,
    /// Upscaled pages on disk.
    pub results: u64,
    pub covers: u64,
    /// Pages read online and not saved.
    pub online: u64,
}

impl Budgets {
    /// `MANGA_TEXTURE_MIB` overrides the texture budget and `MANGA_CACHE_MIB` the budget
    /// for enhanced pages on disk.
    pub fn new(settings: &CacheSettings, machine: MachineMemory) -> Self {
        let env = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u32>().ok());
        Self::resolve(
            settings,
            machine,
            env("MANGA_TEXTURE_MIB"),
            env("MANGA_CACHE_MIB"),
        )
    }
    fn resolve(
        s: &CacheSettings,
        m: MachineMemory,
        textures: Option<u32>,
        results: Option<u32>,
    ) -> Self {
        let mib = |v: u32| u64::from(v) * MIB;
        // An eighth of the memory, but never more than half of what is free right now.
        // An unknown machine is different from one with no headroom left.
        let ram = if m.ram_total == 0 {
            192 * MIB
        } else {
            (m.ram_total / 8)
                .clamp(192 * MIB, 4096 * MIB)
                .min(m.ram_free / 2)
        };
        let vram = if m.vram_total == 0 {
            384 * MIB
        } else {
            (m.vram_total / 8).clamp(256 * MIB, 2048 * MIB)
        };
        Self {
            ram: s.ram_mib.map_or(ram, |v| mib(v).max(64 * MIB)),
            textures: textures
                .or(s.texture_mib)
                .map_or(vram, mib)
                .clamp(64 * MIB, 8192 * MIB),
            results: results.or(s.results_mib).map_or(4096 * MIB, mib),
            covers: s.covers_mib.map_or(1024 * MIB, mib),
            online: s.online_mib.map_or(2048 * MIB, mib),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_ram_respects_pressure_even_below_the_usual_minimum() {
        let mut settings = CacheSettings::default();
        for free in [0, 40 * MIB, 300 * MIB] {
            let machine = MachineMemory {
                ram_total: 8 << 30,
                ram_free: free,
                ..MachineMemory::default()
            };
            assert_eq!(
                Budgets::resolve(&settings, machine, None, None).ram,
                free / 2
            );
        }
        let unknown = MachineMemory::default();
        assert!(Budgets::resolve(&settings, unknown, None, None).ram > 0);
        settings.ram_mib = Some(256);
        let full = MachineMemory {
            ram_total: 8 << 30,
            ..unknown
        };
        assert_eq!(Budgets::resolve(&settings, full, None, None).ram, 256 * MIB);
    }

    #[test]
    fn follows_the_machine_and_the_reader() {
        let big = MachineMemory {
            ram_total: 32 << 30,
            ram_free: 20 << 30,
            vram_total: 12 << 30,
            vram_free: 8 << 30,
        };
        let auto = Budgets::resolve(&CacheSettings::default(), big, None, None);
        assert_eq!((auto.ram, auto.textures), (4 << 30, 1536 * MIB));
        let busy = MachineMemory {
            ram_free: 500 * MIB,
            ..big
        };
        assert_eq!(
            Budgets::resolve(&CacheSettings::default(), busy, None, None).ram,
            250 * MIB
        );
        let mine = CacheSettings {
            texture_mib: Some(512),
            results_mib: Some(0),
            ..CacheSettings::default()
        };
        let b = Budgets::resolve(&mine, big, Some(1024), None);
        assert_eq!((b.textures, b.results), (1024 * MIB, 0));
    }
}
