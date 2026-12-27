//! The window on Android: an activity of the application with the browser of the system.
use super::{LONGEST, WebTexts};
use std::{ffi::OsString, path::PathBuf};
use sumiya_core::{Ctl, Error, ErrorKind, Result};
use sumiya_jvm::{Origin, WebCookie};

/// Open the window and wait for the reader.
pub(crate) async fn ask(
    _: Option<(PathBuf, Vec<OsString>)>,
    origin: &Origin,
    texts: &WebTexts,
    ctl: &Ctl,
) -> Result<Vec<WebCookie>> {
    let (say, hear) = tokio::sync::oneshot::channel();
    let _browser = sumiya_platform::activity::browse(
        &origin.url,
        &origin.agent,
        &texts.title,
        &texts.question,
        move |cookies| {
            let _ = say.send(cookies);
        },
    )?;
    let limit = ctl.timeout.unwrap_or(LONGEST);
    let given = tokio::select! {
        given = hear => given.ok().flatten(),
        () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
        () = tokio::time::sleep(limit) => {
            return Err(Error::new(ErrorKind::Timeout, "the browser stayed open"));
        }
    };
    let Some(given) = given else {
        return Err(Error::cancelled());
    };
    // The browser of the system tells names and values only.
    let cookies: Vec<WebCookie> = given
        .iter()
        .filter_map(|c| c.split_once('='))
        .map(|(name, value)| WebCookie {
            name: name.to_owned(),
            value: value.to_owned(),
            path: "/".to_owned(),
            secure: true,
            http_only: true,
            expires: None,
        })
        .collect();
    if cookies.is_empty() {
        return Err(
            Error::new(ErrorKind::NotFound, "the site left no cookies").key("error-webview-empty")
        );
    }
    Ok(cookies)
}
