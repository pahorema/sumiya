use std::sync::{PoisonError, RwLock};

/// Told by the application, which hears of them from the framework: the environment of a
/// process says nothing here.
static TOLD: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// Languages in the order the user prefers them, as BCP 47 tags.
pub fn system_languages() -> Vec<String> {
    TOLD.read().unwrap_or_else(PoisonError::into_inner).clone()
}
/// Called at startup and when the window returns. Reports a change of preferences.
pub fn set_system_languages(tags: Vec<String>) -> bool {
    let mut told = TOLD.write().unwrap_or_else(PoisonError::into_inner);
    if *told == tags {
        return false;
    }
    *told = tags;
    true
}
