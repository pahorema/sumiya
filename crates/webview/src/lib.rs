//! A window with one site in it, for a check only a person can pass. What it is for and
//! what it may do is described in [`sumiya_extensions::webview`], which starts it.
#![forbid(unsafe_code)]

use std::io::Read;
use sumiya_core::{Error, ErrorKind, Result, ensure};
use sumiya_extensions::{
    WebCookie,
    webview::{self, Job, Outcome, WebTexts, same_origin},
};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    platform::run_return::EventLoopExtRunReturn,
    window::{Window, WindowBuilder},
};

/// Read what to show from the standard input, show it, and write the answer. The event loop
/// needs the main thread.
pub fn run() -> Result<()> {
    let mut raw = Vec::new();
    std::io::stdin().take(16 << 10).read_to_end(&mut raw)?;
    let job: Job = serde_json::from_slice(&raw)?;
    let outcome = match browser() {
        Ok(()) => show(&job)?,
        Err(why) => Outcome::Missing(why),
    };
    serde_json::to_writer(std::io::stdout(), &outcome)?;
    Ok(())
}

/// Whether the browser of the system is here and recent enough, or why not.
fn browser() -> std::result::Result<(), String> {
    let version = wry::webview_version().map_err(|e| e.to_string())?;
    // On Linux the program would not have started without the library.
    if cfg!(windows) {
        /// The oldest WebView2 with everything used here.
        const OLDEST: u32 = 101;
        let major = version.split('.').next();
        let major = major.and_then(|v| v.parse::<u32>().ok());
        if major.is_none_or(|v| v < OLDEST) {
            return Err(format!("WebView2 {version} is too old"));
        }
    }
    Ok(())
}

fn show(job: &Job) -> Result<Outcome> {
    let Job { url, agent, texts } = job;
    let host = webview::host(url)?;
    ensure!(
        !agent.is_empty() && agent.len() < 1024 && !agent.contains(['\n', '\r']),
        Invalid,
        "browser name"
    );
    let failed =
        |what: &'static str| move |e: String| Error::new(ErrorKind::Internal, e).context(what);
    // Desktops take the icon of the window from the entry with this name.
    #[cfg(not(windows))]
    gtk::glib::set_prgname(Some(sumiya_platform::APP_ID));
    // Before the rest: on Linux it starts GTK, which everything else here needs.
    let mut events = EventLoop::new();
    let profile = tempfile::tempdir()?;
    let mut context = wry::WebContext::new(Some(profile.path().to_owned()));
    let window = WindowBuilder::new()
        .with_title(format!("Sumiya · {host} · {}", texts.title))
        .build(&events)
        .map_err(|e| failed("opening a window")(e.to_string()))?;
    let view = wry::WebViewBuilder::new_with_web_context(&mut context)
        .with_incognito(true)
        .with_devtools(false)
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_user_agent(agent);
    let view =
        build(view, &window, url).map_err(|e| failed("starting the browser")(e.to_string()))?;
    let mut agreed = false;
    events.run_return(|event, _, control| {
        *control = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            agreed = agrees(&window, &host, texts);
            *control = ControlFlow::Exit;
        }
    });
    // Only now: the browser does not answer while an event is being handled.
    if !agreed {
        return Ok(Outcome::Refused);
    }
    let cookies = view
        .cookies_for_url(url)
        .map_err(|e| failed("reading the cookies")(e.to_string()))?;
    Ok(Outcome::Cookies(cookies.iter().map(portable).collect()))
}

#[cfg(windows)]
fn build(view: wry::WebViewBuilder<'_>, window: &Window, url: &str) -> wry::Result<wry::WebView> {
    let origin = url.to_owned();
    view.with_navigation_handler(move |candidate| same_origin(&origin, &candidate))
        .with_url(url)
        .build(window)
}
/// Inside the window and not on top of it, which works with Wayland as well.
#[cfg(not(windows))]
fn build(view: wry::WebViewBuilder<'_>, window: &Window, url: &str) -> wry::Result<wry::WebView> {
    use gtk::glib::prelude::Cast;
    use std::rc::Rc;
    use tao::platform::unix::WindowExtUnix;
    use webkit2gtk::{
        LoadEvent, PolicyDecisionExt, ResponsePolicyDecision, ResponsePolicyDecisionExt,
        URIResponseExt, WebViewExt,
    };
    use wry::{WebViewBuilderExtUnix, WebViewExtUnix};

    let view = match window.default_vbox() {
        Some(inside) => view.build_gtk(inside),
        None => view.build_gtk(window.gtk_window()),
    }?;
    // Navigation actions include frames of the checking service. Watch the page itself
    // from the start of a load, and refuse a foreign response before it can be shown.
    let web = view.webview();
    let origin = Rc::<str>::from(url);
    let page = origin.clone();
    web.connect_load_changed(move |web, event| {
        if matches!(event, LoadEvent::Started | LoadEvent::Redirected)
            && web.uri().is_none_or(|uri| !same_origin(&page, &uri))
        {
            web.stop_loading();
        }
    });
    web.connect_decide_policy(move |_, decision, _| {
        let Some(response) = decision.downcast_ref::<ResponsePolicyDecision>() else {
            return false;
        };
        if response.is_main_frame_main_resource()
            && response
                .response()
                .and_then(|r| r.uri())
                .is_none_or(|uri| !same_origin(&origin, &uri))
        {
            decision.ignore();
            return true;
        }
        false
    });
    view.load_url(url)?;
    Ok(view)
}

/// Ask whether the cookies may go to the extension.
#[cfg(windows)]
fn agrees(window: &Window, host: &str, texts: &WebTexts) -> bool {
    let answer = rfd::MessageDialog::new()
        .set_parent(window)
        .set_title(format!("Sumiya · {host}"))
        .set_description(&texts.question)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show();
    answer == rfd::MessageDialogResult::Yes
}
#[cfg(not(windows))]
fn agrees(window: &Window, host: &str, texts: &WebTexts) -> bool {
    use gtk::prelude::*;
    use tao::platform::unix::WindowExtUnix;
    let question = gtk::MessageDialog::new(
        Some(window.gtk_window()),
        gtk::DialogFlags::MODAL,
        gtk::MessageType::Question,
        gtk::ButtonsType::YesNo,
        &texts.question,
    );
    question.set_title(&format!("Sumiya · {host}"));
    let answer = question.run();
    question.close();
    answer == gtk::ResponseType::Yes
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
