//! No icon of a running application shows progress here: notifications do.
use crate::Progress;
use sumiya_core::Result;

pub struct Button;
impl Button {
    pub fn new() -> Result<Self> {
        Ok(Self)
    }
    pub fn show(&self, _: Progress) -> Result<()> {
        Ok(())
    }
}
