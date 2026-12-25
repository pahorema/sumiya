//! "Reading…" in Discord, over the pipe or the socket its desktop client listens on. A
//! failure here is never anyone's problem: Discord may be closed, missing or restarting.
use crate::service::SettingsSource;
use serde::{Deserialize, Serialize};
use std::{io, time::Duration};
use sumiya_core::{Event, Settings, Timestamp};
use sumiya_exec::Exec;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::watch,
    time::Instant,
};

/// How Discord knows Sumiya. It is public and opens nothing: it only gives the status a
/// name and an icon. A reader's own, `discord` in `tracking.clients`, comes before it.
const APPLICATION: &str = "1584768488638128202";
const ICON: &str =
    "https://raw.githubusercontent.com/pahorema/sumiya/main/crates/app/assets/sumiya-256.png";
/// Reading is not among the activities Discord knows. Watching is the nearest.
const WATCHING: u8 = 3;
/// Discord takes five changes every twenty seconds and drops the rest.
const BETWEEN: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(30);
const ANSWER: Duration = Duration::from_millis(if cfg!(test) { 250 } else { 5000 });
const MAX_FRAME: u32 = 64 << 10;
const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

/// What someone is reading. `generic` is shown alone when titles are private, so it
/// must not contain any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    pub generic: String,
    pub title: String,
    pub chapter: String,
    pub since: Option<Timestamp>,
}

/// How things stand with Discord.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    /// Nothing to show, or nobody asked for it.
    #[default]
    Quiet,
    Shown,
    /// Not running, or not installed. It is looked for again now and then.
    Absent,
    /// It answered, and did not want the status.
    Refused,
}

#[derive(Serialize)]
struct Hello<'a> {
    v: u8,
    client_id: &'a str,
}
#[derive(Serialize)]
struct Command<'a> {
    cmd: &'static str,
    args: Args<'a>,
    nonce: &'a str,
}
#[derive(Serialize)]
struct Args<'a> {
    pid: u32,
    activity: Option<Shown<'a>>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Shown<'a> {
    #[serde(rename = "type")]
    kind: u8,
    assets: Assets,
    details: std::borrow::Cow<'a, str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<std::borrow::Cow<'a, str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamps: Option<Times>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Assets {
    large_image: &'static str,
    large_text: &'static str,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Times {
    start: i64,
}
#[derive(Deserialize)]
struct Reply {
    evt: Option<String>,
    nonce: Option<String>,
}

/// Discord refuses texts shorter than 2 and longer than 128 characters.
fn fit(text: &str) -> std::borrow::Cow<'_, str> {
    let count = text.chars().count();
    if count < 2 {
        format!("{text:\u{2800}<2}").into()
    } else if count > 128 {
        text.chars()
            .take(127)
            .chain(['…'])
            .collect::<String>()
            .into()
    } else {
        text.into()
    }
}
/// What may be shown right now, or nothing.
fn allowed<'a>(activity: Option<&'a Activity>, settings: &Settings) -> Option<Shown<'a>> {
    let privacy = &settings.privacy;
    let activity = activity.filter(|_| privacy.discord && !privacy.incognito)?;
    let named = privacy.discord_title && !activity.title.is_empty();
    Some(Shown {
        kind: WATCHING,
        assets: Assets {
            large_image: ICON,
            large_text: "Sumiya",
        },
        details: fit(if named {
            &activity.title
        } else {
            &activity.generic
        }),
        state: Some(&activity.chapter)
            .filter(|c| named && !c.is_empty())
            .map(|c| fit(c)),
        timestamps: activity.since.map(|t| Times { start: t.0 }),
    })
}

/// Shows what is being read for as long as it exists.
#[derive(Clone)]
pub struct Presence {
    wanted: watch::Sender<Option<Activity>>,
    link: watch::Receiver<Link>,
}

