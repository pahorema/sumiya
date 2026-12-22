use super::{
    sys::vulkan::{self, Card, Kind},
    wayland, x11,
};
use crate::{Adapter, Display};
use std::{collections::HashSet, fs, path::Path};
use sumiya_core::{Context, ErrorKind, Result};

/// The number given to this installation when it was made.
pub fn installation() -> Option<String> {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .filter_map(|path| fs::read_to_string(path).ok())
        .map(|id| id.trim().to_owned())
        .find(|id| id.len() == 32)
}
pub fn user() -> String {
    rustix::process::getuid().as_raw().to_string()
}

pub fn cpu_name() -> Option<String> {
    let text = fs::read_to_string("/proc/cpuinfo").ok()?;
    let line = |name: &str| {
        text.lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| key.trim() == name)
            .map(|(_, value)| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    // Most computers with an ARM processor say what they are, not what is inside.
    line("model name").or_else(|| line("Hardware")).or_else(|| {
        let model = fs::read_to_string("/proc/device-tree/model").ok()?;
        Some(model.trim_matches(['\0', ' ', '\n']).to_owned())
    })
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
pub fn memory() -> Result<(u64, u64)> {
    let text = fs::read_to_string("/proc/meminfo")?;
    let total = kilobytes(&text, "MemTotal");
    // What is left without swapping: the kernel gives up its caches when asked.
    let free = kilobytes(&text, "MemAvailable").or_else(|| kilobytes(&text, "MemFree"));
    let (mut total, mut free) = total
        .zip(free)
        .or_kind(ErrorKind::Unsupported, "system memory")?;
    if let Some((limit, used)) = allowance(Path::new("/sys/fs/cgroup")) {
        total = total.min(limit);
        free = free.min(limit.saturating_sub(used));
    }
    Ok((total, free))
}
/// The memory a container or a session was given, when that is less than all of it.
fn allowance(root: &Path) -> Option<(u64, u64)> {
    let own = fs::read_to_string("/proc/self/cgroup").ok()?;
    let own = own.lines().find_map(|line| line.strip_prefix("0::/"))?;
    let mut at = root.join(own);
    let mut least = None;
    while at.starts_with(root) {
        let number = |name: &str| -> Option<u64> {
            fs::read_to_string(at.join(name)).ok()?.trim().parse().ok()
        };
        // `max` is not a number: no limit here.
        if let Some(limit) = number("memory.max")
            && least.is_none_or(|(least, _)| limit < least)
        {
            least = Some((limit, number("memory.current").unwrap_or(0)));
        }
        if !at.pop() {
            break;
        }
    }
    least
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
pub fn graphics() -> Result<(Vec<Adapter>, Vec<Display>)> {
    // A computer without Vulkan still has screens.
    let adapters: Vec<Adapter> = vulkan::cards()
        .inspect_err(|e| tracing::info!("no graphics cards: {e:#}"))
        .unwrap_or_default()
        .iter()
        .map(adapter)
        .collect();
    // Which card draws which screen is not told. With several, it is the first real one.
    let name = adapters.iter().find(|a| !a.software);
    let name = name.map(|a| a.name.as_str()).unwrap_or_default();
    let displays = wayland::screens(name)
        .or_else(|| x11::screens(name))
        .unwrap_or_default();
    Ok((adapters, displays))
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
        assert!(installation().is_none_or(|id| id.len() == 32));
        assert!(allowance(Path::new("/nonexistent")).is_none());
    }
}
