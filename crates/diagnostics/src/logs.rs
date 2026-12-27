//! Structured logs: one JSON object per line, a new file each day or every 8 MiB,
//! old files removed, secrets and personal paths masked before they reach the disk.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, OnceLock, PoisonError},
    thread::JoinHandle,
    time::{Duration, SystemTime},
};
use sumiya_core::{Context, ErrorKind, Result, Timestamp};
use tracing_subscriber::{
    EnvFilter, Registry, layer::SubscriberExt, reload, util::SubscriberInitExt,
};

const FILE_LIMIT: u64 = 8 << 20;
const QUEUE_LIMIT: usize = 4 << 20;

#[derive(Clone, Debug)]
pub struct LogConfig {
    pub dir: PathBuf,
    /// error, warn, info, debug, trace, or a full filter expression.
    pub level: String,
    /// Distinguishes the files of worker processes.
    pub name: &'static str,
}

/// Writes what is left when dropped.
pub struct LogGuard {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}
struct Shared {
    state: Mutex<Queue>,
    wake: Condvar,
}
#[derive(Default)]
struct Queue {
    pending: Vec<u8>,
    dropped: u64,
    keep_days: Option<u8>,
    closed: bool,
}

struct Active {
    level: reload::Handle<EnvFilter, Registry>,
    shared: Arc<Shared>,
}
static ACTIVE: OnceLock<Active> = OnceLock::new();

fn filter(level: &str) -> EnvFilter {
    // Chatty dependencies stay quiet unless a full expression asks for them.
    let expression = if level.contains(['=', ',']) {
        level.to_owned()
    } else {
        format!("{level},hyper=warn,reqwest=warn,h2=warn,ort=warn,rune=warn,wgpu=warn,naga=warn")
    };
    EnvFilter::try_new(expression).unwrap_or_else(|_| EnvFilter::new("info"))
}

