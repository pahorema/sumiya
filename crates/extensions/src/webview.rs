//! The manual check of a site, in a window only the reader operates.
//!
//! A process of its own opens one site in a private browser session and leaves the
//! reader alone with it: nothing is clicked, filled in or read for them. When they close
//! the window they are asked whether the extension may have the cookies of that site.
//! Only a yes sends them, through a private pipe, never to disk or into a log.
//!
//! The window itself is in the crate `sumiya-webview`. On Windows the application is that
//! process too; on Linux it is a program beside it, `sumiya-webview`, the only one that needs
//! WebKitGTK.
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use sumiya_core::{Context, Ctl, Error, ErrorKind, Result, ensure};
use sumiya_jvm::{Origin, WebCookie};
use tokio::{io::AsyncWriteExt, process::Command};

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

fn browser_missing(detail: String) -> Error {
    Error::new(ErrorKind::Component, detail).key("error-webview-missing")
}

/// Open the window and wait for the reader.
pub(crate) async fn ask(
    command: Option<(PathBuf, Vec<OsString>)>,
    origin: &Origin,
    texts: &WebTexts,
    ctl: &Ctl,
) -> Result<Vec<WebCookie>> {
    let (program, args) = match command {
        Some(command) => command,
        None if cfg!(windows) => (std::env::current_exe()?, vec!["--webview".into()]),
        None => {
            let beside = std::env::current_exe()?.with_file_name("sumiya-webview");
            if !beside.is_file() {
                return Err(browser_missing(format!("no {}", beside.display())));
            }
            (beside, Vec::new())
        }
    };
    let mut command = Command::new(&program);
    #[cfg(windows)]
    {
        const DETACHED_PROCESS: u32 = 8;
        command.creation_flags(DETACHED_PROCESS);
    }
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("SUMIYA_") {
            command.env_remove(name);
        }
    }
    let mut child = command
        .args(args)
        .current_dir(program.parent().unwrap_or(Path::new("/")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .or_kind(ErrorKind::Worker, "opening the browser window")?;
    let job = Job {
        url: origin.url.clone(),
        agent: origin.agent.clone(),
        texts: texts.clone(),
    };
    let mut input = child
        .stdin
        .take()
        .or_kind(ErrorKind::Internal, "pipe of the browser window")?;
    input.write_all(&serde_json::to_vec(&job)?).await?;
    drop(input);
    let limit = ctl.timeout.unwrap_or(LONGEST);
    let output = tokio::select! {
        output = child.wait_with_output() => output?,
        () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
        () = tokio::time::sleep(limit) => {
            return Err(Error::new(ErrorKind::Timeout, "the browser window stayed open"));
        }
    };
    // The answer of the system to a program whose libraries are not there.
    const NO_LIBRARY: i32 = 127;
    if !cfg!(windows) && output.status.code() == Some(NO_LIBRARY) {
        return Err(browser_missing("WebKitGTK is not installed".into()));
    }
    ensure!(
        output.status.success() && output.stdout.len() <= 1 << 20,
        Worker,
        "the browser window failed ({})",
        output.status
    );
    match serde_json::from_slice(&output.stdout)? {
        Outcome::Refused => Err(Error::cancelled()),
        Outcome::Missing(why) => Err(browser_missing(why)),
        Outcome::Cookies(cookies) if cookies.is_empty() => {
            Err(Error::new(ErrorKind::NotFound, "the site left no cookies")
                .key("error-webview-empty"))
        }
        Outcome::Cookies(cookies) => Ok(cookies),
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
