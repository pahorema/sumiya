use super::sys;
pub use super::sys::pad::Devices;
use crate::pad::{PadBattery, Raw, Source};

/// The four places Windows has for controllers.
pub struct Places;
impl Places {
    pub fn new() -> Self {
        Self
    }
}
impl Source for Places {
    fn read(&self, slot: u32) -> Option<Raw> {
        sys::pad::read(slot)
    }
    fn battery(&self, slot: u32) -> PadBattery {
        sys::pad::battery(slot)
    }
}
