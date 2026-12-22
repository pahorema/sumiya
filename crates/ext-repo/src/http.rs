//! The client for requests Sumiya makes itself: catalogues, packages, components. Pages
//! and covers of a source go through its extension instead.
//!
//! Connections are kept and shared. Only HTTPS, also after a redirect. Failed requests
//! are repeated when that can help, hosts that ask for a pause get one, bodies have a
//! limit, files are written as they come and hashed on the way.
use reqwest::{Method, Request, Response, StatusCode, Url, header};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};
use sumiya_core::{
    ContentHash, Context, Ctl, Error, ErrorKind, NetworkSettings, Result, Timestamp, ensure,
};
use sumiya_database::{Database, OptionalExtension, params};
use sumiya_diagnostics::{Counter, Metric};
use sumiya_exec::Exec;
use tokio::{sync::Semaphore, time::Instant};

pub const USER_AGENT: &str = "Sumiya/0.3";
/// Requests to one host at the same time.
const PER_HOST: usize = 6;
/// The longest pause waited for in silence; a longer one is reported.
const PATIENCE: Duration = Duration::from_secs(20);
/// Answers kept in the database, all together, and the largest single one.
const KEPT: i64 = 48 << 20;
const KEPT_ONE: usize = 8 << 20;
const BUFFER: usize = 256 << 10;

struct Host {
    places: Arc<Semaphore>,
    /// The least time between two requests.
    every: Duration,
    next: Instant,
}
struct Inner {
    client: reqwest::Client,
    exec: Exec,
    db: Database,
    offline: AtomicBool,
    retries: AtomicU8,
    hosts: Mutex<HashMap<String, Host>>,
    insecure: bool,
}
/// Cheap to clone; one for the whole application.
#[derive(Clone)]
pub struct Http(Arc<Inner>);

/// An answer from the network or from the database.
#[derive(Clone, Debug)]
pub struct Cached {
    pub body: Vec<u8>,
    /// Different from what was kept before.
    pub changed: bool,
    pub fetched: Timestamp,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The kind of a failure of the client itself.
pub fn error(e: reqwest::Error) -> Error {
    // Addresses can carry tokens.
    let e = e.without_url();
    if let Some(status) = e.status() {
        return refusal(status, None);
    }
    let kind = if e.is_timeout() {
        ErrorKind::Timeout
    } else if e.is_builder() {
        ErrorKind::Invalid
    } else {
        ErrorKind::Network
    };
    Error::from_cause(kind, e)
}
fn refusal(status: StatusCode, wait: Option<Duration>) -> Error {
    let kind = match status.as_u16() {
        401 | 403 => ErrorKind::Auth,
        404 | 410 => ErrorKind::NotFound,
        408 | 425 | 500.. => ErrorKind::Network,
        429 => ErrorKind::RateLimited,
        _ => ErrorKind::Unsupported,
    };
    let e = Error::new(kind, format!("HTTP {status}"));
    match wait {
        Some(wait) if kind == ErrorKind::RateLimited => e
            .key("error-rate-limited-for")
            .arg("seconds", wait.as_secs()),
        _ => e,
    }
}
fn pause(response: &Response) -> Option<Duration> {
    let raw = response.headers().get(header::RETRY_AFTER)?.to_str().ok()?;
    raw.parse().ok().map(Duration::from_secs)
}
fn text(response: &Response, name: header::HeaderName) -> Option<String> {
    Some(response.headers().get(name)?.to_str().ok()?.to_owned())
}

impl Http {
    pub fn new(exec: &Exec, db: &Database) -> Result<Self> {
        Self::build(exec, db, false)
    }
    /// Also speaks plain HTTP. For test servers on this computer.
    #[doc(hidden)]
    pub fn insecure(exec: &Exec, db: &Database) -> Result<Self> {
        Self::build(exec, db, true)
    }
    fn build(exec: &Exec, db: &Database, insecure: bool) -> Result<Self> {
        let client = reqwest::Client::builder()
            .https_only(!insecure)
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            // Between two pieces: a large file may take as long as it needs.
            .read_timeout(Duration::from_secs(45))
            .pool_idle_timeout(Duration::from_secs(90))
            .pool_max_idle_per_host(PER_HOST)
            .tcp_keepalive(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::limited(6))
            .build()
            .map_err(error)?;
        let defaults = NetworkSettings::default();
        Ok(Self(Arc::new(Inner {
            client,
            exec: exec.clone(),
            db: db.clone(),
            offline: AtomicBool::new(defaults.offline),
            retries: AtomicU8::new(defaults.retries),
            hosts: Mutex::default(),
            insecure,
        })))
    }
    /// Follow a change of the settings.
    pub fn configure(&self, settings: &NetworkSettings) {
        self.0.offline.store(settings.offline, Ordering::Relaxed);
        self.0.retries.store(settings.retries, Ordering::Relaxed);
    }
    pub fn is_offline(&self) -> bool {
        self.0.offline.load(Ordering::Relaxed)
    }
    /// For building requests. Send them with [`Http::send`].
    pub fn client(&self) -> &reqwest::Client {
        &self.0.client
    }
    /// Leave at least this much time between two requests to a host.
    pub fn pace(&self, host: &str, every: Duration) {
        lock(&self.0.hosts)
            .entry(host.to_owned())
            .or_insert_with(new_host)
            .every = every;
    }

