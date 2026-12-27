//! Controllers send their buttons to the activity as keys and motions, which nobody
//! translates yet: here there are none.
use crate::pad::{PadBattery, Raw, Source};
use std::sync::Arc;

pub struct Places;
impl Places {
    pub fn new() -> Self {
        Self
    }
}
impl Source for Places {
    fn read(&self, _: u32) -> Option<Raw> {
        None
    }
    fn battery(&self, _: u32) -> PadBattery {
        PadBattery::Unknown
    }
}

pub struct Devices;
impl Devices {
    /// There will never be one to tell of.
    pub fn watch(_: Arc<dyn Fn() + Send + Sync>) -> Option<Self> {
        Some(Self)
    }
}
