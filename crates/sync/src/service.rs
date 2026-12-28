//! Synchronisation between computers through a place they all reach.
//!
//! All devices share `format.json`. Each writes a head listing its own files, one file
//! with everything it knows, and small files with what changed since. Forgetting a device
//! deletes its files. A folder copied around in any order works as well as a server:
//! a file that has not arrived yet is simply looked for again next time.
use crate::{
    crypt::{Key, Lock, random_name},
    engine::{Engine, LogEntry, Touched, last_serial, log, look, waiting},
    record::{Kind, Record, Section},
    remote::{DavLogin, Entry, Expect, Folder, MAX_FILE, Remote, Target, WebDav},
    tables::reads,
};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, Read, Write},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use sumiya_core::{
    BackupSettings, CancellationToken, Context, Ctl, Error, ErrorKind, Event, Priority, Result,
    SecretStore, Settings, Timestamp, digest, ensure,
};
use sumiya_database::{Database, OptionalExtension, Secrets, params, rusqlite};
use sumiya_exec::Exec;

/// Gives the settings in force right now.
pub type SettingsSource = Arc<dyn Fn() -> Arc<Settings> + Send + Sync>;

const FORMAT: &str = "format.json";
const VERSION: u32 = 1;
const STATE: &str = "sync/state";
/// After this many small files one large one replaces them.
const MAX_CHANGES: usize = 20;
/// Records handled in one go, so that nobody waits long for the database.
const GROUP: usize = 500;
/// Limits on what other devices may send.
const MAX_LINE: u64 = 16 << 20;
const MAX_PLAIN: u64 = 2 << 30;
const MAX_RECORDS: usize = 5_000_000;
/// Everything is compared again this often, whatever the dates say.
const THOROUGH: i64 = 86_400_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Format {
    format: String,
    version: u32,
    lock: Option<Lock>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Piece {
    name: String,
    /// The head's number once this file is part of it.
    seq: u64,
    bytes: u64,
    sha256: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Head {
    device: String,
    name: String,
    seq: u64,
    token: String,
    at: i64,
    snapshot: Option<Piece>,
    changes: Vec<Piece>,
}
/// Where this device stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct State {
    device: String,
    name: String,
    /// The place and the sections this state is about.
    place: String,
    seq: u64,
    token: String,
    /// The place holds everything this device knew when it counted `exported` changes.
    settled: bool,
    exported: i64,
    /// A head about to be written: number, token, and `exported` once it is there.
    next: Option<(u64, String, i64)>,
    /// Milliseconds of the last look at the tables, and of the last thorough one.
    captured: i64,
    compared: i64,
    done: Option<Timestamp>,
    /// Localisation key and detail, one per line.
    error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub seen: Timestamp,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SyncStatus {
    /// This device.
    pub device: String,
    pub name: String,
    pub others: Vec<Device>,
    pub last: Option<Timestamp>,
    pub error: Option<String>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Records that changed here because of other devices.
    pub received: u32,
    /// Records sent.
    pub sent: u32,
    /// Files other devices announced that have not arrived yet.
    pub pending: u32,
}

struct Inner {
    exec: Exec,
    db: Database,
    secrets: Secrets,
    settings: SettingsSource,
    turn: tokio::sync::Mutex<()>,
    /// Deriving the key is slow on purpose; once is enough.
    key: Mutex<Option<(String, Key)>>,
}
#[derive(Clone)]
pub struct SyncService(Arc<Inner>);

#[derive(Clone, Copy)]
struct Retirement<'a> {
    device: &'a str,
    incomplete: bool,
}

fn damaged(e: &Error) -> bool {
    matches!(e.kind(), ErrorKind::Corrupt | ErrorKind::Integrity)
}

fn sections(b: &BackupSettings) -> BTreeSet<Section> {
    let mut out = BTreeSet::new();
    if b.sync_library {
        out.extend([
            Section::Library,
            Section::Categories,
            Section::Tags,
            Section::Collections,
            Section::Tracking,
        ]);
    }
    if b.sync_progress {
        out.insert(Section::Progress);
    }
    if b.sync_settings {
        out.extend([Section::Settings, Section::Preferences]);
    }
    if b.sync_statistics {
        out.insert(Section::Statistics);
    }
    out
}
fn millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn pack(plain: &[u8], key: Option<&Key>, name: &str) -> Result<Vec<u8>> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(plain)?;
    finish(gz, key, name)
}
fn finish(gz: GzEncoder<Vec<u8>>, key: Option<&Key>, name: &str) -> Result<Vec<u8>> {
    let packed = gz.finish()?;
    let out = match key {
        Some(key) => key.seal(&packed, name)?,
        None => packed,
    };
    ensure!(
        out.len() as u64 <= MAX_FILE,
        Unsupported,
        "too much to synchronise"
    );
    Ok(out)
}
fn unpack(raw: Vec<u8>, key: Option<&Key>, name: &str) -> Result<impl BufRead + use<>> {
    let packed = match key {
        Some(key) => key.open(&raw, name)?,
        None => raw,
    };
    Ok(BufReader::new(GzDecoder::new(std::io::Cursor::new(packed))))
}
fn small<T: DeserializeOwned>(raw: Vec<u8>, key: Option<&Key>, name: &str) -> Result<T> {
    let mut text = Vec::new();
    unpack(raw, key, name)?
        .take(MAX_LINE + 1)
        .read_to_end(&mut text)
        .or_kind(ErrorKind::Corrupt, "compressed head")?;
    ensure!(
        text.len() as u64 <= MAX_LINE,
        Corrupt,
        "a head is too large"
    );
    Ok(serde_json::from_slice(&text)?)
}