    fn address(&self, raw: &str) -> Result<Url> {
        let url = Url::parse(raw).or_kind(ErrorKind::Invalid, "address")?;
        let safe = url.scheme() == "https" || self.0.insecure;
        ensure!(
            safe && url.username().is_empty() && url.password().is_none(),
            Invalid,
            "an HTTPS address is needed"
        );
        Ok(url)
    }

    /// Send a request and return its answer if the status says it worked. Requests that
    /// only read are repeated after passing failures.
    pub async fn send(&self, request: Request, ctl: &Ctl) -> Result<Response> {
        let again = matches!(*request.method(), Method::GET | Method::HEAD);
        let tries = if again {
            u32::from(self.0.retries.load(Ordering::Relaxed))
        } else {
            0
        };
        let mut request = Some(request);
        let mut attempt = 0;
        loop {
            ctl.check()?;
            ensure!(!self.is_offline(), Offline, "offline mode is on");
            let next = if attempt < tries {
                request.as_ref().and_then(Request::try_clone)
            } else {
                None
            };
            let current = match next {
                Some(copy) => copy,
                None => request
                    .take()
                    .or_kind(ErrorKind::Internal, "request already sent")?,
            };
            let last = request.is_none();
            let result = tokio::select! {
                result = self.once(current) => result,
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            };
            let (e, wait) = match result {
                Ok(response) => return Ok(response),
                Err(failed) => failed,
            };
            let wait = wait.unwrap_or(Duration::from_millis(400 << (2 * attempt).min(6)));
            if last || !e.kind().is_transient() || wait > PATIENCE {
                return Err(e);
            }
            tracing::debug!("request failed, trying again in {wait:?}: {e}");
            attempt += 1;
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            }
        }
    }

