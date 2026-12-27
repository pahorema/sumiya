use super::{wayland, x11};
pub use crate::kernel::{physical_cores, process_memory};
use crate::{Adapter, Display, kernel};
use std::{fs, path::Path};
use sumiya_core::Result;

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

pub fn memory() -> Result<(u64, u64)> {
    let (mut total, mut free) = kernel::memory()?;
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

pub fn graphics() -> Result<(Vec<Adapter>, Vec<Display>)> {
    // A computer without Vulkan still has screens.
    let adapters = kernel::adapters();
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
    fn what_the_system_says_of_itself() {
        assert!(installation().is_none_or(|id| id.len() == 32));
        assert!(allowance(Path::new("/nonexistent")).is_none());
    }
}
