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
    pub keep_days: u8,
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
    closed: bool,
}

static LEVEL: OnceLock<reload::Handle<EnvFilter, Registry>> = OnceLock::new();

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
                let (batch, dropped, closed) = {
                    let mut queue = writer.state.lock().unwrap_or_else(PoisonError::into_inner);
                    while queue.pending.is_empty() && !queue.closed {
                        queue = writer
                            .wake
                            .wait(queue)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                    (
                        std::mem::take(&mut queue.pending),
                        std::mem::take(&mut queue.dropped),
                        queue.closed,
                    )
                };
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
        let _ = LEVEL.set(handle);
    }
    Ok(LogGuard {
        shared,
        thread: Some(thread),
    })
}

/// Change the level while the application runs.
pub fn set_level(level: &str) {
    if let Some(handle) = LEVEL.get() {
        let _ = handle.reload(filter(level));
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
    'scan: while !rest.is_empty() {
        let lower = |n: usize| rest.get(..n).map(str::to_ascii_lowercase);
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
            if lower(word.len()).is_some_and(|head| head == word) {
                let start = word.len();
                // Skip the separator, then hide everything up to the end of the value.
                let gap = rest[start..]
                    .find(|c: char| !matches!(c, '"' | '\'' | ':' | '=' | ' ' | '\\'))
                    .map_or(rest.len(), |n| start + n);
                let scheme = if rest[gap..].to_ascii_lowercase().starts_with("bearer ") {
                    7
                } else {
                    0
                };
                let from = gap + scheme;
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
        if lower(4).is_some_and(|h| h == "http") {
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
    keep: Duration,
    open: Option<(File, i32, u64)>,
}
impl Files {
    fn new(config: &LogConfig) -> Self {
        Self {
            dir: config.dir.clone(),
            name: config.name,
            keep: Duration::from_secs(u64::from(config.keep_days.max(1)) * 86_400),
            open: None,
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
            self.open = self.next(today).map(|(file, size)| (file, today.0, size));
            sweep(&self.dir, self.keep);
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
        assert_eq!(redact("città · 漫画"), "città · 漫画");
    }
    #[test]
    fn rotation_and_tail() {
        let dir = tempfile::tempdir().unwrap();
        let config = LogConfig {
            dir: dir.path().into(),
            level: "info".into(),
            keep_days: 3,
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
