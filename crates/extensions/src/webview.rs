//! The manual check of a site, in a window only the reader operates.
//!
//! A process of its own opens one site in a private browser session and leaves the
//! reader alone with it: nothing is clicked, filled in or read for them. When they close
//! the window they are asked whether the extension may have the cookies of that site.
//! Only a yes sends them, through a private pipe, never to disk or into a log.
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use sumiya_core::{Context, Ctl, Error, ErrorKind, Result, ensure};
use sumiya_jvm::{Origin, WebCookie};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    platform::run_return::EventLoopExtRunReturn,
    window::WindowBuilder,
};
use tokio::{io::AsyncWriteExt, process::Command};

const DETACHED_PROCESS: u32 = 8;
/// The oldest WebView2 with everything used here.
const OLDEST: u32 = 101;
const LONGEST: Duration = Duration::from_secs(900);

/// What the window says, in the language of the reader.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WebTexts {
    /// Names the site and says to pass the check and close the window.
    pub title: String,
    /// Asks whether the cookies of the site may go to the extension.
    pub question: String,
}

#[derive(Serialize, Deserialize)]
struct Job {
    url: String,
    agent: String,
    texts: WebTexts,
}
#[derive(Serialize, Deserialize)]
enum Outcome {
    Refused,
    Cookies(Vec<WebCookie>),
}

fn same_origin(origin: &str, candidate: &str) -> bool {
    match (ext_repo::https(origin), ext_repo::https(candidate)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

/// The window. `main` calls this and nothing else when the first argument is
/// `--webview`; the event loop needs the main thread.
pub fn run() -> Result<()> {
    let mut raw = Vec::new();
    std::io::stdin().take(16 << 10).read_to_end(&mut raw)?;
    let Job { url, agent, texts } = serde_json::from_slice(&raw)?;
    let address = ext_repo::https(&url)?;
    let host = address.host_str().unwrap_or_default().to_owned();
    ensure!(
        !agent.is_empty() && agent.len() < 1024 && !agent.contains(['\n', '\r']),
        Invalid,
        "browser name"
    );
    let failed =
        |what: &'static str| move |e: String| Error::new(ErrorKind::Internal, e).context(what);
    let profile = tempfile::tempdir()?;
    let mut context = wry::WebContext::new(Some(profile.path().to_owned()));
    let mut events = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title(format!("Sumiya · {host} · {}", texts.title))
        .build(&events)
        .map_err(|e| failed("opening a window")(e.to_string()))?;
    let origin = url.clone();
    let view = wry::WebViewBuilder::new_with_web_context(&mut context)
        .with_incognito(true)
        .with_devtools(false)
        .with_navigation_handler(move |candidate| same_origin(&origin, &candidate))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_user_agent(&agent)
        .with_url(&url)
        .build(&window)
        .map_err(|e| failed("starting the browser")(e.to_string()))?;
    let mut agreed = false;
    events.run_return(|event, _, control| {
        *control = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            let answer = rfd::MessageDialog::new()
                .set_parent(&window)
                .set_title(format!("Sumiya · {host}"))
                .set_description(&texts.question)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            agreed = answer == rfd::MessageDialogResult::Yes;
            *control = ControlFlow::Exit;
        }
    });
    // Only now: the browser does not answer while an event is being handled.
    let outcome = if agreed {
        let cookies = view
            .cookies_for_url(&url)
            .map_err(|e| failed("reading the cookies")(e.to_string()))?;
        Outcome::Cookies(cookies.iter().map(portable).collect())
    } else {
        Outcome::Refused
    };
    serde_json::to_writer(std::io::stdout(), &outcome)?;
    Ok(())
}

fn portable(c: &wry::cookie::Cookie<'_>) -> WebCookie {
    WebCookie {
        name: c.name().to_owned(),
        value: c.value().to_owned(),
        path: c.path().unwrap_or("/").to_owned(),
        secure: c.secure().unwrap_or(false),
        http_only: c.http_only().unwrap_or(false),
        expires: c
            .expires_datetime()
            .map(|t| t.unix_timestamp().saturating_mul(1000)),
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
    let version = wry::webview_version().map_err(|e| browser_missing(e.to_string()))?;
    let major = version
        .split('.')
        .next()
        .and_then(|v| v.parse::<u32>().ok());
    if major.is_none_or(|v| v < OLDEST) {
        return Err(browser_missing(format!("WebView2 {version} is too old")));
    }
    let (program, args) = match command {
        Some(command) => command,
        None => (std::env::current_exe()?, vec!["--webview".into()]),
    };
    let mut command = Command::new(&program);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("SUMIYA_") {
            command.env_remove(name);
        }
    }
    let mut child = command
        .args(args)
        .current_dir(program.parent().unwrap_or(Path::new("C:\\")))
        .creation_flags(DETACHED_PROCESS)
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
    ensure!(
        output.status.success() && output.stdout.len() <= 1 << 20,
        Worker,
        "the browser window failed ({})",
        output.status
    );
    match serde_json::from_slice(&output.stdout)? {
        Outcome::Refused => Err(Error::cancelled()),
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
