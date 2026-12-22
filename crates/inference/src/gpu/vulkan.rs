//! Cards as Vulkan lists them, which on Linux is every card with a driver.
use super::{Description, Memory, Vendor};
use std::cmp::Reverse;
use sumiya_core::Result;
use sumiya_platform::vulkan::{self, Card, Kind};

pub struct Adapter(Card);

/// A card with memory of its own comes before one that shares that of the processor, as in
/// what WebGPU is asked for. Between equals it takes the first, so this does as well.
pub fn fastest() -> Result<Option<(Adapter, Description)>> {
    let best = vulkan::cards()?
        .into_iter()
        .filter(|card| card.kind != Kind::Software && card.webgpu)
        .max_by_key(|card| (card.kind, Reverse(card.index)));
    Ok(best.map(|card| {
        let vendor = Vendor::from_pci(card.vendor);
        let about = Description {
            name: card.name.clone(),
            vendor,
            memory: card.memory,
            driver: card.version.clone(),
            cuda: vendor == Vendor::Nvidia && card.driver == "NVIDIA",
            halves: card.halves,
        };
        (Adapter(card), about)
    }))
}

impl Adapter {
    pub fn memory(&self) -> Result<Memory> {
        let now = vulkan::memory(&self.0).unwrap_or_default();
        let mut budget = now.budget;
        if !self.0.has_own_memory() {
            // Shared with everything else that runs: what is not free cannot be had.
            let (_, free) = sumiya_platform::system_memory()?;
            budget = budget.min(now.used + free);
        }
        Ok(Memory {
            budget,
            used: now.used,
        })
    }
}
