//! Cards as Vulkan lists them, which on Linux is every card with a driver.
use super::{Description, Memory, Vendor};
use std::cmp::Reverse;
use sumiya_core::Result;
use sumiya_platform::vulkan::{self, Card, Kind};

pub struct Adapter(Card);

/// A card with memory of its own comes before one that shares that of the processor, as in
/// what WebGPU is asked for. Between equals it takes the first, so this does as well.
pub fn fastest() -> Result<Option<(Adapter, Description)>> {
    let cards = vulkan::cards()?;
    // The built-in provider selects its own adapter. It must not be able to
    // settle for a software device if Dawn declines the real one.
    if cfg!(target_os = "android") && cards.iter().any(|card| card.kind == Kind::Software) {
        return Ok(None);
    }
    let best = cards
        .into_iter()
        .filter(|card| card.kind != Kind::Software && card.webgpu)
        .max_by_key(|card| (card.kind, Reverse(card.index)));
    let Some(card) = best else { return Ok(None) };
    let memory = if cfg!(target_os = "android") {
        card.memory.min(sumiya_platform::system_memory()?.0)
    } else {
        card.memory
    };
    let vendor = Vendor::from_pci(card.vendor);
    let about = Description {
        name: card.name.clone(),
        vendor,
        memory,
        driver: card.version.clone(),
        cuda: vendor == Vendor::Nvidia && card.driver == "NVIDIA",
        halves: card.halves,
    };
    Ok(Some((Adapter(card), about)))
}

impl Adapter {
    pub fn memory(&self) -> Result<Memory> {
        let now = vulkan::memory(&self.0).unwrap_or_default();
        let mut budget = now.budget;
        if cfg!(target_os = "android") || !self.0.has_own_memory() {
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
