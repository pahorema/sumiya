//! What the system knows about the user's languages and clock.
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod languages;

pub use languages::system_languages;

use sumiya_core::Timestamp;
use time::{OffsetDateTime, UtcOffset};

/// Seconds east of UTC on the clock of this computer at a given moment, summer time
/// included. Statistics need it to know on which day something was read.
pub fn local_offset(moment: Timestamp) -> i32 {
    OffsetDateTime::from_unix_timestamp(moment.0)
        .ok()
        .and_then(|moment| UtcOffset::local_offset_at(moment).ok())
        .map_or(0, UtcOffset::whole_seconds)
}