pub fn init(config: &LogConfig) -> Result<LogGuard> {
    fs::create_dir_all(&config.dir).or_kind(ErrorKind::Storage, "creating the log folder")?;
    let shared = Arc::new(Shared {
        state: Mutex::default(),
        wake: Condvar::new(),
    });
    let mut files = Files::new(config);
    let writer = shared.clone();
    let thread = std::thread::Builder::new()
        .name("logs".into())
        .spawn(move || {
            loop {
                let (batch, dropped, keep_days, closed) = {
                    let mut queue = writer.state.lock().unwrap_or_else(PoisonError::into_inner);
                    while queue.pending.is_empty() && queue.keep_days.is_none() && !queue.closed {
                        queue = writer
                            .wake
                            .wait(queue)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                    (
                        std::mem::take(&mut queue.pending),
                        std::mem::take(&mut queue.dropped),
                        queue.keep_days.take(),
                        queue.closed,
                    )
                };
                if let Some(days) = keep_days {
                    files.set_keep_days(days);
                }
                files.write(&batch);
                if dropped > 0 {
                    files.write(
                        format!("{{\"level\":\"WARN\",\"dropped_lines\":{dropped}}}\n").as_bytes(),
                    );
                }
                if closed {
                    return;
                }
                // Gather lines for a moment instead of touching the disk for each.
                std::thread::sleep(Duration::from_millis(100));
            }
        })
        .or_kind(ErrorKind::Internal, "starting the log writer")?;
    let (layer, handle) = reload::Layer::new(filter(&config.level));
    let sink = shared.clone();
    let done = tracing_subscriber::registry()
        .with(layer)
        .with(
            tracing_subscriber::fmt::layer()
                .json()
                .flatten_event(true)
                .with_current_span(true)
                .with_span_list(false)
                .with_writer(move || Sink {
                    shared: sink.clone(),
                    line: Vec::new(),
                }),
        )
        .try_init();
    if done.is_ok() {
        let _ = ACTIVE.set(Active {
            level: handle,
            shared: shared.clone(),
        });
    }
    Ok(LogGuard {
        shared,
        thread: Some(thread),
    })
}

/// Change the level while the application runs.
pub fn set_level(level: &str) {
    if let Some(log) = ACTIVE.get() {
        let _ = log.level.reload(filter(level));
    }
}

/// The writer keeps everything until the profile says how long to keep logs.
pub fn set_keep_days(days: u8) {
    if let Some(log) = ACTIVE.get() {
        let shared = &log.shared;
        let mut queue = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
        queue.keep_days = Some(days);
        drop(queue);
        shared.wake.notify_one();
    }
}

impl Drop for LogGuard {
    fn drop(&mut self) {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .closed = true;
        self.shared.wake.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Sink {
    shared: Arc<Shared>,
    line: Vec<u8>,
}
impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.line.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Drop for Sink {
    fn drop(&mut self) {
        if self.line.is_empty() {
            return;
        }
        let clean = redact(&String::from_utf8_lossy(&self.line));
        let mut queue = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if queue.pending.len() + clean.len() > QUEUE_LIMIT {
            queue.dropped += 1;
        } else {
            queue.pending.extend_from_slice(clean.as_bytes());
        }
        drop(queue);
        self.shared.wake.notify_one();
    }
}

/// A header can contain spaces, several cookies and quoted parameters. In a log
/// message its value ends at the closing quote of the message itself.
fn header_value(tail: &str, quoted: bool) -> Option<std::ops::Range<usize>> {
    let after_key = tail
        .strip_prefix(['"', '\''])
        .filter(|s| s.trim_start_matches([' ', '\t']).starts_with([':', '=']))
        .unwrap_or(tail);
    let value = after_key.trim_start_matches([':', '=', ' ', '\t']);
    if value.len() == after_key.len() && !value.starts_with("\\\"") {
        return None;
    }
    let (value, quote) = match value.as_bytes().first().copied() {
        Some(q @ (b'"' | b'\'')) => (&value[1..], Some(q)),
        _ => (value, quoted.then_some(b'"')),
    };
    let start = tail.len() - value.len();
    let mut escaped = false;
    for (i, byte) in value.bytes().enumerate() {
        if matches!(byte, b'\r' | b'\n') || (!escaped && Some(byte) == quote) {
            return Some(start..start + i);
        }
        escaped = !escaped && byte == b'\\';
    }
    Some(start..tail.len())
}

/// Mask what a log must never keep: credentials, query strings and the name of the
/// account inside paths.
pub fn redact(line: &str) -> String {
    let mut text = line.to_owned();
    let (home, shown) = if cfg!(windows) {
        ("USERPROFILE", "%USERPROFILE%")
    } else {
        ("HOME", "~")
    };
    if let Some(home) = std::env::var_os(home).and_then(|h| h.into_string().ok())
        && home.len() > 3
    {
        for form in [
            home.clone(),
            home.replace('\\', "\\\\"),
            home.replace('\\', "/"),
        ] {
            text = text.replace(&form, shown);
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    let mut quoted = false;
    let mut checked = 0;
    'scan: while !rest.is_empty() {
        let starts = |word: &str| {
            rest.get(..word.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(word))
        };
        for word in [
            "authorization",
            "access_token",
            "refresh_token",
            "client_secret",
            "password",
            "set-cookie",
            "cookie",
            "bearer ",
            "code_verifier",
        ] {
            if starts(word) {
                let start = word.len();
                if matches!(word, "authorization" | "cookie" | "set-cookie") {
                    let at = text.len() - rest.len();
                    let mut escaped = false;
                    for &byte in &text.as_bytes()[checked..at] {
                        if byte == b'"' && !escaped {
                            quoted = !quoted;
                        } else if matches!(byte, b'\r' | b'\n') {
                            quoted = false;
                        }
                        escaped = !escaped && byte == b'\\';
                    }
                    checked = at;
                    let Some(value) = header_value(&rest[start..], quoted) else {
                        continue;
                    };
                    out.push_str(&rest[..start + value.start]);
                    if !value.is_empty() {
                        out.push_str("***");
                    }
                    rest = &rest[start + value.end..];
                    continue 'scan;
                }
                // Skip the separator, then hide everything up to the end of the value.
                let gap = rest[start..]
                    .find(|c: char| !matches!(c, '"' | '\'' | ':' | '=' | ' ' | '\\'))
                    .map_or(rest.len(), |n| start + n);
                let from = if rest[gap..]
                    .get(..7)
                    .is_some_and(|s| s.eq_ignore_ascii_case("bearer "))
                {
                    gap + 7
                } else {
                    gap
                };
                let end = rest[from..]
                    .find(['"', '\'', '&', ' ', '\\', '\n', '}'])
                    .map_or(rest.len(), |n| from + n);
                out.push_str(&rest[..gap]);
                if end > gap {
                    out.push_str("***");
                }
                rest = &rest[end..];
                continue 'scan;
            }
        }
        if starts("http") {
            let end = rest
                .find(['"', '\'', ' ', '\\', '\n', '<', '>'])
                .unwrap_or(rest.len());
            let url = &rest[..end];
            match url.find('?') {
                Some(q) => {
                    out.push_str(&url[..q]);
                    out.push_str("?***");
                }
                None => out.push_str(url),
            }
            rest = &rest[end..];
            continue;
        }
        let Some(c) = rest.chars().next() else { break };
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

struct Files {
    dir: PathBuf,
    name: &'static str,
    keep: Option<Duration>,
    open: Option<(File, i32, u64)>,
}
impl Files {
    fn new(config: &LogConfig) -> Self {
        Self {
            dir: config.dir.clone(),
            name: config.name,
            keep: None,
            open: None,
        }
    }
    fn set_keep_days(&mut self, days: u8) {
        let keep = Duration::from_secs(u64::from(days.max(1)) * 86_400);
        if self.keep != Some(keep) {
            self.keep = Some(keep);
            sweep(&self.dir, keep);
        }
    }
    fn write(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let today = Timestamp::now().day(0);
        if self
            .open
            .as_ref()
            .is_none_or(|(_, day, size)| *day != today.0 || *size >= FILE_LIMIT)
        {
            if self.open.is_some()
                && let Some(keep) = self.keep
            {
                sweep(&self.dir, keep);
            }
            self.open = self.next(today).map(|(file, size)| (file, today.0, size));
        }
        if let Some((file, _, size)) = &mut self.open
            && file.write_all(bytes).is_ok()
        {
            *size += bytes.len() as u64;
        }
    }
    fn next(&self, day: sumiya_core::Day) -> Option<(File, u64)> {
        let (y, m, d) = day.civil();
        (0..1000).find_map(|n| {
            let path = self
                .dir
                .join(format!("{}-{y:04}{m:02}{d:02}-{n:03}.jsonl", self.name));
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .ok()?;
            let size = file.metadata().ok()?.len();
            (size < FILE_LIMIT).then_some((file, size))
        })
    }
}

/// Remove log files older than `keep`. Only files this module could have written.
fn sweep(dir: &Path, keep: Duration) {
    let Some(limit) = SystemTime::now().checked_sub(keep) else {
        return;
    };
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // reader.log.YYYY-MM-DD was the name used by version 0.2.
        if !(name.ends_with(".jsonl") || name.starts_with("reader.log.")) {
            continue;
        }
        if entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|at| at < limit)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The last lines written, newest last, for the diagnostics panel.
pub fn tail(dir: &Path, lines: usize) -> Vec<String> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    files.sort_by_key(|p| {
        let at = p
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        std::cmp::Reverse((at, p.clone()))
    });
    let mut out: Vec<String> = Vec::new();
    for path in files {
        let Ok(bytes) = fs::read(&path) else { continue };
        let from = bytes.len().saturating_sub(1 << 20);
        let text = String::from_utf8_lossy(&bytes[from..]);
        let mut found: Vec<String> = text
            .lines()
            .rev()
            .take(lines - out.len())
            .map(str::to_owned)
            .collect();
        out.append(&mut found);
        if out.len() >= lines {
            break;
        }
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secrets_never_reach_the_file() {
        let line = r#"{"msg":"GET https://x.org/a?token=abc","Authorization":"Bearer s3cret","password=hunter2 next","Cookie: sid=9; b"}"#;
        let clean = redact(line);
        for secret in ["abc", "s3cret", "hunter2", "sid=9"] {
            assert!(!clean.contains(secret), "{clean}");
        }
        assert!(clean.contains("https://x.org/a?***") && clean.contains("next"));
        assert_eq!(
            redact("Authorization: Basic abc\r\nCookie: a=1; b=2\nnext"),
            "Authorization: ***\r\nCookie: ***\nnext"
        );
        assert_eq!(
            redact(r#"[debug] Authorization: Digest username="Ada", response="abc""#),
            "[debug] Authorization: ***"
        );
        let headers = r#"{"authorization":"Basic abc","Set-Cookie":"a=\"1\"; b=2","msg":"Cookie: a=1; b=2","next":1}"#;
        assert_eq!(
            redact(headers),
            r#"{"authorization":"***","Set-Cookie":"***","msg":"Cookie: ***","next":1}"#
        );
        assert_eq!(redact("città · 漫画"), "città · 漫画");
    }
    #[test]
    fn old_logs_wait_for_the_profile_and_follow_its_changes() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("sumiya-20000101-000.jsonl");
        File::create(&old)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(30 * 86_400))
            .unwrap();
        let mut files = Files::new(&LogConfig {
            dir: dir.path().into(),
            level: "info".into(),
            name: "sumiya",
        });
        files.write(b"{}\n");
        assert!(old.exists());
        files.set_keep_days(60);
        assert!(old.exists());
        files.set_keep_days(7);
        assert!(!old.exists());
    }
    #[test]
    fn rotation_and_tail() {
        let dir = tempfile::tempdir().unwrap();
        let config = LogConfig {
            dir: dir.path().into(),
            level: "info".into(),
            name: "sumiya",
        };
        let mut files = Files::new(&config);
        files.write(b"{\"n\":1}\n{\"n\":2}\n");
        if let Some((_, _, size)) = &mut files.open {
            *size = FILE_LIMIT;
        }
        let first = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .next()
            .unwrap()
            .path();
        let filler = vec![b' '; FILE_LIMIT as usize];
        OpenOptions::new()
            .append(true)
            .open(first)
            .unwrap()
            .write_all(&filler)
            .unwrap();
        files.write(b"{\"n\":3}\n");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        assert_eq!(tail(dir.path(), 1), ["{\"n\":3}"]);
        fs::write(dir.path().join("notes.txt"), "keep").unwrap();
        sweep(dir.path(), Duration::ZERO);
        assert!(dir.path().join("notes.txt").exists());
    }
}
