//! The window on a desktop: a program of its own.
use super::{Job, LONGEST, Outcome, WebTexts};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
};
use sumiya_core::{Context, Ctl, Error, ErrorKind, Result, ensure};
use sumiya_jvm::{Origin, WebCookie};
use tokio::{io::AsyncWriteExt, process::Command};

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
