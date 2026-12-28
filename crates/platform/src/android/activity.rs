//! The activity, seen from the application: it comes and goes, it can ask the person for
//! files, and it owns the bars of the system around the window.
pub use super::pad::{ControllerMap, DEFAULT_MAP, controller_map, set_controller_map};
use super::{
    documents,
    sys::java::{self, Arg},
};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicI64, AtomicU64, Ordering},
    },
    time::Duration,
};
use sumiya_core::{Context, ErrorKind, Result};

/// Whether Android asks us to avoid heavy work until the device cools down.
pub fn hot() -> bool {
    java::number("hot", &[]).is_ok_and(|v| v != 0)
}

/// News from the system. They come on its own thread: whoever listens only takes note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signal {
    Power,
    Network,
    /// The window is on the screen again.
    Shown,
    /// The activity stopped, possibly before Rune drew the first frame.
    Hidden,
    /// The system refused promotion, timed the service out or destroyed it.
    DownloadsStopped,
    /// A signed link from a button on the service notification.
    DownloadAction(String),
}
type Hear = Arc<dyn Fn(Signal) + Send + Sync>;
type Take = Box<dyn FnOnce(Option<Vec<String>>) + Send>;
type Arrive = Arc<dyn Fn(Vec<PathBuf>) + Send + Sync>;

#[derive(Default)]
struct State {
    ears: Vec<(u64, Hear)>,
    asked: HashMap<i64, Take>,
    arrive: Option<Arrive>,
    /// Documents that came before anybody could take them.
    early: Vec<PathBuf>,
}
fn state() -> MutexGuard<'static, State> {
    static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Listens for as long as it lives.
pub struct Listener(u64);
impl Drop for Listener {
    fn drop(&mut self) {
        state().ears.retain(|(id, _)| *id != self.0);
    }
}
pub fn listen(hear: impl Fn(Signal) + Send + Sync + 'static) -> Listener {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    state().ears.push((id, Arc::new(hear)));
    Listener(id)
}
pub(super) fn signalled(what: i32, link: Option<String>) {
    let signal = match what {
        0 => Signal::Power,
        1 => Signal::Network,
        2 => Signal::Shown,
        3 => Signal::DownloadsStopped,
        4 => match link {
            Some(link) if crate::Launch::belongs_here(&link) => Signal::DownloadAction(link),
            Some(_) => {
                tracing::info!("download action for another profile");
                return;
            }
            None => return,
        },
        5 => Signal::Hidden,
        _ => return,
    };
    // Called without the lock: one of them may stop listening, or start something.
    let ears: Vec<Hear> = state().ears.iter().map(|(_, e)| e.clone()).collect();
    for hear in ears {
        hear(signal.clone());
    }
}

static BUTTON: std::sync::OnceLock<fn(&str) -> bool> = std::sync::OnceLock::new();

#[doc(hidden)]
pub fn on_button(act: fn(&str) -> bool) {
    let _ = BUTTON.set(act);
}

pub(super) fn button(link: &str) -> bool {
    BUTTON.get().is_some_and(|act| act(link))
}

static CLOSE: std::sync::OnceLock<fn() -> bool> = std::sync::OnceLock::new();

pub fn on_switch(close: fn() -> bool) {
    let _ = CLOSE.set(close);
}
pub(super) fn close_for_switch() -> bool {
    CLOSE.get().is_some_and(|close| close())
}

pub fn switch_profile(id: &str, opening: &str, refused: &str) -> Result<()> {
    if java::number(
        "switchProfile",
        &[Arg::Text(id), Arg::Text(opening), Arg::Text(refused)],
    )? != 0
    {
        return Err(
            sumiya_core::Error::new(ErrorKind::Busy, "an export is in progress")
                .key("error-profile-export"),
        );
    }
    Ok(())
}
pub fn switching() -> io::Result<bool> {
    java::number("switching", &[]).map(|v| v != 0)
}
pub fn next_profile() -> Result<Option<String>> {
    Ok(java::texts("nextProfile", &[])?
        .first()
        .and_then(|s| s.strip_prefix(':'))
        .map(str::to_owned))
}
pub(crate) fn use_profile(id: &str) -> Result<()> {
    java::number("useProfile", &[Arg::Text(id)])?;
    Ok(())
}
pub fn disable_shortcuts(id: &str, message: &str) -> Result<()> {
    java::number("disableShortcuts", &[Arg::Text(id), Arg::Text(message)])?;
    Ok(())
}
pub fn profile_mismatch(text: &str) {
    if let Err(e) = java::number("profileMismatch", &[Arg::Text(text)]) {
        tracing::warn!("notification for another profile: {e}");
    }
}

