//! What Windows knows about the user's languages and clock.
use sumiya_core::Timestamp;
use time::{OffsetDateTime, UtcOffset};
use windows::System::UserProfile::GlobalizationPreferences;

/// Languages in the order the user prefers them, as BCP 47 tags.
///
/// The list is read where Windows keeps it, which takes microseconds. The documented call
/// loads a library and takes five milliseconds, too many at every start, so it is asked
/// only when the list is not there.
pub fn system_languages() -> Vec<String> {
    let mut kept = windows_registry::CURRENT_USER
        .open(r"Control Panel\International\User Profile")
        .and_then(|key| key.get_multi_string("Languages"))
        .unwrap_or_default();
    // The end of the list comes back as empty entries.
    kept.retain(|tag| !tag.is_empty());
    if kept.is_empty() { asked() } else { kept }
}
fn asked() -> Vec<String> {
    GlobalizationPreferences::Languages()
        .map(|list| list.into_iter().map(|tag| tag.to_string_lossy()).collect())
        .unwrap_or_default()
}

/// Seconds east of UTC on the clock of this computer at a given moment, summer time
/// included. Statistics need it to know on which day something was read.
pub fn local_offset(moment: Timestamp) -> i32 {
    OffsetDateTime::from_unix_timestamp(moment.0)
        .ok()
        .and_then(|moment| UtcOffset::local_offset_at(moment).ok())
        .map_or(0, UtcOffset::whole_seconds)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_quick_answer_is_the_official_one() {
        assert_eq!(super::system_languages(), super::asked());
    }
}