    async fn once(
        &self,
        request: Request,
    ) -> std::result::Result<Response, (Error, Option<Duration>)> {
        let host = request.url().host_str().unwrap_or_default().to_owned();
        let (places, turn) = {
            let mut hosts = lock(&self.0.hosts);
            let entry = hosts.entry(host.clone()).or_insert_with(new_host);
            let turn = entry.next.max(Instant::now());
            entry.next = turn + entry.every;
            (entry.places.clone(), turn)
        };
        let ahead = turn.saturating_duration_since(Instant::now());
        if ahead > PATIENCE {
            return Err((refusal(StatusCode::TOO_MANY_REQUESTS, Some(ahead)), None));
        }
        // The place is free again once the head of the answer is here.
        let _place = places.acquire().await;
        tokio::time::sleep_until(turn).await;
        let _timer = Metric::Http.timer();
        let response = self
            .0
            .client
            .execute(request)
            .await
            .map_err(|e| (error(e), None))?;
        let status = response.status();
        if status.is_success() || status == StatusCode::NOT_MODIFIED {
            return Ok(response);
        }
        let wait = pause(&response);
        if let Some(wait) = wait {
            let until = Instant::now() + wait.min(Duration::from_secs(3600));
            if let Some(entry) = lock(&self.0.hosts).get_mut(&host) {
                entry.next = entry.next.max(until);
            }
        }
        Err((refusal(status, wait), wait))
    }

    /// A whole answer of at most `limit` bytes.
    pub async fn bytes(&self, url: &str, limit: usize, ctl: &Ctl) -> Result<Vec<u8>> {
        let request = self.0.client.get(self.address(url)?);
        let response = self.send(request.build().map_err(error)?, ctl).await?;
        collect(response, limit, ctl).await
    }

