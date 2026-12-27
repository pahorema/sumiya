use super::sys::java::{self, Arg};
pub use crate::kernel::age;
use std::path::Path;
use sumiya_core::Result;

/// The package is the identity.
pub fn identify(_: &str) -> Result<()> {
    Ok(())
}
pub fn refresh_time_zone() {}
pub fn alert(text: &str) {
    if let Err(e) = java::number("alert", &[Arg::Text(text)]) {
        tracing::warn!("no way to show a message: {e}");
    }
}
/// There is no terminal to leave.
pub fn leave_terminal() -> Result<bool> {
    Ok(false)
}
/// Android has no list of files. Titles read last are on the icon: see `Shell::set_tasks`.
pub fn remember_file(_: &Path, _: &str) -> Result<()> {
    Ok(())
}
pub fn clear_recent(_: &str) -> Result<()> {
    java::number("shortcuts", &[Arg::Bytes(&[])])?;
    Ok(())
}
