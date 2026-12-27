//! Notifications.
//!
//! A click opens a `sumiya:` link, on the notification or on one of its buttons. Windows
//! does it whether the application still runs or not; that needs the link type registered
//! with [`Shell::register_identity`](crate::Shell::register_identity). On Linux the copy that
//! showed the notification has to be running. In both cases the running copy receives the
//! command line of a later one.
use crate::Launch;
use std::{path::PathBuf, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    /// Showing another one with the same tag and group replaces the first.
    pub tag: String,
    /// What can be taken away together, such as `releases`.
    pub group: String,
    pub title: String,
    pub body: String,
    /// Notifications with the same heading stand together in the notification centre.
    pub heading: Option<String>,
    /// A square picture beside the text: PNG or JPEG.
    pub picture: Option<PathBuf>,
    pub open: Launch,
    /// At most five on the desktop, three on Android.
    pub buttons: Vec<(String, Launch)>,
    pub sound: bool,
    pub expires: Option<Duration>,
}
impl Toast {
    pub fn new(
        group: impl Into<String>,
        tag: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
        open: Launch,
    ) -> Self {
        Self {
            tag: tag.into(),
            group: group.into(),
            title: title.into(),
            body: body.into(),
            heading: None,
            picture: None,
            open,
            buttons: Vec::new(),
            sound: false,
            expires: None,
        }
    }
}

/// A bar that moves inside one notification.
#[derive(Clone, Debug, PartialEq)]
pub struct ToastProgress {
    pub toast: Toast,
    /// 0 to 1; `None` for work with no known end.
    pub fraction: Option<f32>,
    /// Right of the bar: "3 of 12".
    pub amount: String,
    /// Under the bar: "Downloading".
    pub status: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastStatus {
    Enabled,
    /// The user switched them off for this application.
    DisabledHere,
    /// Switched off for everything, by the user or by the administrator.
    DisabledEverywhere,
}
