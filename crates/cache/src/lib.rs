//! What is worth keeping, and for how long. Memory and disk each have a budget; what
//! was used longest ago leaves first. Nothing here ever touches files the reader asked
//! to keep: chapters saved for offline reading are not cache.
#![forbid(unsafe_code)]

mod budget;
mod disk;
mod ram;

pub use budget::{Budgets, MachineMemory};
pub use disk::{DiskCache, Usage};
pub use ram::{RamCache, RamStats};