impl Presence {
    pub fn start(exec: &Exec, settings: SettingsSource) -> Self {
        Self::on(exec, settings, line::places())
    }
    /// `places` are where Discord may listen, each without the number it ends with.
    fn on(exec: &Exec, settings: SettingsSource, places: Vec<String>) -> Self {
        let (tx, rx) = watch::channel(None);
        let (tell, link) = watch::channel(Link::Quiet);
        let bus = exec.clone();
        exec.service("discord", move |stop| async move {
            let tell = |now: Link| {
                if tell.send_replace(now) != now {
                    tracing::info!(status = ?now, "Discord");
                    bus.emit(Event::Status);
                }
            };
            tokio::select! {
                () = serve(rx, &settings, &places, &stop, tell) => {}
                // `serve` takes the status away before it ends; this is for when
                // Discord does not answer.
                () = async { stop.cancelled().await; tokio::time::sleep(Duration::from_millis(800)).await } => {}
            }
        });
        Self { wanted: tx, link }
    }
    /// Never waits. `None` takes the status away.
    pub fn show(&self, activity: Option<Activity>) {
        self.wanted.send_if_modified(|now| {
            let changed = *now != activity;
            *now = activity;
            changed
        });
    }
    /// Look at the settings again.
    pub fn refresh(&self) {
        self.wanted.send_modify(|_| {});
    }
    pub fn link(&self) -> Link {
        *self.link.borrow()
    }
}

struct Session {
    line: Line,
    client: String,
    text: String,
    named: bool,
    next: Instant,
}

async fn serve(
    mut wanted: watch::Receiver<Option<Activity>>,
    settings: &SettingsSource,
    places: &[String],
    stop: &sumiya_core::CancellationToken,
    tell: impl Fn(Link),
) {
    let mut session: Option<Session> = None;
    let mut retry: Option<Instant> = None;
    loop {
        // Consume the wake-up before reading the settings. Otherwise a refresh
        // between those two reads could leave a private title on display.
        let activity = wanted.borrow_and_update().clone();
        let closing = stop.is_cancelled() || wanted.has_changed().is_err();
        let now = settings();
        let shown = allowed(activity.as_ref().filter(|_| !closing), &now);
        let client = now
            .tracking
            .clients
            .get("discord")
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
            .unwrap_or(APPLICATION);
        if session
            .as_ref()
            .is_some_and(|s| shown.is_none() || s.client != client)
            && let Some(mut old) = session.take()
        {
            if !old.text.is_empty() {
                let _ = set(&mut old.line, None).await;
            }
            let _ = send(&mut old.line, CLOSE, b"{}").await;
            tell(Link::Quiet);
        }
        let mut wake = None;
        if let Some(shown) = shown {
            if let Some(open) = &mut session {
                let text = serde_json::to_string(&shown).unwrap_or_default();
                if text != open.text {
                    // Coalesce chapter changes, but never delay hiding the title.
                    if open.next > Instant::now() && (!open.named || now.privacy.discord_title) {
                        wake = Some(open.next);
                    } else {
                        match set(&mut open.line, Some(shown)).await {
                            Ok(true) => {
                                open.text = text;
                                open.named = now.privacy.discord_title;
                                open.next = Instant::now() + BETWEEN;
                                tell(Link::Shown);
                            }
                            result => {
                                // A rejected replacement must not leave the old title up.
                                let status = match result {
                                    Err(e) => {
                                        tracing::debug!("Discord went away: {e}");
                                        Link::Absent
                                    }
                                    Ok(_) => Link::Refused,
                                };
                                session = None;
                                retry = Some(Instant::now() + RETRY);
                                tell(status);
                                continue;
                            }
                        }
                    }
                }
            } else if retry.is_some_and(|t| t > Instant::now()) {
                wake = retry;
            } else {
                match connect(places, client).await {
                    Ok(line) => {
                        session = Some(Session {
                            line,
                            client: client.to_owned(),
                            text: String::new(),
                            named: false,
                            next: Instant::now(),
                        });
                        retry = None;
                    }
                    Err(e) => {
                        tracing::debug!("Discord not reached: {e}");
                        tell(match e.kind() {
                            io::ErrorKind::NotFound | io::ErrorKind::TimedOut => Link::Absent,
                            _ => Link::Refused,
                        });
                        retry = Some(Instant::now() + RETRY);
                    }
                }
                // The handshake can take seconds. Never send the activity from
                // before it: the reader may have closed it or gone incognito.
                continue;
            }
        } else {
            retry = None;
            tell(Link::Quiet);
            if closing {
                return;
            }
        }
        tokio::select! {
            _ = wanted.changed() => {}
            () = stop.cancelled() => {}
            () = tokio::time::sleep_until(wake.unwrap_or_else(Instant::now)), if wake.is_some() => {}
            heard = stir(session.as_ref().map(|s| &s.line)), if session.is_some() => {
                let left = match (heard, &mut session) {
                    (Ok((head, got)), Some(open)) => heed(&mut open.line, head, got).await.err(),
                    (Err(e), _) => Some(e),
                    (Ok(_), None) => None,
                };
                if let Some(e) = left {
                    tracing::debug!("Discord went away: {e}");
                    session = None;
                    tell(Link::Absent);
                }
            }
        }
    }
}

