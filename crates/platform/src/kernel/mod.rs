//! What Linux and Android have in common: the files of the kernel, and Vulkan.
use crate::Adapter;
use std::{collections::HashSet, fs, time::Duration};
use sumiya_core::{Context, ErrorKind, Result};
use vulkan::{Card, Kind};

#[allow(unsafe_code)]
pub mod vulkan;

/// Time since this process was made.
pub fn age() -> Option<Duration> {
    let stat = fs::read_to_string("/proc/self/stat").ok()?;
    // The name of the program, in brackets, may contain anything.
    let started: u64 = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    let ticks = rustix::param::clock_ticks_per_second();
    let started = Duration::from_nanos(started.checked_mul(1_000_000_000)? / ticks);
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    let now = Duration::new(now.tv_sec.try_into().ok()?, now.tv_nsec.try_into().ok()?);
    now.checked_sub(started)
}

/// Processors that share a core list each other.
pub fn physical_cores() -> Option<usize> {
    let mut cores = HashSet::new();
    for entry in fs::read_dir("/sys/devices/system/cpu").ok()?.flatten() {
        let topology = entry.path().join("topology");
        let siblings = ["core_cpus_list", "thread_siblings_list"]
            .iter()
            .find_map(|name| fs::read_to_string(topology.join(name)).ok());
        cores.extend(siblings);
    }
    (!cores.is_empty()).then_some(cores.len())
}

/// A line such as `MemTotal:  21474836 kB`, in bytes.
fn kilobytes(text: &str, name: &str) -> Option<u64> {
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?;
    let number: u64 = line.split_whitespace().next()?.parse().ok()?;
    number.checked_mul(1024)
}
/// All the memory there is, and what is free of it.
pub fn memory() -> Result<(u64, u64)> {
    let text = fs::read_to_string("/proc/meminfo")?;
    let total = kilobytes(&text, "MemTotal");
    // What is left without swapping: the kernel gives up its caches when asked.
    let free = kilobytes(&text, "MemAvailable").or_else(|| kilobytes(&text, "MemFree"));
    total
        .zip(free)
        .or_kind(ErrorKind::Unsupported, "system memory")
}
/// All of it, and the part no other process shares.
pub fn process_memory() -> Option<(u64, u64)> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let whole = kilobytes(&status, "VmRSS")?;
    let own = kilobytes(&status, "RssAnon")?;
    // What was swapped out is still ours.
    let away = kilobytes(&status, "VmSwap").unwrap_or(0);
    Some((whole, own + away))
}

fn adapter(card: &Card) -> Adapter {
    let own = card.has_own_memory();
    let now = vulkan::memory(card).unwrap_or_default();
    let (id, _) = card.uuid.split_first_chunk::<8>().unwrap_or((&[0; 8], &[]));
    Adapter {
        name: card.name.clone(),
        vendor: card.vendor,
        device: card.device,
        luid: i64::from_ne_bytes(*id),
        dedicated: if own { card.memory } else { 0 },
        shared: if own { card.shared } else { card.memory },
        budget: now.budget,
        used: now.used,
        software: card.kind == Kind::Software,
    }
}
/// None on a computer without Vulkan.
pub fn adapters() -> Vec<Adapter> {
    vulkan::cards()
        .inspect_err(|e| tracing::info!("no graphics cards: {e:#}"))
        .unwrap_or_default()
        .iter()
        .map(adapter)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lines_of_the_kernel() {
        let text = "MemTotal:       21474836 kB\nMemFree:  12 kB\nMemAvailable:   5 kB\n";
        assert_eq!(kilobytes(text, "MemTotal"), Some(21_474_836 * 1024));
        assert_eq!(kilobytes(text, "MemAvailable"), Some(5 * 1024));
        assert_eq!(kilobytes(text, "Mem"), None);
    }
}
