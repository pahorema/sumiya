//! "Reading…" in Discord, over the pipe its desktop client listens on. A failure here
//! is never anyone's problem: Discord may be closed, missing or restarting.
use crate::service::SettingsSource;
use serde::{Deserialize, Serialize};
use std::{io, time::Duration};
use sumiya_core::{Settings, Timestamp};
use sumiya_exec::Exec;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{ClientOptions, NamedPipeClient},
    sync::watch,
    time::Instant,
};

const PIPE: &str = r"\\.\pipe\discord-ipc-";
/// Discord takes five changes every twenty seconds and drops the rest.
const BETWEEN: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(30);
const ANSWER: Duration = Duration::from_secs(5);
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

#[derive(Serialize)]
struct Hello<'a> {
    v: u8,
    client_id: &'a str,
}
#[derive(Serialize)]
struct Command<'a> {
    cmd: &'static str,
    args: Args<'a>,
    nonce: String,
}
#[derive(Serialize)]
struct Args<'a> {
    pid: u32,
    activity: Option<Shown<'a>>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Shown<'a> {
    details: std::borrow::Cow<'a, str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<std::borrow::Cow<'a, str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamps: Option<Times>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Times {
    start: i64,
}
#[derive(Deserialize)]
struct Reply {
    evt: Option<String>,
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
    let timestamps = activity.since.map(|t| Times { start: t.0 });
    Some(if privacy.discord_title && !activity.title.is_empty() {
        Shown {
            details: fit(&activity.title),
            state: Some(&activity.chapter)
                .filter(|c| !c.is_empty())
                .map(|c| fit(c)),
            timestamps,
        }
    } else {
        Shown {
            details: fit(&activity.generic),
            state: None,
            timestamps,
        }
    })
}

/// Shows what is being read for as long as it exists.
#[derive(Clone)]
pub struct Presence(watch::Sender<Option<Activity>>);

impl Presence {
    /// The identifier of the Discord application comes from the settings, under
    /// `tracking.clients.discord`. Without one nothing is ever shown.
    pub fn start(exec: &Exec, settings: SettingsSource) -> Self {
        Self::on(exec, settings, PIPE.to_owned())
    }
    fn on(exec: &Exec, settings: SettingsSource, pipe: String) -> Self {
        let (tx, rx) = watch::channel(None);
        exec.service("discord", move |stop| async move {
            tokio::select! {
                () = serve(rx, &settings, &pipe, &stop) => {}
                // `serve` takes the status away before it ends; this is for when
                // Discord does not answer.
                () = async { stop.cancelled().await; tokio::time::sleep(Duration::from_millis(800)).await } => {}
            }
        });
        Self(tx)
    }
    /// Never waits. `None` takes the status away.
    pub fn show(&self, activity: Option<Activity>) {
        self.0.send_if_modified(|now| {
            let changed = *now != activity;
            *now = activity;
            changed
        });
    }
    /// Look at the settings again.
    pub fn refresh(&self) {
        self.0.send_modify(|_| {});
    }
}

async fn serve(
    mut wanted: watch::Receiver<Option<Activity>>,
    settings: &SettingsSource,
    pipe: &str,
    stop: &sumiya_core::CancellationToken,
) {
    let mut line: Option<NamedPipeClient> = None;
    let mut failed: Option<Instant> = None;
    let mut shown_text = String::new();
    loop {
        let now = settings();
        let closing = stop.is_cancelled();
        let activity = wanted.borrow_and_update().clone();
        let shown = allowed(activity.as_ref().filter(|_| !closing), &now);
        let text = shown
            .as_ref()
            .and_then(|s| serde_json::to_string(s).ok())
            .unwrap_or_default();
        let client = now
            .tracking
            .clients
            .get("discord")
            .map(|c| c.trim())
            .filter(|c| !c.is_empty());
        if text != shown_text || line.is_none() && shown.is_some() {
            let due = failed.is_none_or(|t| t.elapsed() >= RETRY);
            if line.is_none()
                && shown.is_some()
                && due
                && let Some(client) = client
            {
                match connect(pipe, client).await {
                    Ok(open) => {
                        line = Some(open);
                        failed = None;
                    }
                    Err(e) => {
                        tracing::debug!("Discord not reached: {e}");
                        failed = Some(Instant::now());
                    }
                }
            }
            if let Some(open) = &mut line {
                match set(open, shown).await {
                    Ok(()) => shown_text = text,
                    Err(e) => {
                        tracing::debug!("Discord went away: {e}");
                        line = None;
                        shown_text.clear();
                        failed = Some(Instant::now());
                    }
                }
            }
            // Nothing to show: leave Discord alone altogether.
            if shown_text.is_empty()
                && let Some(mut open) = line.take()
            {
                let _ = send(&mut open, CLOSE, b"{}").await;
            }
        }
        if closing {
            return;
        }
        let retry =
            line.is_none() && allowed(activity.as_ref(), &now).is_some() && client.is_some();
        tokio::select! {
            changed = wanted.changed() => if changed.is_err() {
                // The last handle is gone: only the farewell is left.
                stop.cancelled().await;
                continue;
            },
            () = stop.cancelled() => continue,
            () = tokio::time::sleep(RETRY), if retry => continue,
        }
        // Several changes in a row become one.
        tokio::select! {
            () = tokio::time::sleep(BETWEEN) , if line.is_some() => {}
            () = std::future::ready(()), if line.is_none() => {}
            () = stop.cancelled() => {}
        }
    }
}

async fn connect(pipe: &str, client: &str) -> io::Result<NamedPipeClient> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for n in 0..10 {
        match ClientOptions::new().open(format!("{pipe}{n}")) {
            Ok(mut open) => {
                let hello = serde_json::to_vec(&Hello {
                    v: 1,
                    client_id: client,
                })?;
                send(&mut open, HANDSHAKE, &hello).await?;
                // Answers with READY, or closes when the identifier is unknown.
                receive(&mut open).await?;
                return Ok(open);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}
async fn set(open: &mut NamedPipeClient, activity: Option<Shown<'_>>) -> io::Result<()> {
    let nonce = crate::oauth::random_text().map_err(io::Error::other)?;
    let command = serde_json::to_vec(&Command {
        cmd: "SET_ACTIVITY",
        args: Args {
            pid: std::process::id(),
            activity,
        },
        nonce,
    })?;
    send(open, FRAME, &command).await?;
    let reply = receive(open).await?;
    if reply.evt.as_deref() == Some("ERROR") {
        tracing::debug!("Discord refused the status");
    }
    Ok(())
}
async fn send(open: &mut NamedPipeClient, kind: u32, body: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(body.len() + 8);
    frame.extend_from_slice(&kind.to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(body);
    tokio::time::timeout(ANSWER, open.write_all(&frame)).await?
}
async fn receive(open: &mut NamedPipeClient) -> io::Result<Reply> {
    loop {
        let read = async {
            let mut head = [0u8; 8];
            open.read_exact(&mut head).await?;
            let kind = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
            let size = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
            if size > MAX_FRAME {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
            let mut body = vec![0; size as usize];
            open.read_exact(&mut body).await?;
            Ok((kind, body))
        };
        let (kind, body) = tokio::time::timeout(ANSWER, read).await??;
        match kind {
            FRAME => return Ok(serde_json::from_slice(&body)?),
            PING => send(open, PONG, &body).await?,
            CLOSE => return Err(io::Error::from(io::ErrorKind::ConnectionAborted)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use sumiya_exec::ExecConfig;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    async fn frame(server: &mut NamedPipeServer) -> (u32, serde_json::Value) {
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
    async fn answer(server: &mut NamedPipeServer, body: &str) {
        let mut out = FRAME.to_le_bytes().to_vec();
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body.as_bytes());
        server.write_all(&out).await.unwrap();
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
        let pipe = format!(r"\\.\pipe\sumiya-test-{}-", std::process::id());
        exec.block_on(async {
            let mut server = ServerOptions::new().create(format!("{pipe}0")).unwrap();
            let presence = Presence::on(&exec, source, pipe.clone());
            presence.show(Some(reading()));
            let talk = async {
                server.connect().await.unwrap();
                let (kind, hello) = frame(&mut server).await;
                assert_eq!((kind, hello["client_id"].as_str()), (HANDSHAKE, Some("42")));
                answer(&mut server, r#"{"cmd":"DISPATCH","evt":"READY"}"#).await;
                let (_, set) = frame(&mut server).await;
                assert_eq!(set["cmd"], "SET_ACTIVITY");
                assert_eq!(set["args"]["activity"]["details"], "Berserk");
                assert_eq!(set["args"]["activity"]["timestamps"]["start"], 100);
                answer(&mut server, r#"{"cmd":"SET_ACTIVITY","evt":null}"#).await;
                // Incognito takes the status away without anyone calling `show`.
                let mut hidden = Settings::clone(&settings.lock().unwrap());
                hidden.privacy.incognito = true;
                *settings.lock().unwrap() = Arc::new(hidden);
                presence.refresh();
                let (_, clear) = frame(&mut server).await;
                assert!(clear["args"]["activity"].is_null(), "{clear}");
                answer(&mut server, r#"{"cmd":"SET_ACTIVITY","evt":null}"#).await;
                assert_eq!(frame(&mut server).await.0, CLOSE);
            };
            tokio::time::timeout(Duration::from_secs(20), talk)
                .await
                .unwrap();
        });
        assert!(exec.shutdown(Duration::from_secs(5)));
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
            r"\\.\pipe\sumiya-nobody-".to_owned(),
        );
        for _ in 0..100 {
            presence.show(Some(reading()));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert!(exec.shutdown(Duration::from_secs(3)));
    }
}
