//! The client for extension catalogues and packages. Pages and covers of a source go
//! through its extension instead.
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
        let redirects = reqwest::redirect::Policy::limited(6);
        let client = reqwest::Client::builder()
            .https_only(!insecure)
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            // Between two pieces: a large file may take as long as it needs.
            .read_timeout(Duration::from_secs(45))
            .pool_idle_timeout(Duration::from_secs(90))
            .pool_max_idle_per_host(PER_HOST)
            .tcp_keepalive(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if crate::allowed(attempt.url(), insecure) {
                    redirects.redirect(attempt)
                } else {
                    attempt.stop()
                }
            }))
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

    fn address(&self, raw: &str) -> Result<Url> {
        let url = Url::parse(raw).or_kind(ErrorKind::Invalid, "address")?;
        ensure!(
            crate::allowed(&url, self.0.insecure),
            Invalid,
            "an HTTPS address is needed"
        );
        Ok(url)
    }

    /// Send a request and return its answer if the status says it worked. Requests that
    /// only read are repeated after passing failures.
    pub async fn send(&self, request: Request, ctl: &Ctl) -> Result<Response> {
        self.send_and(request, ctl, |response| {
            std::future::ready(response.error_for_status().map_err(error))
        })
        .await
    }

    /// The head and the part of the body we need share one allowance for retries.
    pub(super) async fn send_and<T, F: Future<Output = Result<T>>>(
        &self,
        request: Request,
        ctl: &Ctl,
        read: impl Fn(Response) -> F,
    ) -> Result<T> {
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
                Ok(response) => match read(response).await {
                    Ok(value) => return Ok(value),
                    Err(e) => (e, None),
                },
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
            (entry.places.clone(), entry.next.max(Instant::now()))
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
        // A repository can move its index. Only a 404 invites looking elsewhere.
        if status == StatusCode::NOT_FOUND {
            return Ok(response);
        }
        Err((refusal(status, wait), wait))
    }

    /// A whole answer of at most `limit` bytes.
    pub async fn bytes(&self, url: &str, limit: usize, ctl: &Ctl) -> Result<Vec<u8>> {
        let request = self.0.client.get(self.address(url)?);
        let mut response = self.send(request.build().map_err(error)?, ctl).await?;
        collect(&mut response, limit, ctl).await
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
        let max_cached = limit.min(KEPT_ONE) as i64;
        let mut old = self
            .0
            .exec
            .disk(ctl, move || {
                db.read(|c| {
                    Ok(c.prepare_cached(
                        "SELECT etag,modified,fetched,expires,body FROM http_cache
                         WHERE url=? AND length(body)<=?",
                    )?
                    .query_row(params![key, max_cached], |r| {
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
        if let Some(row) = &mut old {
            if row.expires != 0 && now.get() < row.expires.max(row.fetched.plus(fresh).get()) {
                return Ok(Cached {
                    body: std::mem::take(&mut row.body),
                    changed: false,
                    fetched: row.fetched,
                });
            }
            if let Some(etag) = &row.etag {
                request = request.header(header::IF_NONE_MATCH, etag);
            }
            if let Some(modified) = &row.modified {
                request = request.header(header::IF_MODIFIED_SINCE, modified);
            }
        }
        let mut response = match self.send(request.build().map_err(error)?, ctl).await {
            Ok(response) => response,
            Err(e)
                if e.kind().is_transient() && old.as_ref().is_some_and(|row| row.expires != 0) =>
            {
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
        let policy = CachePolicy::read(response.headers());
        // Zero marks a response that must be revalidated even within `fresh`.
        let mut expires = if policy.revalidate {
            0
        } else {
            now.plus(policy.age.min(Duration::from_secs(30 * 86_400)))
                .get()
        };
        let mut etag = text(&response, header::ETAG);
        let mut modified = text(&response, header::LAST_MODIFIED);
        let (body, changed) = if response.status() == StatusCode::NOT_MODIFIED {
            let row = old.or_kind(ErrorKind::Network, "nothing changed since nothing")?;
            ensure!(
                row.etag.is_some() || row.modified.is_some(),
                Network,
                "unsolicited 304"
            );
            Counter::HttpNotModified.add(1);
            if !response.headers().contains_key(header::CACHE_CONTROL) {
                expires = row.expires;
            }
            etag = etag.or(row.etag);
            modified = modified.or(row.modified);
            (row.body, false)
        } else {
            let body = collect(&mut response, limit, ctl).await?;
            let same = old.is_some_and(|o| o.body == body);
            (body, !same)
        };
        let (db, key) = (self.0.db.clone(), url.to_owned());
        let body = self
            .0
            .exec
            .disk(ctl, move || {
                db.write(|tx| {
                    if policy.no_store || body.len() > KEPT_ONE {
                        tx.execute("DELETE FROM http_cache WHERE url=?", [key])?;
                        return Ok(body);
                    }
                    tx.execute(
                        "INSERT INTO http_cache(url,etag,modified,fetched,expires,body)
                         VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(url) DO UPDATE SET
                         etag=excluded.etag,modified=excluded.modified,
                         fetched=excluded.fetched,expires=excluded.expires,body=excluded.body",
                        params![key, etag, modified, now.get(), expires, body],
                    )?;
                    // The oldest leave once all of them together weigh too much.
                    tx.execute(
                        "DELETE FROM http_cache WHERE url IN (SELECT url FROM (
                            SELECT url,sum(length(body)) OVER (ORDER BY fetched DESC,url) AS total
                            FROM http_cache) WHERE total>?)",
                        [KEPT],
                    )?;
                    Ok(body)
                })
            })
            .await?;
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
                if !resume || file.metadata()?.len() == 0 {
                    return Ok((file, hasher, done));
                }
                let mut buffer = vec![0; BUFFER];
                loop {
                    let n = file.read(&mut buffer)?;
                    if n == 0 {
                        break;
                    }
                    ensure!(
                        n as u64 <= limit - done,
                        Unsupported,
                        "partial file too large"
                    );
                    hasher.update(&buffer[..n]);
                    done += n as u64;
                }
                Ok((file, hasher, done))
            })
            .await?;
        let mut failures = 0;
        let mut validator = None;
        loop {
            // Without a known digest, join pieces only when the server can
            // confirm that both belong to the same representation.
            if done > 0 && !resume && validator.is_none() {
                (file, hasher, done) = restart(&self.0.exec, file, ctl).await?;
            }
            let mut request = self.0.client.get(url.clone());
            if done > 0 {
                request = request.header(header::RANGE, format!("bytes={done}-"));
                if let Some(tag) = &validator {
                    request = request.header(header::IF_RANGE, tag);
                }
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
            let total = if response.status() == StatusCode::PARTIAL_CONTENT {
                let total = range_total(&response, done)
                    .or_kind(ErrorKind::Integrity, "unexpected file range")?;
                if let Some(tag) = &validator
                    && let Some(sent) = response.headers().get(header::ETAG)
                {
                    ensure!(sent == tag, Integrity, "file changed during download");
                }
                Some(total)
            } else {
                ensure!(
                    response.status() == StatusCode::OK,
                    Integrity,
                    "not a complete file"
                );
                if done > 0 {
                    (file, hasher, done) = restart(&self.0.exec, file, ctl).await?;
                }
                validator = response
                    .headers()
                    .get(header::ETAG)
                    .filter(|v| v.as_bytes().starts_with(b"\"") && v.as_bytes().ends_with(b"\""))
                    .cloned();
                response.content_length()
            };
            ensure!(
                total.unwrap_or(done) <= limit,
                Unsupported,
                "the file is larger than {limit} bytes"
            );
            progress(done, total);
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
                    failures += 1;
                    let retries = u32::from(self.0.retries.load(Ordering::Relaxed));
                    if !e.kind().is_transient() || failures > retries {
                        return Err(e);
                    }
                    tracing::debug!(done, "download broke off, going on: {e}");
                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_millis(500 << (failures - 1).min(4))) => {}
                        () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
                    }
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
        let mut buffer: Vec<u8> = Vec::with_capacity(BUFFER.min(limit as usize));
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
                ensure!(
                    piece.len() as u64 <= limit - *done - buffer.len() as u64,
                    Unsupported,
                    "the file is larger than {limit} bytes"
                );
                buffer.extend_from_slice(&piece);
            }
            if buffer.len() < BUFFER && end.is_none() {
                continue;
            }
            if !buffer.is_empty() {
                let size = buffer.len() as u64;
                let mut out = file.try_clone()?;
                let mut state = std::mem::take(hasher);
                let bytes = buffer;
                // Not cancelled half way: the file and the digest have to agree.
                let quiet = Ctl::new(ctl.priority());
                (*hasher, buffer) = self
                    .0
                    .exec
                    .disk(&quiet, move || {
                        out.write_all(&bytes)?;
                        state.update(&bytes);
                        Ok((state, bytes))
                    })
                    .await?;
                buffer.clear();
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
        next: Instant::now(),
    }
}
// We asked for the whole suffix, not an arbitrary fragment. Check the
// inclusive last byte even when the answer has no Content-Length.
fn range_total(response: &Response, start: u64) -> Option<u64> {
    let raw = response
        .headers()
        .get(header::CONTENT_RANGE)?
        .to_str()
        .ok()?;
    let (unit, range) = raw.split_once(' ')?;
    let (bytes, total) = range.split_once('/')?;
    let (first, last) = bytes.split_once('-')?;
    let total = total.parse::<u64>().ok()?;
    (unit.eq_ignore_ascii_case("bytes")
        && start > 0
        && start < total
        && first.parse::<u64>().ok()? == start
        && last.parse::<u64>().ok()? == total - 1
        && response
            .content_length()
            .is_none_or(|left| left == total - start))
    .then_some(total)
}

#[derive(Default)]
struct CachePolicy {
    age: Duration,
    no_store: bool,
    revalidate: bool,
}
impl CachePolicy {
    fn read(headers: &header::HeaderMap) -> Self {
        let mut policy = Self::default();
        for value in headers.get_all(header::CACHE_CONTROL) {
            let Ok(control) = value.to_str() else {
                continue;
            };
            for part in control.split(',').map(str::trim) {
                let (name, value) = part.split_once('=').unwrap_or((part, ""));
                if name.eq_ignore_ascii_case("no-store") {
                    policy.no_store = true;
                } else if name.eq_ignore_ascii_case("no-cache") {
                    policy.revalidate = true;
                } else if name.eq_ignore_ascii_case("max-age")
                    && let Ok(seconds) = value.trim_matches('"').parse()
                {
                    policy.age = Duration::from_secs(seconds);
                }
            }
        }
        policy
    }
}

pub(super) async fn collect(response: &mut Response, limit: usize, ctl: &Ctl) -> Result<Vec<u8>> {
    ensure!(
        response.status() == StatusCode::OK,
        Integrity,
        "not a complete answer"
    );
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
    }

    #[test]
    fn an_interrupted_catalogue_uses_the_same_retries_as_its_headers() {
        let count = AtomicUsize::new(0);
        let (base, seen) = serve(move |_, s| match count.fetch_add(1, Ordering::SeqCst) {
            0 | 3 => {
                let _ = s
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nETag: \"cut\"\r\n\r\ncat");
            }
            2 => say(s, "503 Service Unavailable", "Retry-After: 0\r\n", b""),
            _ => say(s, "200 OK", "ETag: \"whole\"\r\n", b"catalogue"),
        });
        with_http(async |http, _| {
            http.configure(&NetworkSettings {
                retries: 1,
                ..NetworkSettings::default()
            });
            let url = Url::parse(&format!("{base}/index.pb")).unwrap();
            let headers = crate::Validators::default();
            let (data, saved) = crate::first_index(&http, &url, &headers, &now())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(data, b"catalogue");
            assert_eq!(saved.etag.as_deref(), Some("\"whole\""));
            let e = crate::first_index(&http, &url, &headers, &now())
                .await
                .unwrap_err();
            assert_eq!(Error::from(e).kind(), ErrorKind::Network);
            assert_eq!(lock(&seen).len(), 4);
        });
    }

    #[test]
    fn a_catalogue_observes_the_pause_requested_for_its_host() {
        let (base, seen) = serve(|_, s| {
            say(s, "429 Too Many Requests", "Retry-After: 90\r\n", b"");
        });
        with_http(async |http, _| {
            http.configure(&NetworkSettings {
                retries: 0,
                ..NetworkSettings::default()
            });
            let e = http.bytes(&base, 10, &now()).await.unwrap_err();
            assert_eq!(e.kind(), ErrorKind::RateLimited);
            let url = Url::parse(&format!("{base}/index.pb")).unwrap();
            let e = crate::first_index(&http, &url, &crate::Validators::default(), &now())
                .await
                .unwrap_err();
            assert_eq!(Error::from(e).kind(), ErrorKind::RateLimited);
            assert_eq!(lock(&seen).len(), 1);
        });
    }

    #[test]
    fn migrated_repository_uses_only_the_original_urls_validators() {
        let (base, seen) = serve(|head, s| {
            if head.starts_with("GET /repo/index.pb ") {
                say(
                    s,
                    "200 OK",
                    "ETag: \"new\"\r\n",
                    include_bytes!("../fixtures/index.pb"),
                );
            } else if head.starts_with("GET /blocked/") {
                say(s, "403 Forbidden", "", b"");
            } else {
                say(s, "404 Not Found", "", b"");
            }
        });
        with_http(async |http, _| {
            let saved = crate::Validators {
                etag: Some("\"old\"".into()),
                modified: None,
            };
            let url = Url::parse(&format!("{base}/repo/index.min.json")).unwrap();
            let (data, validators) = crate::first_index(&http, &url, &saved, &now())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(crate::decode(&data).unwrap().name, "Keiyoushi");
            assert!(validators.etag.is_none());
            let url = Url::parse(&format!("{base}/blocked/index.min.json")).unwrap();
            assert!(
                crate::first_index(&http, &url, &saved, &now())
                    .await
                    .is_err()
            );
            let heads = lock(&seen);
            assert!(heads[0].contains("if-none-match: \"old\""));
            assert!(heads[1].starts_with("GET /repo/repo.json "));
            assert!(
                heads[1..3]
                    .iter()
                    .all(|head| !head.contains("if-none-match"))
            );
            assert_eq!(heads.len(), 4);
        });
    }

    #[test]
    fn cache_honours_the_current_limit_and_server_directives() {
        let count = AtomicUsize::new(0);
        let (base, seen) = serve(move |_, s| match count.fetch_add(1, Ordering::SeqCst) {
            0 => say(
                s,
                "200 OK",
                "Cache-Control: max-age=60\r\nETag: \"old\"\r\n",
                b"large",
            ),
            1 => say(s, "200 OK", "Cache-Control: no-cache\r\n", b"new"),
            2 => say(
                s,
                "200 OK",
                "Cache-Control: public\r\nCache-Control: No-Store\r\n",
                b"secret",
            ),
            _ => say(s, "200 OK", "", b"latest"),
        });
        with_http(async |http, _| {
            let ask = async |limit| {
                http.cached(&base, limit, Duration::from_secs(60), &now())
                    .await
                    .unwrap()
                    .body
            };
            assert_eq!(ask(10).await, b"large");
            assert_eq!(
                http.cached(&base, 10, Duration::ZERO, &now())
                    .await
                    .unwrap()
                    .body,
                b"large"
            );
            assert_eq!(ask(3).await, b"new");
            assert_eq!(ask(10).await, b"secret");
            assert_eq!(ask(10).await, b"latest");
            assert!(
                lock(&seen)[1..]
                    .iter()
                    .all(|h| !h.contains("if-none-match"))
            );
        });
    }

    #[test]
    fn unsolicited_fragments_are_never_published() {
        let (base, _) = serve(|_, s| {
            say(
                s,
                "206 Partial Content",
                "Content-Range: bytes 0-2/8\r\n",
                b"abc",
            );
        });
        with_http(async |http, dir| {
            assert_eq!(
                http.bytes(&base, 10, &now()).await.unwrap_err().kind(),
                ErrorKind::Integrity
            );
            let to = dir.join("package");
            let e = http
                .download(&base, &to, None, 10, &|_, _| {}, &now())
                .await
                .unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Integrity);
            assert!(!to.exists());
        });
    }

    #[test]
    fn a_changed_package_is_not_spliced_onto_the_previous_version() {
        let count = AtomicUsize::new(0);
        let (base, seen) = serve(move |_, s| {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                let _ =
                    s.write_all(b"HTTP/1.1 200 OK\r\nETag: \"v1\"\r\nContent-Length: 6\r\n\r\nold");
            } else {
                say(
                    s,
                    "206 Partial Content",
                    "ETag: \"v2\"\r\nContent-Range: bytes 3-5/6\r\n",
                    b"new",
                );
            }
        });
        with_http(async |http, dir| {
            let to = dir.join("package");
            let e = http
                .download(&base, &to, None, 10, &|_, _| {}, &now())
                .await
                .unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Integrity);
            assert!(!to.exists());
            assert!(lock(&seen)[1].contains("if-range: \"v1\""));
        });
    }

    #[test]
    fn an_interrupted_download_respects_zero_retries() {
        let count = AtomicUsize::new(0);
        let (base, seen) = serve(move |_, s| {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nold");
            } else {
                say(s, "200 OK", "", b"second");
            }
        });
        with_http(async |http, dir| {
            http.configure(&NetworkSettings {
                retries: 0,
                ..NetworkSettings::default()
            });
            let to = dir.join("package");
            let e = http
                .download(&base, &to, None, 10, &|_, _| {}, &now())
                .await
                .unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Network);
            assert!(!to.exists());
            assert_eq!(lock(&seen).len(), 1);
        });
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
                Some(from) => say(
                    s,
                    "206 Partial Content",
                    &format!(
                        "Content-Range: bytes {from}-{}/{}\r\n",
                        file.len() - 1,
                        file.len()
                    ),
                    &file[from..],
                ),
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