/// Count the whole file, not just one batch. Never publish a file a peer
/// cannot read, or mistake a read limit for the end of a complete file.
#[derive(Default)]
struct Lines {
    line: Vec<u8>,
    count: usize,
    bytes: u64,
}
impl Lines {
    fn account(&mut self) -> Result<()> {
        let n = self.line.len() as u64;
        self.count += 1;
        self.bytes += n;
        ensure!(n <= MAX_LINE, Corrupt, "a record is too long");
        ensure!(
            self.bytes <= MAX_PLAIN,
            Corrupt,
            "too much uncompressed data"
        );
        ensure!(self.count <= MAX_RECORDS, Corrupt, "too many records");
        Ok(())
    }
    fn records(&mut self, input: &mut impl BufRead) -> Result<Vec<Record>> {
        #[derive(Deserialize)]
        struct Envelope {
            k: String,
        }
        let mut out = Vec::new();
        while out.len() < GROUP {
            self.line.clear();
            let n = input
                .by_ref()
                .take(MAX_LINE + 1)
                .read_until(b'\n', &mut self.line)
                .or_kind(ErrorKind::Corrupt, "compressed records")?;
            if n == 0 {
                break;
            }
            self.account()?;
            match serde_json::from_slice::<Record>(&self.line) {
                Ok(record) => out.push(record),
                Err(e) => {
                    // Ignore a kind added by a later version, not damage to a
                    // record we know. A damaged piece must never be acknowledged.
                    let envelope: Envelope = serde_json::from_slice(&self.line)?;
                    if Kind::ALL.iter().any(|kind| kind.as_str() == envelope.k) {
                        return Err(e.into());
                    }
                }
            }
        }
        Ok(out)
    }
}
/// `<device>.head`, sixteen hexadecimal digits. Copies made by cloud programs when they
/// find a conflict have other names.
fn head_of(name: &str) -> Option<&str> {
    let id = name.strip_suffix(".head")?;
    is_device(id).then_some(id)
}
fn is_device(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Only immutable files made by this protocol, never an arbitrary name with
/// the same prefix. Also used when removing obsolete files from a shared folder.
fn piece_of<'a>(name: &'a str, device: &str) -> Option<(u64, &'a str, bool)> {
    let rest = name.strip_prefix(device)?.strip_prefix('-')?;
    let (seq, rest) = rest.split_once('-')?;
    let (token, extension) = rest.split_once('.')?;
    if !is_device(token)
        || !matches!(extension, "all" | "log")
        || !seq.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((seq.parse().ok()?, token, extension == "all"))
}
fn read_head(raw: Vec<u8>, key: Option<&Key>, name: &str, device: &str) -> Result<Head> {
    let mut head: Head = small(raw, key, name)?;
    ensure!(head.device == device, Corrupt, "a head with another name");
    head.changes.sort_unstable_by_key(|p| p.seq);
    let mut previous = None;
    for (n, piece) in head.snapshot.iter().chain(&head.changes).enumerate() {
        let (seq, token, whole) =
            piece_of(&piece.name, device).or_kind(ErrorKind::Corrupt, "invalid piece name")?;
        ensure!(
            seq > 0
                && seq <= i64::MAX as u64
                && seq == piece.seq
                && whole == (n == 0)
                && piece.bytes <= MAX_FILE
                && previous.is_none_or(|(last, _)| seq == last + 1),
            Corrupt,
            "incomplete sequence of changes"
        );
        previous = Some((seq, token));
    }
    ensure!(
        head.snapshot.is_some() && previous == Some((head.seq, head.token.as_str())),
        Corrupt,
        "a head without its last change"
    );
    Ok(head)
}