pub fn has_avif() -> bool {
    static HAS: LazyLock<bool> =
        LazyLock::new(|| java::number("hasAvif", &[]).is_ok_and(|v| v != 0));
    *HAS
}

/// Ask the activity to come back on its own thread once preparation is complete.
pub fn wait_for_services() -> io::Result<()> {
    java::number("waitForServices", &[]).map(drop)
}

/// Android's elapsed realtime advances during sleep, unlike `Instant`.
pub fn elapsed() -> Duration {
    use rustix::time::{ClockId, clock_gettime};
    clock_gettime(ClockId::Boottime)
        .try_into()
        .expect("non-negative boot clock")
}

/// The service and the moving bar share one notification. A missing fraction means a
/// plain notification, also when the person has turned notifications off.
pub fn downloads(notice: &crate::ToastProgress, start: bool, working: bool) -> Result<()> {
    let (bar, under) = super::toast::bar(notice);
    java::number(
        "downloads",
        &[
            Arg::Bytes(&super::toast::pack(&notice.toast, &under)),
            Arg::Number(if bar < 0 { -2 } else { bar }),
            Arg::Yes(start),
            Arg::Yes(working),
        ],
    )?;
    Ok(())
}

/// Take over the foreground service started by a notification button.
pub fn adopt_downloads() -> Result<()> {
    java::number("adoptDownloads", &[])?;
    Ok(())
}

pub fn end_downloads() -> Result<()> {
    java::number("endDownloads", &[])?;
    Ok(())
}

/// What the person is asked to choose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick<'a> {
    /// A folder with everything in it. The permission stays until it is given back.
    Folder,
    /// A folder where Sumiya can also write.
    WritableFolder,
    /// One file, of any of these kinds. None of them means every file: programs that keep
    /// documents rarely know what a comic is.
    File(&'a [&'a str]),
}

fn ask(
    name: &str,
    args: &[Arg<'_>],
    done: impl FnOnce(Option<Vec<String>>) + Send + 'static,
) -> Result<i64> {
    // Never one of an earlier run of the application, whose answer may still arrive.
    static NEXT: LazyLock<AtomicI64> = LazyLock::new(|| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        AtomicI64::new(now.map_or(1, |d| d.as_millis() as i64))
    });
    let request = NEXT.fetch_add(1, Ordering::Relaxed);
    // Only the file picker can send incoming documents after the process restarts.
    let request = if name == "pick" { request } else { -request };
    state().asked.insert(request, Box::new(done));
    let mut all = vec![Arg::Number(request)];
    all.extend_from_slice(args);
    let shown = java::number(name, &all);
    if shown.is_err() {
        state().asked.remove(&request);
    }
    shown.or_kind(ErrorKind::Unsupported, "no window to ask in")?;
    Ok(request)
}
fn selected(chosen: Option<Vec<String>>) -> Vec<PathBuf> {
    chosen.as_deref().map(documents::admit).unwrap_or_default()
}
/// Ask for documents. `done` gets nothing when the person changed their mind.
pub fn pick(what: Pick<'_>, done: impl FnOnce(Vec<PathBuf>) + Send + 'static) -> Result<()> {
    let (folder, kinds) = match what {
        Pick::Folder => (true, String::new()),
        Pick::WritableFolder => (true, "write".to_owned()),
        Pick::File(kinds) => (false, kinds.join("\0")),
    };
    ask(
        "pick",
        &[Arg::Yes(folder), Arg::Bytes(kinds.as_bytes())],
        |chosen| done(selected(chosen)),
    )
    .map(drop)
}
fn text(path: &Path) -> Result<&str> {
    path.to_str().or_kind(ErrorKind::Invalid, "name of a file")
}
/// Offer a file of ours, or a folder of them, to be kept where the person wants. `done`
/// gets the place, or nothing.
pub fn deliver(path: &Path, done: impl FnOnce(Vec<PathBuf>) + Send + 'static) -> Result<()> {
    ask("deliver", &[Arg::Text(text(path)?)], |chosen| {
        done(selected(chosen))
    })
    .map(drop)
}
/// Ask for a package to take the place of this application. If it does the process ends;
/// otherwise `done` gets the reason, or nothing when the person changed their mind.
pub fn install(package: &Path, done: impl FnOnce(Option<String>) + Send + 'static) -> Result<()> {
    ask("install", &[Arg::Text(text(package)?)], |refused| {
        done(refused.and_then(|messages| messages.into_iter().next()))
    })
    .map(drop)
}