async fn connect(places: &[String], client: &str) -> io::Result<Line> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for name in places
        .iter()
        .flat_map(|place| (0..10).map(move |n| format!("{place}{n}")))
    {
        match line::open(&name).await {
            Ok(mut open) => {
                let hello = serde_json::to_vec(&Hello {
                    v: 1,
                    client_id: client,
                })?;
                send(&mut open, HANDSHAKE, &hello).await?;
                // Answers with READY, or closes when the identifier is unknown.
                if !receive(&mut open, None).await? {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                return Ok(open);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}
/// Waits until Discord says something without being asked, for hours if need be, and
/// returns the first bytes of it. An error means that it is gone. The wait can be given up
/// at any moment: whoever gets the bytes has to read the rest.
async fn stir(line: Option<&Line>) -> io::Result<([u8; 8], usize)> {
    let Some(open) = line else {
        return std::future::pending().await;
    };
    let mut head = [0u8; 8];
    loop {
        open.readable().await?;
        // A pipe that was just read counts as readable once more, with nothing in it.
        match open.try_read(&mut head) {
            Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
            Ok(n) => return Ok((head, n)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
}
/// Reads the rest of what [`stir`] found. Only a farewell matters, and a question.
async fn heed(open: &mut Line, mut head: [u8; 8], got: usize) -> io::Result<()> {
    let rest = tokio::time::timeout(ANSWER, open.read_exact(&mut head[got..]));
    rest.await??;
    match body(open, head).await? {
        (PING, body) => send(open, PONG, &body).await,
        (CLOSE, _) => Err(io::ErrorKind::ConnectionAborted.into()),
        _ => Ok(()),
    }
}
/// Whether Discord took it.
async fn set(open: &mut Line, activity: Option<Shown<'_>>) -> io::Result<bool> {
    let nonce = crate::oauth::random_text().map_err(io::Error::other)?;
    let command = serde_json::to_vec(&Command {
        cmd: "SET_ACTIVITY",
        args: Args {
            pid: std::process::id(),
            activity,
        },
        nonce: &nonce,
    })?;
    send(open, FRAME, &command).await?;
    let taken = receive(open, Some(&nonce)).await?;
    if !taken {
        tracing::warn!("Discord refused the status");
    }
    Ok(taken)
}
async fn send(open: &mut Line, kind: u32, body: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(body.len() + 8);
    frame.extend_from_slice(&kind.to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(body);
    tokio::time::timeout(ANSWER, open.write_all(&frame)).await?
}
/// The next frame, whatever it is.
async fn hear(open: &mut Line) -> io::Result<(u32, Vec<u8>)> {
    let mut head = [0u8; 8];
    tokio::time::timeout(ANSWER, open.read_exact(&mut head)).await??;
    body(open, head).await
}
/// What follows the first eight bytes of a frame.
async fn body(open: &mut Line, head: [u8; 8]) -> io::Result<(u32, Vec<u8>)> {
    let kind = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    if size > MAX_FRAME {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; size as usize];
    tokio::time::timeout(ANSWER, open.read_exact(&mut body)).await??;
    Ok((kind, body))
}
/// Wait for READY or the answer to this command. Dispatches and pings neither
/// acknowledge a command nor extend its deadline.
async fn receive(open: &mut Line, nonce: Option<&str>) -> io::Result<bool> {
    tokio::time::timeout(ANSWER, async {
        loop {
            match hear(open).await? {
                (FRAME, body) => {
                    let reply: Reply = serde_json::from_slice(&body)?;
                    if reply.nonce.as_deref() != nonce {
                        continue;
                    }
                    if reply.evt.as_deref() == Some("ERROR") {
                        return Ok(false);
                    }
                    if nonce.is_some() || reply.evt.as_deref() == Some("READY") {
                        return Ok(true);
                    }
                }
                (PING, body) => send(open, PONG, &body).await?,
                (CLOSE, _) => return Err(io::Error::from(io::ErrorKind::ConnectionAborted)),
                _ => {}
            }
        }
    })
    .await?
}

/// The named pipe of Windows.
#[cfg(windows)]
mod line {
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

    pub type Line = NamedPipeClient;
    pub fn places() -> Vec<String> {
        vec![r"\\.\pipe\discord-ipc-".to_owned()]
    }
    pub async fn open(name: &str) -> std::io::Result<Line> {
        ClientOptions::new().open(name)
    }
}
/// The socket of everyone else.
#[cfg(not(windows))]
mod line {
    use std::{io, path::PathBuf};
    use tokio::net::UnixStream;

    pub type Line = UnixStream;
    /// In the folder of the session, or where a Flatpak or a Snap sees that folder.
    pub fn places() -> Vec<String> {
        const INSIDE: [&str; 5] = [
            "",
            "app/com.discordapp.Discord",
            "app/com.discordapp.DiscordCanary",
            "app/dev.vencord.Vesktop",
            "snap.discord",
        ];
        ["XDG_RUNTIME_DIR", "TMPDIR"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .chain([PathBuf::from("/tmp")])
            .flat_map(|folder| INSIDE.map(|inside| folder.join(inside).join("discord-ipc-")))
            .filter_map(|place| place.into_os_string().into_string().ok())
            .collect()
    }
    pub async fn open(name: &str) -> io::Result<Line> {
        UnixStream::connect(name).await.map_err(|e| match e.kind() {
            // Left behind by a Discord that ended.
            io::ErrorKind::ConnectionRefused => io::ErrorKind::NotFound.into(),
            _ => e,
        })
    }
}
use line::Line;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use sumiya_exec::ExecConfig;

    #[cfg(windows)]
    mod discord {
        use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
        pub type Server = NamedPipeServer;
        pub struct Place(String);
        pub fn place() -> (Place, String) {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let name = format!(
                r"\\.\pipe\sumiya-test-{}-{}-",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            (Place(format!("{name}0")), name)
        }
        /// Listens at once; the answer comes when somebody connects.
        pub fn listen(place: &Place) -> impl Future<Output = Server> + use<> {
            let server = ServerOptions::new().create(&place.0).unwrap();
            async move {
                server.connect().await.unwrap();
                server
            }
        }
    }
    #[cfg(not(windows))]
    mod discord {
        use tokio::net::{UnixListener, UnixStream};
        pub type Server = UnixStream;
        pub struct Place(tempfile::TempDir);
        pub fn place() -> (Place, String) {
            let folder = tempfile::tempdir().unwrap();
            let name = folder.path().join("discord-ipc-");
            (Place(folder), name.into_os_string().into_string().unwrap())
        }
        pub fn listen(place: &Place) -> impl Future<Output = Server> + use<> {
            let path = place.0.path().join("discord-ipc-0");
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(path).unwrap();
            async move { listener.accept().await.unwrap().0 }
        }
    }
    use discord::Server;

    async fn frame(server: &mut Server) -> (u32, serde_json::Value) {
        let mut head = [0u8; 8];
        server.read_exact(&mut head).await.unwrap();
        let size = u32::from_le_bytes(head[4..].try_into().unwrap());
        let mut body = vec![0; size as usize];
        server.read_exact(&mut body).await.unwrap();
        (
            u32::from_le_bytes(head[..4].try_into().unwrap()),
            serde_json::from_slice(&body).unwrap(),
        )
    }
    async fn answer(server: &mut Server, body: &str) {
        let mut out = FRAME.to_le_bytes().to_vec();
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body.as_bytes());
        server.write_all(&out).await.unwrap();
    }
    async fn accept(server: &mut Server, command: &serde_json::Value) {
        let reply = serde_json::json!({"cmd":"SET_ACTIVITY","evt":null,"nonce":command["nonce"]});
        answer(server, &reply.to_string()).await;
    }
    fn reading() -> Activity {
        Activity {
            generic: "Legge un manga".into(),
            title: "Berserk".into(),
            chapter: "Capitolo 3".into(),
            since: Some(Timestamp(100)),
        }
    }

    #[test]
    fn titles_are_shown_only_when_allowed() {
        let mut s = Settings::default();
        let a = reading();
        assert_eq!(allowed(Some(&a), &s), None);
        s.privacy.discord = true;
        let shown = allowed(Some(&a), &s).unwrap();
        assert_eq!((&*shown.details, &shown.state), ("Legge un manga", &None));
        s.privacy.discord_title = true;
        assert_eq!(allowed(Some(&a), &s).unwrap().details, "Berserk");
        s.privacy.incognito = true;
        assert_eq!(allowed(Some(&a), &s), None);
        assert_eq!(fit("x").chars().count(), 2);
        assert_eq!(fit(&"è".repeat(300)).chars().count(), 128);
    }

    /// Version 0.3.0 had a switch and no identifier, so it never showed anything.
    #[test]
    fn sumiya_is_registered() {
        assert!((17..=20).contains(&APPLICATION.len()));
        assert!(APPLICATION.bytes().all(|b| b.is_ascii_digit()));
    }

    #[test]
    fn the_whole_conversation() {
        let exec = Exec::new(ExecConfig {
            async_threads: 2,
            cpu_threads: 1,
            disk_threads: 1,
        })
        .unwrap();
        let mut start = Settings::default();
        start.privacy.discord = true;
        start.privacy.discord_title = true;
        start.tracking.clients.insert("discord".into(), "42".into());
        let settings = Arc::new(Mutex::new(Arc::new(start)));
        let shared = settings.clone();
        let source: SettingsSource = Arc::new(move || shared.lock().unwrap().clone());
        let (place, name) = discord::place();
        exec.block_on(async {
            let waiting = discord::listen(&place);
            let presence = Presence::on(&exec, source, vec![name]);
            presence.show(Some(reading()));
            let talk = async {
                let mut server = waiting.await;
                let (kind, hello) = frame(&mut server).await;
                assert_eq!((kind, hello["client_id"].as_str()), (HANDSHAKE, Some("42")));
                answer(&mut server, r#"{"cmd":"DISPATCH","evt":"READY"}"#).await;
                let (_, set) = frame(&mut server).await;
                assert_eq!(set["cmd"], "SET_ACTIVITY");
                assert_eq!(set["args"]["activity"]["details"], "Berserk");
                assert_eq!(set["args"]["activity"]["timestamps"]["start"], 100);
                answer(&mut server, r#"{"evt":"ERROR","nonce":"unrelated"}"#).await;
                accept(&mut server, &set).await;
                let mut link = presence.link.clone();
                link.wait_for(|s| *s == Link::Shown).await.unwrap();
                // Discord has nothing to say for hours, and that is no reason to leave.
                let quiet = tokio::time::timeout(ANSWER * 4, frame(&mut server)).await;
                assert!(quiet.is_err(), "{quiet:?}");
                assert_eq!(presence.link(), Link::Shown);
                // Asked whether it is there, Sumiya answers and stays.
                server.write_all(&[3, 0, 0, 0, 2, 0]).await.unwrap();
                tokio::time::sleep(Duration::from_millis(30)).await;
                server.write_all(b"\0\0{}").await.unwrap();
                assert_eq!(frame(&mut server).await.0, PONG);
                assert_eq!(presence.link(), Link::Shown);
                // Discord is closed and opened again: the status comes back on its own.
                let next = discord::listen(&place);
                drop(server);
                let mut server = next.await;
                assert_eq!(frame(&mut server).await.0, HANDSHAKE);
                answer(&mut server, r#"{"cmd":"DISPATCH","evt":"READY"}"#).await;
                let (_, again) = frame(&mut server).await;
                assert_eq!(again["args"]["activity"]["details"], "Berserk");
                accept(&mut server, &again).await;
                // Incognito takes the status away without anyone calling `show`.
                let mut hidden = Settings::clone(&settings.lock().unwrap());
                hidden.privacy.incognito = true;
                *settings.lock().unwrap() = Arc::new(hidden);
                presence.refresh();
                let (_, clear) = frame(&mut server).await;
                assert!(clear["args"]["activity"].is_null(), "{clear}");
                accept(&mut server, &clear).await;
                assert_eq!(frame(&mut server).await.0, CLOSE);
                link.wait_for(|s| *s == Link::Quiet).await.unwrap();
            };
            tokio::time::timeout(Duration::from_secs(20), talk)
                .await
                .unwrap();
        });
        assert!(exec.shutdown(Duration::from_secs(5)));
    }

    #[test]
    fn privacy_during_handshake_and_last_handle_closing() {
        let exec = Exec::new(ExecConfig {
            async_threads: 1,
            cpu_threads: 1,
            disk_threads: 1,
        })
        .unwrap();
        let mut start = Settings::default();
        start.privacy.discord = true;
        start.privacy.discord_title = true;
        let settings = Arc::new(Mutex::new(Arc::new(start)));
        let shared = settings.clone();
        let source: SettingsSource = Arc::new(move || shared.lock().unwrap().clone());
        let (place, name) = discord::place();
        exec.block_on(async {
            let talk = async {
                let waiting = discord::listen(&place);
                let presence = Presence::on(&exec, source, vec![name]);
                presence.show(Some(reading()));
                let mut server = waiting.await;
                assert_eq!(frame(&mut server).await.0, HANDSHAKE);
                Arc::make_mut(&mut *settings.lock().unwrap())
                    .privacy
                    .discord_title = false;
                presence.refresh();
                answer(&mut server, r#"{"cmd":"DISPATCH","evt":"READY"}"#).await;
                let (_, set) = frame(&mut server).await;
                assert_eq!(set["args"]["activity"]["details"], "Legge un manga");
                assert!(set["args"]["activity"].get("state").is_none());
                accept(&mut server, &set).await;
                drop(presence);
                let (_, clear) = frame(&mut server).await;
                assert!(clear["args"]["activity"].is_null());
                accept(&mut server, &clear).await;
                assert_eq!(frame(&mut server).await.0, CLOSE);
            };
            tokio::time::timeout(Duration::from_secs(3), talk)
                .await
                .unwrap();
        });
        assert!(exec.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn nobody_listening_is_not_a_problem() {
        let exec = Exec::new(ExecConfig {
            async_threads: 1,
            cpu_threads: 1,
            disk_threads: 1,
        })
        .unwrap();
        let mut s = Settings::default();
        s.privacy.discord = true;
        s.tracking.clients.insert("discord".into(), "42".into());
        let s = Arc::new(s);
        let presence = Presence::on(
            &exec,
            Arc::new(move || s.clone()),
            vec![if cfg!(windows) {
                r"\\.\pipe\sumiya-nobody-".to_owned()
            } else {
                "/nonexistent/sumiya-nobody-".to_owned()
            }],
        );
        for _ in 0..100 {
            presence.show(Some(reading()));
        }
        exec.block_on(async {
            let mut link = presence.link.clone();
            tokio::time::timeout(Duration::from_secs(3), async {
                link.wait_for(|s| *s == Link::Absent).await.unwrap();
                presence.show(None);
                link.wait_for(|s| *s == Link::Quiet).await.unwrap();
            })
            .await
            .unwrap();
        });
        assert!(exec.shutdown(Duration::from_secs(3)));
    }
}