impl SyncService {
    pub fn new(
        exec: Exec,
        db: Database,
        store: Arc<dyn SecretStore>,
        settings: SettingsSource,
    ) -> Self {
        Self(Arc::new(Inner {
            exec,
            secrets: Secrets::new(db.clone(), store),
            db,
            settings,
            turn: tokio::sync::Mutex::new(()),
            key: Mutex::default(),
        }))
    }
    async fn disk<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Inner) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let inner = self.0.clone();
        self.0
            .exec
            .disk(&Ctl::new(Priority::Background), move || f(&inner))
            .await
    }

    /// Synchronise from time to time while the application runs.
    pub fn start(&self) {
        let me = self.clone();
        self.0
            .exec
            .service("sync", move |stop| async move { me.serve(stop).await });
    }
    async fn serve(&self, stop: CancellationToken) {
        let mut wait = Duration::from_secs(20);
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(wait) => {}
            }
            let settings = (self.0.settings)();
            wait = Duration::from_secs(u64::from(settings.backup.sync_minutes.max(5)) * 60);
            if settings.backup.sync_target.is_none() || settings.network.offline {
                continue;
            }
            let ctl = Ctl::new(Priority::Background).cancel_with(stop.child_token());
            if let Err(e) = self.run(&ctl).await
                && !e.is_cancelled()
            {
                tracing::warn!("synchronisation: {e:#}");
            }
        }
    }

    /// Encrypt what is synchronised. Every device needs the same words. They only
    /// matter where nothing has been synchronised yet: an existing place keeps its own.
    pub async fn set_passphrase(&self, words: Option<String>) -> Result<()> {
        *self.key() = None;
        self.keep_secret("sync/passphrase", words.filter(|w| !w.is_empty()))
            .await
    }
    /// Check the address before saving it or any credentials.
    pub fn validate_target(&self, raw: &str) -> Result<()> {
        Target::parse(raw).map(drop)
    }
    /// The login belongs only to the WebDAV endpoint selected now.
    pub async fn set_login(&self, login: Option<(String, String)>) -> Result<()> {
        let Some((user, password)) = login else {
            return self.keep_secret("sync/webdav", None).await;
        };
        let settings = (self.0.settings)();
        let target = settings.backup.sync_target.as_deref().unwrap_or_default();
        self.set_login_for(target, user, password).await
    }
    /// Save a login before switching targets. Another window may be changing
    /// the current settings while the credentials are being stored.
    pub async fn set_login_for(&self, raw: &str, user: String, password: String) -> Result<()> {
        let Target::WebDav(url) = Target::parse(raw)? else {
            return Err(Error::new(ErrorKind::Invalid, "not a WebDAV address"));
        };
        let login = DavLogin {
            endpoint: url.into(),
            user,
            password,
        };
        self.keep_secret("sync/webdav", Some(serde_json::to_string(&login)?))
            .await
    }
    async fn keep_secret(&self, name: &'static str, value: Option<String>) -> Result<()> {
        self.disk(move |i| match value {
            Some(value) => i.secrets.put(name, &value),
            None => i.secrets.remove(name),
        })
        .await
    }
    fn key(&self) -> std::sync::MutexGuard<'_, Option<(String, Key)>> {
        self.0.key.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// What other devices call this one.
    pub async fn rename(&self, name: &str) -> Result<()> {
        let _turn = self.0.turn.lock().await;
        let mut state = self.state().await?;
        state.name = name.trim().chars().take(60).collect();
        // The new name travels with the next head.
        state.settled = false;
        self.keep(&state).await
    }

    pub async fn status(&self) -> Result<SyncStatus> {
        let state = self.state().await?;
        let others = self
            .disk(|i| {
                i.db.read(|db| {
                    Ok(db
                        .prepare("SELECT device,name,seen FROM sync_device ORDER BY name,device")?
                        .query_map([], |r| {
                            Ok(Device {
                                id: r.get(0)?,
                                name: r.get(1)?,
                                seen: Timestamp(r.get(2)?),
                            })
                        })?
                        .collect::<rusqlite::Result<_>>()?)
                })
            })
            .await?;
        Ok(SyncStatus {
            device: state.device,
            name: state.name,
            others,
            last: state.done,
            error: state.error,
        })
    }
    /// Changes that met another, newest first, and which one stayed.
    pub async fn log(&self) -> Result<Vec<LogEntry>> {
        self.disk(|i| i.db.read(log)).await
    }

    async fn state(&self) -> Result<State> {
        let found: Option<State> = self.disk(|i| i.db.get(STATE)).await?;
        if let Some(state) = found.filter(|s| is_device(&s.device)) {
            return Ok(state);
        }
        // Status and the first exchange can both arrive before a device exists.
        self.disk(|i| i.db.write(|tx| {
            let raw: Option<String> = tx.query_row("SELECT value FROM setting WHERE key=?", [STATE], |r| r.get(0)).optional()?;
            if let Some(raw) = raw {
                let state: State = serde_json::from_str(&raw)?;
                if is_device(&state.device) {
                    return Ok(state);
                }
            }
            let device = random_name()?;
            let state = State {
                name: format!("Sumiya {}", &device[..4]),
                device,
                ..State::default()
            };
            tx.execute(
                "INSERT INTO setting(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![STATE, serde_json::to_string(&state)?],
            )?;
            Ok(state)
        })).await
    }
    async fn keep(&self, state: &State) -> Result<()> {
        let state = state.clone();
        self.disk(move |i| i.db.set(STATE, &state)).await
    }

    async fn connect(
        &self,
        settings: &Settings,
        device: &str,
        ctl: &Ctl,
    ) -> Result<(Box<dyn Remote>, String)> {
        let raw = settings
            .backup
            .sync_target
            .clone()
            .filter(|t| !t.trim().is_empty())
            .or_kind(ErrorKind::Invalid, "no place to synchronise with")?;
        let remote: Box<dyn Remote> = match Target::parse(&raw)? {
            Target::Folder(path) => {
                let device = device.to_owned();
                Box::new(
                    self.0
                        .exec
                        .disk(ctl, move || Folder::open(&path, &device))
                        .await?,
                )
            }
            Target::WebDav(url) => {
                ensure!(!settings.network.offline, Offline, "offline mode is on");
                let login = self
                    .disk(|i| i.secrets.get("sync/webdav"))
                    .await?
                    .map(|l| serde_json::from_str(&l))
                    .transpose()?;
                Box::new(WebDav::open(&url, login, ctl).await?)
            }
        };
        Ok((remote, raw))
    }
    /// Agree on the format of the place, making it when this is the first device.
    async fn unlock(&self, remote: &dyn Remote, ctl: &Ctl) -> Result<(Option<Key>, String)> {
        let words = self.disk(|i| i.secrets.get("sync/passphrase")).await?;
        let raw = match remote.get(FORMAT, ctl).await? {
            Some((raw, _)) => raw,
            None => {
                let lock = match words.clone() {
                    Some(words) => Some(
                        self.0
                            .exec
                            .cpu(ctl, move || Ok(Lock::new(&words)?.0))
                            .await?,
                    ),
                    None => None,
                };
                let format = Format {
                    format: "sumiya-sync".to_owned(),
                    version: VERSION,
                    lock,
                };
                let raw = serde_json::to_vec(&format)?;
                match remote.put(FORMAT, raw.clone(), Expect::Absent, ctl).await {
                    Ok(_) => raw,
                    // Another device was a moment faster.
                    Err(e) if e.kind() == ErrorKind::Conflict => {
                        remote
                            .get(FORMAT, ctl)
                            .await?
                            .or_kind(ErrorKind::Conflict, "format of the place")?
                            .0
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        let format: Format = serde_json::from_slice(&raw)?;
        ensure!(
            format.format == "sumiya-sync",
            Corrupt,
            "not a place of ours"
        );
        ensure!(
            format.version == VERSION,
            Unsupported,
            "written by version {} of the format",
            format.version
        );
        let mark = digest(&raw);
        let key = match (format.lock, words) {
            (None, None) => None,
            // Better to stop than to write in clear what should be secret.
            (None, Some(_)) => {
                return Err(
                    Error::new(ErrorKind::Conflict, "the place is not encrypted")
                        .key("error-sync-plain"),
                );
            }
            (Some(_), None) => {
                return Err(Error::new(ErrorKind::Auth, "the place is encrypted")
                    .key("error-sync-passphrase"));
            }
            (Some(lock), Some(words)) => {
                let known = self
                    .key()
                    .as_ref()
                    .filter(|k| k.0 == mark)
                    .map(|k| k.1.clone());
                let key = match known {
                    Some(key) => key,
                    None => self.0.exec.cpu(ctl, move || lock.open(&words)).await?,
                };
                *self.key() = Some((mark.clone(), key.clone()));
                Some(key)
            }
        };
        Ok((key, mark))
    }

    /// Record local edits for the next exchange without contacting the shared place.
    pub async fn note_changes(&self, ctl: &Ctl) -> Result<()> {
        let _turn = self.0.turn.lock().await;
        let settings = (self.0.settings)();
        if settings
            .backup
            .sync_target
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
        {
            return Ok(());
        }
        ctl.check()?;
        let known: Option<State> = self.disk(|i| i.db.get(STATE)).await?;
        let Some(mut state) = known.filter(|s| is_device(&s.device) && s.seq > 0) else {
            return Ok(());
        };
        self.capture(&mut state, &sections(&settings.backup), ctl)
            .await
    }

    /// Exchange everything once.
    pub async fn run(&self, ctl: &Ctl) -> Result<SyncReport> {
        self.exchange(ctl, None).await
    }
    async fn exchange(&self, ctl: &Ctl, retiring: Option<Retirement<'_>>) -> Result<SyncReport> {
        let _turn = self.0.turn.lock().await;
        ctl.check()?;
        self.0.exec.emit(Event::Sync { running: true });
        let mut touched = Touched::default();
        let result = self.round(ctl, retiring, &mut touched).await;
        // A later failure must not hide groups that committed successfully.
        self.announce(&touched);
        let saved = async {
            let mut state = self.state().await?;
            match &result {
                Ok(_) => {
                    state.done = Some(Timestamp::now());
                    state.error = None;
                }
                Err(e) if e.is_cancelled() => return Ok(()),
                Err(e) => state.error = Some(format!("{}\n{e}", e.message_key())),
            }
            self.keep(&state).await
        }
        .await;
        self.0.exec.emit(Event::Sync { running: false });
        saved?;
        result
    }

    async fn round(
        &self,
        ctl: &Ctl,
        retiring: Option<Retirement<'_>>,
        touched: &mut Touched,
    ) -> Result<SyncReport> {
        // Never combine a new sharing policy with a connection to the old target.
        let settings = (self.0.settings)();
        let sections = sections(&settings.backup);
        let mut state = self.state().await?;
        ensure!(
            retiring.is_none_or(|r| r.device != state.device),
            Invalid,
            "this device is in use"
        );
        let (remote, target) = self.connect(&settings, &state.device, ctl).await?;
        let (key, mark) = self.unlock(remote.as_ref(), ctl).await?;
        let key = key.as_ref();
        // Recognise our last publication before resetting the export cursor.
        // A change of sections replaces our existing snapshot, not our identity.
        let own = self
            .recognise(remote.as_ref(), key, &mut state, ctl)
            .await?;
        let place = digest(format!("{target}\n{mark}\n{sections:?}").as_bytes());
        if state.place != place {
            // Another place, or another choice of what to share: nothing that was
            // exchanged so far says anything about it.
            state = State {
                device: state.device,
                name: state.name,
                seq: state.seq,
                token: state.token,
                place,
                ..State::default()
            };
            self.disk(|i| {
                i.db.write(|tx| {
                    tx.execute("DELETE FROM sync_device", [])?;
                    tx.execute("DELETE FROM setting WHERE key GLOB 'sync/applied/*'", [])?;
                    Ok(())
                })
            })
            .await?;
        }
        self.capture(&mut state, &sections, ctl).await?;

        let entries = remote.list(ctl).await?;
        let mut report = SyncReport::default();
        let mut retire_tag = None;
        for entry in &entries {
            let Some(device) = head_of(&entry.name).filter(|d| *d != state.device) else {
                continue;
            };
            ctl.check()?;
            let retiring = retiring.filter(|r| r.device == device);
            let discard = retiring.is_some_and(|r| r.incomplete);
            let received = async {
                let Some((raw, tag)) = remote.get(&entry.name, ctl).await? else {
                    return Ok(0);
                };
                if retiring.is_some() {
                    retire_tag = Some(tag);
                }
                let head = read_head(raw, key, &entry.name, device)?;
                self.receive(
                    remote.as_ref(),
                    key,
                    head,
                    &state,
                    &sections,
                    touched,
                    discard,
                    ctl,
                )
                .await
            }
            .await;
            // One broken device must not keep the others from meeting.
            let pending = match received {
                Ok(n) => n,
                Err(e)
                    if damaged(&e) && (retiring.is_none() || retire_tag.is_some())
                        || retiring.is_none() && e.kind() == ErrorKind::Unsupported =>
                {
                    tracing::warn!(device, "files of another device: {e:#}");
                    // Even a device whose first head cannot be read can be forgotten.
                    let id = device.to_owned();
                    self.disk(move |i| i.db.write(|tx| {
                        tx.execute(
                            "INSERT OR IGNORE INTO sync_device(device,name,seen) VALUES(?1,?1,unixepoch())",
                            [id],
                        )?;
                        Ok(())
                    })).await?;
                    1
                }
                Err(e) => return Err(e),
            };
            if retiring.is_some() {
                if pending > 0 && !discard {
                    return Err(Error::new(ErrorKind::Conflict, "files not yet received")
                        .key("error-sync-incomplete"));
                }
            } else {
                report.pending += pending;
            }
        }
        if touched.descriptions || !touched.kinds.is_empty() || state.compared == state.captured {
            let (device, exported, chosen) =
                (state.device.clone(), state.exported, sections.clone());
            let check = ctl.clone();
            let retried = self
                .disk(move |i| {
                    let mut touched = Touched::default();
                    for kind in Kind::ALL {
                        if !reads(kind, &chosen) {
                            continue;
                        }
                        let keys = i.db.read(|db| waiting(db, kind))?;
                        for keys in keys.chunks(GROUP) {
                            check.check()?;
                            i.db.write(|tx| {
                                engine(tx, &device, &chosen, exported).retry(
                                    kind,
                                    keys,
                                    &mut touched,
                                )
                            })?;
                        }
                    }
                    Ok(touched)
                })
                .await?;
            touched.records += retried.records;
            touched.kinds.extend(retried.kinds);
        }
        report.received = touched.records;
        // Imported fields have no local serial. Make them available to future
        // readers before removing the device that originally published them.
        if retire_tag.is_some() {
            state.settled = false;
        }
        report.sent = self
            .send(
                remote.as_ref(),
                key,
                &mut state,
                own,
                &entries,
                &sections,
                ctl,
            )
            .await?;
        if let Some(Retirement { device, .. }) = retiring {
            if let Some(tag) = retire_tag {
                // Remove the reference first: interruption leaves only unused
                // pieces, never a published head pointing to missing data.
                remote
                    .delete(&format!("{device}.head"), Some(&tag), ctl)
                    .await?;
                for entry in &entries {
                    if piece_of(&entry.name, device).is_some() {
                        remote.delete(&entry.name, None, ctl).await?;
                    }
                }
            }
            let id = device.to_owned();
            self.disk(move |i| {
                i.db.write(|tx| {
                    tx.execute(
                        "DELETE FROM setting WHERE key=?",
                        [format!("sync/applied/{id}")],
                    )?;
                    tx.execute("DELETE FROM sync_device WHERE device=?", [id])?;
                    Ok(())
                })
            })
            .await?;
        }
        Ok(report)
    }

    async fn capture(
        &self,
        state: &mut State,
        sections: &BTreeSet<Section>,
        ctl: &Ctl,
    ) -> Result<()> {
        let now = millis();
        let thorough =
            now < state.captured || now - state.compared > THOROUGH || state.captured == 0;
        // A few minutes of overlap: another process may still have been writing.
        let since = (!thorough).then(|| state.captured - 300_000);
        let (device, exported, chosen) = (state.device.clone(), state.exported, sections.clone());
        let ctl = ctl.clone();
        let initial = state.captured == 0;
        self.disk(move |i| {
            for kind in Kind::ALL {
                ctl.check()?;
                if !reads(kind, &chosen) {
                    continue;
                }
                // What the reader changes between one group and the next has a later
                // date, and is found next time.
                let mut look = i.db.read(|db| look(db, kind, since))?;
                if !initial {
                    // A first edit to an undated row is new, not part of the
                    // library that was already here at the first comparison.
                    for row in &mut look.rows {
                        if row.since == 0 {
                            row.since = now;
                        }
                    }
                }
                for rows in look.rows.chunks(GROUP) {
                    ctl.check()?;
                    i.db.write(|tx| engine(tx, &device, &chosen, exported).notice_all(kind, rows))?;
                }
                for keys in look.missing.chunks(GROUP) {
                    ctl.check()?;
                    i.db.write(|tx| engine(tx, &device, &chosen, exported).lost_all(kind, keys))?;
                }
            }
            Ok(())
        })
        .await?;
        state.captured = now;
        if thorough {
            state.compared = now;
        }
        self.keep(state).await
    }

    /// Read our own head back. When it is not the one we wrote last, this profile is a
    /// copy of another one, or an old copy of itself: it carries on as a new device,
    /// and the old one is read like any other.
    async fn recognise(
        &self,
        remote: &dyn Remote,
        key: Option<&Key>,
        state: &mut State,
        ctl: &Ctl,
    ) -> Result<Option<(Head, String)>> {
        let name = format!("{}.head", state.device);
        let Some((raw, tag)) = remote.get(&name, ctl).await? else {
            // Cleared away, or never written: everything has to be sent again.
            state.settled = false;
            state.exported = 0;
            state.next = None;
            return Ok(None);
        };
        let head = match read_head(raw, key, &name, &state.device) {
            Ok(head) => head,
            Err(e) if damaged(&e) => {
                tracing::warn!("replacing a damaged head: {e:#}");
                state.settled = false;
                state.exported = 0;
                state.next = None;
                return Ok(Some((Head::default(), tag)));
            }
            Err(e) => return Err(e),
        };
        if let Some((seq, token, exported)) = state.next.take()
            && head.seq == seq
            && head.token == token
        {
            // Written just before we were interrupted.
            (state.seq, state.token, state.exported) = (seq, token, exported);
            state.settled = head.name == state.name;
        }
        if head.seq == state.seq && head.token == state.token {
            return Ok(Some((head, tag)));
        }
        tracing::info!("another profile uses the identity of this device; taking a new one");
        state.device = random_name()?;
        state.seq = 0;
        state.settled = false;
        state.exported = 0;
        state.token = String::new();
        self.keep(state).await?;
        Ok(None)
    }

    /// Take over what another device has written since last time. Returns how many of
    /// its files have not arrived yet.
    async fn receive(
        &self,
        remote: &dyn Remote,
        key: Option<&Key>,
        head: Head,
        state: &State,
        sections: &BTreeSet<Section>,
        touched: &mut Touched,
        discard: bool,
        ctl: &Ctl,
    ) -> Result<u32> {
        let device = head.device.as_str();
        let (id, label, at) = (
            device.to_owned(),
            head.name.chars().take(60).collect::<String>(),
            head.at,
        );
        let (applied, last) = self.disk(move |i| {
            i.db.write(|tx| {
                let applied = tx.query_row(
                    "INSERT INTO sync_device(device,name,seen) VALUES(?,?,?)
                     ON CONFLICT(device) DO UPDATE SET name=excluded.name,seen=excluded.seen RETURNING applied",
                    params![id, label, at],
                    |r| r.get::<_, i64>(0),
                )?;
                let last: Option<String> = tx.query_row(
                    "SELECT json_extract(value,'$') FROM setting WHERE key=?",
                    [format!("sync/applied/{id}")],
                    |r| r.get(0),
                ).optional()?;
                Ok((applied as u64, last))
            })
        }).await?;
        // Cloned profiles can publish different histories at the same sequence
        // number. Only skip a prefix that contains the exact piece we applied.
        let pieces = head.snapshot.iter().chain(&head.changes);
        let skip = pieces
            .clone()
            .position(|p| p.seq == applied && last.as_ref() == Some(&p.name))
            .map_or(0, |n| n + 1);
        let mut missing = 0;
        for (n, piece) in pieces.enumerate().skip(skip) {
            ctl.check()?;
            let result: Result<bool> = async {
                let raw = remote.get(&piece.name, ctl).await?.map(|f| f.0);
                // Folders that are copied around may show the head before the files.
                let Some(raw) =
                    raw.filter(|r| r.len() as u64 == piece.bytes && digest(r) == piece.sha256)
                else {
                    return Ok(false);
                };
                let mut input = unpack(raw, key, &piece.name)?;
                let mut lines = Lines::default();
                loop {
                    ctl.check()?;
                    let (me, from) = (state.device.clone(), device.to_owned());
                    let (exported, chosen) = (state.exported, sections.clone());
                    let (rest, buffer, done, now) = self
                        .disk(move |i| {
                            let group = lines.records(&mut input)?;
                            let done = group.len() < GROUP;
                            let mut now = Touched::default();
                            if !group.is_empty() {
                                i.db.write(|tx| {
                                    engine(tx, &me, &chosen, exported)
                                        .absorb(group, &from, &mut now)
                                })?;
                            }
                            Ok((input, lines, done, now))
                        })
                        .await?;
                    touched.records += now.records;
                    touched.descriptions |= now.descriptions;
                    touched.kinds.extend(now.kinds);
                    if done {
                        break;
                    }
                    input = rest;
                    lines = buffer;
                }
                Ok(true)
            }
            .await;
            match result {
                Ok(false) if !discard => return Ok((1 + head.changes.len() - n) as u32),
                Err(e) if !discard || !damaged(&e) => return Err(e),
                Ok(false) | Err(_) => missing += 1,
                Ok(true) => {}
            }
            // On a confirmed retirement recover later changes as well, but
            // never acknowledge a gap if the retirement is interrupted.
            if missing != 0 {
                continue;
            }
            let (id, seq, file) = (device.to_owned(), piece.seq as i64, piece.name.clone());
            self.disk(move |i| {
                i.db.write(|tx| {
                    tx.execute(
                        "UPDATE sync_device SET applied=? WHERE device=?",
                        params![seq, id],
                    )?;
                    tx.execute(
                        "INSERT INTO setting(key,value) VALUES(?,json_quote(?)) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                        params![format!("sync/applied/{id}"), file],
                    )?;
                    Ok(())
                })
            })
            .await?;
        }
        Ok(missing)
    }

    /// Write what changed here, if anything did.
    async fn send(
        &self,
        remote: &dyn Remote,
        key: Option<&Key>,
        state: &mut State,
        own: Option<(Head, String)>,
        entries: &[Entry],
        sections: &BTreeSet<Section>,
        ctl: &Ctl,
    ) -> Result<u32> {
        let until = self.disk(|i| i.db.read(last_serial)).await?;
        if let Some((head, _)) = &own
            && head
                .snapshot
                .iter()
                .chain(&head.changes)
                .any(|piece| !entries.iter().any(|entry| entry.name == piece.name))
        {
            state.settled = false;
        }
        if own.is_some() && state.settled && until <= state.exported {
            return self.keep(state).await.map(|()| 0);
        }
        let (old, expect) = match own {
            Some((head, tag)) => (head, Expect::Tag(tag)),
            None => (Head::default(), Expect::Absent),
        };
        let small = old.changes.iter().map(|c| c.bytes).sum::<u64>();
        let whole = !state.settled
            || old.changes.len() >= MAX_CHANGES
            || old
                .snapshot
                .as_ref()
                .is_none_or(|s| small > s.bytes.max(1 << 16));
        let token = random_name()?;
        let last = state.seq.max(old.seq);
        ensure!(last < i64::MAX as u64, Corrupt, "sequence exhausted");
        let seq = last + 1;
        let name = format!(
            "{}-{seq}-{token}.{}",
            state.device,
            if whole { "all" } else { "log" }
        );
        let (data, sent) = self
            .collect(state, sections, whole, key.cloned(), name.clone(), ctl)
            .await?;
        let piece = Piece {
            name: name.clone(),
            seq,
            bytes: data.len() as u64,
            sha256: digest(&data),
        };
        remote.put(&name, data, Expect::Absent, ctl).await?;
        let mut head = Head {
            device: state.device.clone(),
            name: state.name.clone(),
            seq,
            token: token.clone(),
            at: Timestamp::now().0,
            ..old
        };
        if whole {
            head.snapshot = Some(piece);
            head.changes.clear();
        } else {
            head.changes.push(piece);
        }
        // Noted before it happens, so that an interruption is not mistaken for someone
        // else writing in our name.
        state.next = Some((seq, token.clone(), until));
        self.keep(state).await?;
        let file = format!("{}.head", state.device);
        let raw = pack(&serde_json::to_vec(&head)?, key, &file)?;
        remote.put(&file, raw, expect, ctl).await?;
        state.next = None;
        (state.seq, state.token, state.exported) = (seq, token, until);
        state.settled = true;
        self.keep(state).await?;

        // Files nobody will ask for any more. A device that reads an old head at this
        // very moment finds them gone and looks again next time.
        let used: BTreeSet<&str> = head
            .snapshot
            .iter()
            .chain(&head.changes)
            .map(|p| p.name.as_str())
            .collect();
        for entry in entries {
            if piece_of(&entry.name, &state.device).is_some_and(|(seq, _, _)| seq < head.seq)
                && !used.contains(entry.name.as_str())
                && let Err(e) = remote.delete(&entry.name, None, ctl).await
            {
                tracing::debug!("old file not deleted: {e}");
            }
        }
        Ok(sent)
    }
    async fn collect(
        &self,
        state: &State,
        sections: &BTreeSet<Section>,
        whole: bool,
        key: Option<Key>,
        name: String,
        ctl: &Ctl,
    ) -> Result<(Vec<u8>, u32)> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        let mut lines = Lines::default();
        // In the order they have to be written: titles before their chapters.
        for kind in Kind::ALL {
            if !reads(kind, sections) {
                continue;
            }
            let mut after = Some(String::new());
            while let Some(from) = after {
                ctl.check()?;
                let (device, exported, chosen) =
                    (state.device.clone(), state.exported, sections.clone());
                let (rest, last, buffer) = self
                    .disk(move |i| {
                        // A transaction that changes nothing, for the engine's sake.
                        let group = i.db.write(|tx| {
                            engine(tx, &device, &chosen, exported).outgoing(
                                kind,
                                whole,
                                &from,
                                GROUP * 4,
                            )
                        })?;
                        for record in group.iter().filter(|r| !r.fields.is_empty()) {
                            lines.line.clear();
                            serde_json::to_writer(&mut lines.line, record)?;
                            lines.line.push(b'\n');
                            lines.account()?;
                            gz.write_all(&lines.line)?;
                        }
                        Ok((gz, group.last().map(|r| r.key.clone()), lines))
                    })
                    .await?;
                gz = rest;
                lines = buffer;
                after = last;
            }
        }
        let data = self
            .0
            .exec
            .cpu(ctl, move || finish(gz, key.as_ref(), &name))
            .await?;
        Ok((data, lines.count as u32))
    }

    fn announce(&self, touched: &Touched) {
        let has = |k: &[Kind]| k.iter().any(|k| touched.kinds.contains(k));
        let mut events = Vec::new();
        if has(&[Kind::Manga, Kind::Chapter, Kind::Mark, Kind::Session]) {
            events.push(Event::Library);
        }
        if has(&[Kind::Category, Kind::Tag]) {
            events.push(Event::Categories);
        }
        if has(&[Kind::Collection]) {
            events.push(Event::Collections);
        }
        if has(&[Kind::Setting, Kind::Preference]) {
            events.push(Event::Settings);
        }
        for event in events {
            self.0.exec.emit(event);
        }
    }

    /// Retire a device only after publishing what it contributed here.
    pub async fn forget(&self, device: &str, ctl: &Ctl) -> Result<()> {
        ensure!(is_device(device), Invalid, "device");
        self.exchange(
            ctl,
            Some(Retirement {
                device,
                incomplete: false,
            }),
        )
        .await
        .map(drop)
    }

    /// The reader confirmed that any changes we cannot recover may be lost.
    pub async fn forget_incomplete(&self, device: &str, ctl: &Ctl) -> Result<()> {
        ensure!(is_device(device), Invalid, "device");
        self.exchange(
            ctl,
            Some(Retirement {
                device,
                incomplete: true,
            }),
        )
        .await
        .map(drop)
    }
}

fn engine<'a>(
    tx: &'a rusqlite::Transaction<'a>,
    device: &'a str,
    sections: &'a BTreeSet<Section>,
    exported: i64,
) -> Engine<'a> {
    Engine {
        tx,
        device,
        sections,
        now: millis(),
        exported,
        expired: Default::default(),
    }
}