/// Dropping an unanswered check closes its window.
pub struct Browser(i64);
impl Drop for Browser {
    fn drop(&mut self) {
        if state().asked.remove(&self.0).is_some() {
            let _ = java::number("closeBrowser", &[Arg::Number(self.0)]);
        }
    }
}
/// Let the person pass the check of a site in a browser of its own. `done` gets its cookies, as
/// `name=value`, if they agreed to hand them over.
pub fn browse(
    url: &str,
    agent: &str,
    title: &str,
    question: &str,
    done: impl FnOnce(Option<Vec<String>>) + Send + 'static,
) -> Result<Browser> {
    let texts = [url, agent, title, question].map(Arg::Text);
    ask("browse", &texts, done).map(Browser)
}
/// Who gets the documents other programs send, or that were chosen before Android ended
/// the process.
pub fn arrivals(arrive: impl Fn(Vec<PathBuf>) + Send + Sync + 'static) {
    let arrive: Arrive = Arc::new(arrive);
    let early = {
        let mut state = state();
        state.arrive = Some(arrive.clone());
        std::mem::take(&mut state.early)
    };
    if !early.is_empty() {
        arrive(early);
    }
}
pub(super) fn answered(request: i64, chosen: Option<Vec<String>>) {
    let asked = state().asked.remove(&request);
    if let Some(done) = asked {
        return done(chosen);
    }
    if request < 0 {
        return;
    }
    let paths = selected(chosen);
    if paths.is_empty() {
        return;
    }
    let arrive = {
        let mut state = state();
        if state.arrive.is_none() {
            state.early.extend(paths.iter().cloned());
        }
        state.arrive.clone()
    };
    if let Some(arrive) = arrive {
        arrive(paths);
    }
}
/// The library no longer needs these documents.
pub fn release(path: &Path) -> Result<()> {
    documents::release(path).map_err(Into::into)
}

fn folder(name: &str) -> io::Result<PathBuf> {
    let found = java::texts(name, &[])?.into_iter().next();
    found
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no folder of the application"))
}
/// Where the profile goes: only this application can look inside.
pub fn files_folder() -> Result<PathBuf> {
    folder("filesFolder").map_err(Into::into)
}
/// What the system may empty when it needs the room.
pub fn cache_folder() -> io::Result<PathBuf> {
    folder("cacheFolder")
}
/// The languages of the person, best first.
pub fn languages() -> Vec<String> {
    java::texts("languages", &[]).unwrap_or_default()
}

fn told(name: &str, on: bool) {
    if let Err(e) = java::number(name, &[Arg::Yes(on)]) {
        tracing::debug!("{name}: {e}");
    }
}
/// Hide the bars of the system. A swipe from the edge shows them for a moment.
pub fn set_immersive(on: bool) {
    told("immersive", on);
}
/// Keep the screen lit while somebody reads.
pub fn keep_awake(on: bool) {
    told("keepAwake", on);
}
/// Ask whether notifications may be shown, if nobody answered yet.
pub fn ask_notifications() {
    if let Err(e) = java::number("askNotifications", &[]) {
        tracing::debug!("notifications: {e}");
    }
}
