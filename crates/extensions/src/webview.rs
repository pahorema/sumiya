//! The manual check of a site, in a window only the reader operates.
//!
//! A process of its own opens one site in a private browser session and leaves the
//! reader alone with it: nothing is clicked, filled in or read for them. When they close
//! the window they are asked whether the extension may have the cookies of that site.
//! Only a yes sends them, through a private pipe, never to disk or into a log.
//!
//! The window itself is in the crate `sumiya-webview`. On Windows the application is that
//! process too; on Linux it is a program beside it, `sumiya-webview`, the only one that needs
//! WebKitGTK. On Android it is an activity of the application, with a session that is emptied
//! before and after.
use serde::{Deserialize, Serialize};
use std::time::Duration;
use sumiya_core::Result;
use sumiya_jvm::WebCookie;

#[cfg(target_os = "android")]
#[path = "webview/android.rs"]
mod window;
#[cfg(not(target_os = "android"))]
#[path = "webview/program.rs"]
mod window;
pub(crate) use window::ask;

const LONGEST: Duration = Duration::from_secs(900);

/// What the window says, in the language of the reader.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WebTexts {
    /// Names the site and says to pass the check and close the window.
    pub title: String,
    /// Asks whether the cookies of the site may go to the extension.
    pub question: String,
}

/// What the window is told, on its standard input.
#[derive(Serialize, Deserialize)]
pub struct Job {
    pub url: String,
    pub agent: String,
    pub texts: WebTexts,
}
/// What it answers, on its standard output.
#[derive(Serialize, Deserialize)]
pub enum Outcome {
    Refused,
    Cookies(Vec<WebCookie>),
    /// The browser of the system is not there or too old.
    Missing(String),
}

/// The name of the site at an address the window may open.
pub fn host(url: &str) -> Result<String> {
    Ok(ext_repo::https(url)?
        .host_str()
        .unwrap_or_default()
        .to_owned())
}
pub fn same_origin(origin: &str, candidate: &str) -> bool {
    match (ext_repo::https(origin), ext_repo::https(candidate)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_same_origin() {
        let home = "https://example.org/a";
        assert!(super::same_origin(home, "https://example.org/path"));
        for other in [
            "http://example.org/",
            "https://example.org.evil.test/",
            "https://example.org:8443/",
            "javascript:window.close()",
            "file:///c:/",
        ] {
            assert!(!super::same_origin(home, other));
        }
    }
}
