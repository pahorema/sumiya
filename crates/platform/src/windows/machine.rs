use super::sys::{self, Win};
use crate::{Adapter, Display};
use sumiya_core::Result;

/// The number Windows gave to this installation.
pub fn installation() -> Option<String> {
    windows_registry::LOCAL_MACHINE
        .open(r"SOFTWARE\Microsoft\Cryptography")
        .and_then(|key| key.get_string("MachineGuid"))
        .ok()
}
pub fn user() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}
pub fn cpu_name() -> Option<String> {
    windows_registry::LOCAL_MACHINE
        .open(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
        .and_then(|key| key.get_string("ProcessorNameString"))
        .map(|name| name.trim().to_owned())
        .ok()
}
pub fn physical_cores() -> Option<usize> {
    sys::machine::physical_cores()
}
pub fn memory() -> Result<(u64, u64)> {
    sys::machine::memory().note("system memory")
}
pub fn process_memory() -> Option<(u64, u64)> {
    sys::machine::process_memory()
}
pub fn graphics() -> Result<(Vec<Adapter>, Vec<Display>)> {
    sys::machine::graphics().note("graphics adapters")
}