    /// The answer to a request that is asked again and again. Kept in the database, and
    /// taken from there for as long as `fresh` or the server allow; after that the
    /// server is asked whether it has changed. Without a connection an old answer is
    /// better than none.
    pub async fn cached(
        &self,
        url: &str,
        limit: usize,
        fresh: Duration,
        ctl: &Ctl,
    ) -> Result<Cached> {
        struct Row {
            etag: Option<String>,
            modified: Option<String>,
            fetched: Timestamp,
            expires: i64,
            body: Vec<u8>,
        }
        let (db, key) = (self.0.db.clone(), url.to_owned());
        let old = self
            .0
            .exec
            .disk(ctl, move || {
                db.read(|c| {
                    Ok(c.prepare_cached(
                        "SELECT etag,modified,fetched,expires,body FROM http_cache WHERE url=?",
                    )?
                    .query_row([key], |r| {
                        Ok(Row {
                            etag: r.get(0)?,
                            modified: r.get(1)?,
                            fetched: Timestamp(r.get(2)?),
                            expires: r.get(3)?,
                            body: r.get(4)?,
                        })
                    })
                    .optional()?)
                })
            })
            .await?;
        let now = Timestamp::now();
        let mut request = self.0.client.get(self.address(url)?);
        if let Some(row) = &old {
            if now.get() < row.expires.max(row.fetched.plus(fresh).get()) {
                return Ok(Cached {
                    body: old.map(|o| o.body).unwrap_or_default(),
                    changed: false,
                    fetched: now,
                });
            }
            if let Some(etag) = &row.etag {
                request = request.header(header::IF_NONE_MATCH, etag);
            }
            if let Some(modified) = &row.modified {
                request = request.header(header::IF_MODIFIED_SINCE, modified);
            }
        }
        let response = match self.send(request.build().map_err(error)?, ctl).await {
            Ok(response) => response,
            Err(e) if e.kind().is_transient() && old.is_some() => {
                tracing::debug!("using an old answer: {e}");
                let row = old.or_kind(ErrorKind::Internal, "kept answer")?;
                return Ok(Cached {
                    fetched: row.fetched,
                    body: row.body,
                    changed: false,
                });
            }
            Err(e) => return Err(e),
        };
        let age = text(&response, header::CACHE_CONTROL)
            .and_then(|v| max_age(&v))
            .unwrap_or_default();
        let expires = now.plus(age.min(Duration::from_secs(30 * 86_400))).get();
        let etag = text(&response, header::ETAG);
        let modified = text(&response, header::LAST_MODIFIED);
        let (body, changed) = if response.status() == StatusCode::NOT_MODIFIED {
            Counter::HttpNotModified.add(1);
            let row = old.or_kind(ErrorKind::Network, "nothing changed since nothing")?;
            (row.body, false)
        } else {
            let body = collect(response, limit, ctl).await?;
            let same = old.is_some_and(|o| o.body == body);
            (body, !same)
        };
        if body.len() <= KEPT_ONE {
            let (db, key, kept) = (self.0.db.clone(), url.to_owned(), body.clone());
            self.0
                .exec
                .disk(ctl, move || {
                    db.write(|tx| {
                        tx.execute(
                            "INSERT INTO http_cache(url,etag,modified,fetched,expires,body)
                             VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(url) DO UPDATE SET
                             etag=coalesce(excluded.etag,etag),modified=coalesce(excluded.modified,modified),
                             fetched=excluded.fetched,expires=excluded.expires,body=excluded.body",
                            params![key, etag, modified, now.get(), expires, kept],
                        )?;
                        // The oldest leave once all of them together weigh too much.
                        tx.execute(
                            "DELETE FROM http_cache WHERE url IN (SELECT url FROM (
                                SELECT url,sum(length(body)) OVER (ORDER BY fetched DESC,url) AS total
                                FROM http_cache) WHERE total>?)",
                            [KEPT],
                        )?;
                        Ok(())
                    })
                })
                .await?;
        }
        Ok(Cached {
            body,
            changed,
            fetched: now,
        })
    }

    /// Bring a file to disk. It appears under its name only when complete and, if a
    /// digest is given, only when that matches. A download that broke off goes on where
    /// it stopped. `progress` hears the bytes so far and, if known, in all.
    pub async fn download(
        &self,
        url: &str,
        to: &Path,
        expected: Option<ContentHash>,
        limit: u64,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<ContentHash> {
        let url = self.address(url)?;
        let mut name = to.file_name().unwrap_or_default().to_owned();
        name.push(".download");
        let part = to.with_file_name(name);
        let result = self
            .fetch(url, &part, expected.is_some(), limit, progress, ctl)
            .await;
        let hash = match result {
            Ok(hash) if expected.is_none_or(|e| e == hash) => hash,
            Ok(hash) => {
                self.discard(&part).await;
                return Err(Error::new(
                    ErrorKind::Integrity,
                    format!("the file has the digest {hash}"),
                ));
            }
            Err(e) => {
                // Only something with a known digest can safely be continued later.
                if expected.is_none() || !(e.kind().is_transient() || e.is_cancelled()) {
                    self.discard(&part).await;
                }
                return Err(e);
            }
        };
        let to = to.to_owned();
        self.0
            .exec
            .disk(ctl, move || Ok(std::fs::rename(part, to)?))
            .await?;
        Ok(hash)
    }
    async fn discard(&self, part: &Path) {
        let part = part.to_owned();
        let ctl = Ctl::new(sumiya_core::Priority::Background);
        let _ = self
            .0
            .exec
            .disk(&ctl, move || Ok(std::fs::remove_file(part)?))
            .await;
    }

    async fn fetch(
        &self,
        url: Url,
        part: &Path,
        resume: bool,
        limit: u64,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<ContentHash> {
        let path = part.to_owned();
        let (mut file, mut hasher, mut done) = self
            .0
            .exec
            .disk(ctl, move || {
                let mut file = OpenOptions::new()
                    .create(true)
                    .read(true)
                    .write(true)
                    .truncate(!resume)
                    .open(path)?;
                let mut hasher = Sha256::new();
                let mut done = 0;
                let mut buffer = vec![0; BUFFER];
                loop {
                    let n = file.read(&mut buffer)?;
                    if n == 0 {
                        break;
                    }
                    hasher.update(&buffer[..n]);
                    done += n as u64;
                }
                Ok((file, hasher, done))
            })
            .await?;
        let mut failures = 0;
        loop {
            let mut request = self.0.client.get(url.clone());
            if done > 0 {
                request = request.header(header::RANGE, format!("bytes={done}-"));
            }
            let response = match self.send(request.build().map_err(error)?, ctl).await {
                Ok(response) => response,
                // Everything was already here, or the piece is of no use to the server.
                Err(e) if done > 0 && e.detail().contains("416") => {
                    (file, hasher, done) = restart(&self.0.exec, file, ctl).await?;
                    continue;
                }
                Err(e) => return Err(e),
            };
            if done > 0 && response.status() != StatusCode::PARTIAL_CONTENT {
                (file, hasher, done) = restart(&self.0.exec, file, ctl).await?;
            }
            let total = response.content_length().map(|left| left + done);
            ensure!(
                total.unwrap_or(done) <= limit,
                Unsupported,
                "the file is larger than {limit} bytes"
            );
            progress(done, total);
            let before = done;
            let result = self
                .receive(
                    response,
                    &mut file,
                    &mut hasher,
                    &mut done,
                    total,
                    limit,
                    progress,
                    ctl,
                )
                .await;
            match result {
                Ok(()) => return Ok(ContentHash::from(<[u8; 32]>::from(hasher.finalize()))),
                Err(e) => {
                    failures = if done > before { 0 } else { failures + 1 };
                    let retries = u32::from(self.0.retries.load(Ordering::Relaxed));
                    if !e.kind().is_transient() || failures > retries {
                        return Err(e);
                    }
                    tracing::debug!(done, "download broke off, going on: {e}");
                    tokio::time::sleep(Duration::from_millis(500 << failures.min(4))).await;
                }
            }
        }
    }

    async fn receive(
        &self,
        mut response: Response,
        file: &mut File,
        hasher: &mut Sha256,
        done: &mut u64,
        total: Option<u64>,
        limit: u64,
        progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<()> {
        let mut buffer: Vec<u8> = Vec::with_capacity(BUFFER);
        loop {
            let chunk = tokio::select! {
                chunk = response.chunk() => chunk.map_err(error),
                () = ctl.cancel.cancelled() => Err(Error::cancelled()),
            };
            let (piece, end) = match chunk {
                Ok(Some(piece)) => (Some(piece), None),
                Ok(None) => (None, Some(Ok(()))),
                // What came before is kept, so the next attempt has less to do.
                Err(e) => (None, Some(Err(e))),
            };
            if let Some(piece) = piece {
                buffer.extend_from_slice(&piece);
            }
            if buffer.len() < BUFFER && end.is_none() {
                continue;
            }
            if !buffer.is_empty() {
                let size = buffer.len() as u64;
                ensure!(
                    *done + size <= limit,
                    Unsupported,
                    "the file is larger than {limit} bytes"
                );
                let mut out = file.try_clone()?;
                let mut state = std::mem::take(hasher);
                let bytes = std::mem::replace(&mut buffer, Vec::with_capacity(BUFFER));
                // Not cancelled half way: the file and the digest have to agree.
                let quiet = Ctl::new(ctl.priority());
                *hasher = self
                    .0
                    .exec
                    .disk(&quiet, move || {
                        out.write_all(&bytes)?;
                        state.update(&bytes);
                        Ok(state)
                    })
                    .await?;
                *done += size;
                Counter::BytesDownloaded.add(size);
                progress(*done, total);
            }
            if let Some(end) = end {
                end?;
                ensure!(
                    total.is_none_or(|t| t == *done),
                    Network,
                    "the connection ended early"
                );
                return Ok(());
            }
        }
    }
}

async fn restart(exec: &Exec, mut file: File, ctl: &Ctl) -> Result<(File, Sha256, u64)> {
    exec.disk(ctl, move || {
        use std::io::Seek;
        file.set_len(0)?;
        file.rewind()?;
        Ok((file, Sha256::new(), 0))
    })
    .await
}

fn new_host() -> Host {
    Host {
        places: Arc::new(Semaphore::new(PER_HOST)),
        every: Duration::ZERO,
        next: Instant::now(),
    }
}
fn max_age(control: &str) -> Option<Duration> {
    let mut age = None;
    for part in control.split(',').map(str::trim) {
        if part.eq_ignore_ascii_case("no-store") || part.eq_ignore_ascii_case("no-cache") {
            return None;
        }
        if let Some(v) = part.strip_prefix("max-age=") {
            age = v.parse().ok().map(Duration::from_secs);
        }
    }
    age
}

async fn collect(mut response: Response, limit: usize, ctl: &Ctl) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let chunk = tokio::select! {
            chunk = response.chunk() => chunk.map_err(error)?,
            () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
        };
        let Some(chunk) = chunk else {
            Counter::BytesDownloaded.add(body.len() as u64);
            return Ok(body);
        };
        ensure!(
            chunk.len() <= limit - body.len(),
            Unsupported,
            "the answer is larger than {limit} bytes"
        );
        body.extend_from_slice(&chunk);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::{TcpListener, TcpStream},
        sync::atomic::AtomicUsize,
    };
    use sumiya_core::Priority;
    use sumiya_exec::ExecConfig;

    type Requests = Arc<Mutex<Vec<String>>>;

    /// Answers each connection once with what `answer` makes of the head of the request.
    fn serve(answer: impl Fn(&str, &mut TcpStream) + Send + 'static) -> (String, Requests) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Requests::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut head).unwrap_or(0) == 0 {
                        break;
                    }
                }
                lock(&log).push(head.clone());
                answer(&head, &mut stream);
            }
        });
        (base, seen)
    }
    fn say(stream: &mut TcpStream, status: &str, headers: &str, body: &[u8]) {
        let head = format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n",
            body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
    }
    fn with_http(test: impl AsyncFnOnce(Http, &Path)) {
        let dir = tempfile::tempdir().unwrap();
        let exec = Exec::new(ExecConfig {
            async_threads: 2,
            cpu_threads: 1,
            disk_threads: 2,
        })
        .unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let http = Http::insecure(&exec, &db).unwrap();
        exec.block_on(test(http, dir.path()));
        assert!(exec.shutdown(Duration::from_secs(5)));
    }
    fn now() -> Ctl {
        Ctl::new(Priority::Visible)
    }

    #[test]
    fn asks_again_only_when_it_helps() {
        let count = AtomicUsize::new(0);
        let (base, seen) = serve(move |head, s| {
            if head.starts_with("GET /missing") {
                return say(s, "404 Not Found", "", b"");
            }
            if head.starts_with("GET /busy") {
                return say(s, "429 Too Many Requests", "Retry-After: 90\r\n", b"");
            }
            match count.fetch_add(1, Ordering::SeqCst) {
                0 => say(s, "503 Service Unavailable", "", b""),
                1 => drop(s.shutdown(std::net::Shutdown::Both)),
                _ => say(s, "200 OK", "", b"fine"),
            }
        });
        with_http(async |http, _| {
            assert_eq!(http.bytes(&base, 10, &now()).await.unwrap(), b"fine");
            assert_eq!(lock(&seen).len(), 3);
            assert!(lock(&seen)[0].contains("user-agent: Sumiya/0.3"));
            let e = http.bytes(&base, 2, &now()).await.unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Unsupported);
            let e = http.bytes(&format!("{base}/missing"), 9, &now()).await;
            assert_eq!(e.unwrap_err().kind(), ErrorKind::NotFound);
            assert_eq!(lock(&seen).len(), 5);
            // The whole host rests after it asked for that.
            for _ in 0..2 {
                let e = http
                    .bytes(&format!("{base}/busy"), 9, &now())
                    .await
                    .unwrap_err();
                assert_eq!(e.kind(), ErrorKind::RateLimited);
                assert!(e.args()[0].1.parse::<u64>().unwrap() > 80);
            }
            assert_eq!(lock(&seen).len(), 6);
            let settings = NetworkSettings {
                offline: true,
                ..NetworkSettings::default()
            };
            http.configure(&settings);
            let e = http.bytes(&base, 9, &now()).await.unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Offline);
        });
    }

    #[test]
    fn unchanged_answers_are_not_sent_twice() {
        let (base, seen) = serve(|head, s| {
            if head.to_lowercase().contains("if-none-match: \"v1\"") {
                say(s, "304 Not Modified", "", b"");
            } else {
                say(s, "200 OK", "ETag: \"v1\"\r\n", b"catalogue");
            }
        });
        with_http(async |http, _| {
            let ask = async |fresh| http.cached(&base, 100, fresh, &now()).await.unwrap();
            let first = ask(Duration::ZERO).await;
            assert!(first.changed);
            let second = ask(Duration::ZERO).await;
            assert_eq!(
                (second.changed, second.body),
                (false, b"catalogue".to_vec())
            );
            assert_eq!(lock(&seen).len(), 2);
            ask(Duration::from_secs(60)).await;
            assert_eq!(lock(&seen).len(), 2);
            http.configure(&NetworkSettings {
                offline: true,
                ..NetworkSettings::default()
            });
            assert_eq!(ask(Duration::ZERO).await.body, b"catalogue");
        });
        assert_eq!(max_age("public, max-age=60"), Some(Duration::from_secs(60)));
        assert_eq!(max_age("no-cache, max-age=60"), None);
    }

    #[test]
    fn a_broken_download_goes_on() {
        let content: Vec<u8> = (0..700_000u32).map(|i| (i * 7) as u8).collect();
        let hash = ContentHash::of(&content);
        let file = content.clone();
        let (base, seen) = serve(move |head, s| {
            let from = head
                .to_lowercase()
                .split("range: bytes=")
                .nth(1)
                .and_then(|v| v.split('-').next()?.parse::<usize>().ok());
            match from {
                None => {
                    // Promises everything, sends half.
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", file.len());
                    let _ = s.write_all(head.as_bytes());
                    let _ = s.write_all(&file[..350_000]);
                }
                Some(from) => say(s, "206 Partial Content", "", &file[from..]),
            }
        });
        with_http(async |http, dir| {
            let to = dir.join("package");
            let far = Mutex::new((0, None));
            let progress = |done, total| *lock(&far) = (done, total);
            let done = http
                .download(&base, &to, Some(hash), 1 << 20, &progress, &now())
                .await;
            assert_eq!(done.unwrap(), hash);
            assert_eq!(std::fs::read(&to).unwrap(), content);
            assert_eq!(*lock(&far), (700_000, Some(700_000)));
            assert_eq!(lock(&seen).len(), 2);
            std::fs::remove_file(&to).unwrap();
            let wrong = Some(ContentHash::of(b"other"));
            let e = http
                .download(&base, &to, wrong, 1 << 20, &|_, _| {}, &now())
                .await;
            assert_eq!(e.unwrap_err().kind(), ErrorKind::Integrity);
            let e = http
                .download(&base, &to, None, 1000, &|_, _| {}, &now())
                .await;
            assert_eq!(e.unwrap_err().kind(), ErrorKind::Unsupported);
            assert_eq!(
                std::fs::read_dir(dir)
                    .unwrap()
                    .flatten()
                    .filter(|f| f.file_name().to_string_lossy().starts_with("package"))
                    .count(),
                0
            );
        });
    }

    #[test]
    fn only_encrypted_addresses() {
        let dir = tempfile::tempdir().unwrap();
        let exec = Exec::new(ExecConfig::default()).unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let http = Http::new(&exec, &db).unwrap();
        for url in [
            "http://example.org/",
            "https://me:pw@example.org/",
            "file:///c:/x",
        ] {
            let e = exec.block_on(http.bytes(url, 9, &now())).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Invalid);
        }
    }
}
