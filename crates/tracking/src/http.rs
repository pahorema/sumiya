//! Requests to a service: paced, bounded, and with failures told apart.
use reqwest::{Method, RequestBuilder, Response, StatusCode, Url, header::HeaderMap};
use serde::de::DeserializeOwned;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use sumiya_core::{Ctl, Error, ErrorKind, Priority, Result, bail, ensure};
use sumiya_diagnostics::Metric;

const MAX_BODY: usize = 32 << 20;
const MINUTE: Duration = Duration::from_secs(60);
/// Someone looking at the screen is told rather than left waiting longer than this.
const PATIENCE: Duration = Duration::from_secs(15);

/// Never more requests per minute than the service allows, and none at all while it
/// asks for a pause.
struct Pace {
    ceiling: u32,
    limit: u32,
    sent: VecDeque<Instant>,
    closed: Arc<Mutex<Option<Instant>>>,
}
impl Pace {
    fn new(per_minute: u32, closed: Arc<Mutex<Option<Instant>>>) -> Self {
        Self {
            ceiling: per_minute,
            limit: per_minute,
            sent: VecDeque::new(),
            closed,
        }
    }
    fn learn(&mut self, limit: u32) {
        // The service states the whole allowance, not just our share.
        self.limit = self.ceiling.min(limit - limit / 10);
    }
    /// How long until another request may leave. Books it when that is now.
    fn book(&mut self, now: Instant) -> Duration {
        if let Some(until) = self
            .closed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .filter(|u| *u > now)
        {
            return until - now;
        }
        while self.sent.front().is_some_and(|t| now - *t >= MINUTE) {
            self.sent.pop_front();
        }
        if self.sent.len() < self.limit.max(1) as usize {
            self.sent.push_back(now);
            return Duration::ZERO;
        }
        MINUTE - (now - self.sent[0])
    }
}

pub(crate) struct Http {
    client: reqwest::Client,
    pace: Mutex<Pace>,
}

/// Addresses must be encrypted; only a server on this very computer may do without.
pub(crate) fn endpoint(raw: &str) -> Result<Url> {
    let url = Url::parse(raw)
        .map_err(|e| Error::from_cause(ErrorKind::Invalid, e).context("service address"))?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
    ensure!(
        url.scheme() == "https" || url.scheme() == "http" && local,
        Invalid,
        "{} is not encrypted",
        url.host_str().unwrap_or_default()
    );
    Ok(url)
}

/// `application/x-www-form-urlencoded`.
pub(crate) fn form<'a>(fields: impl IntoIterator<Item = (&'a str, String)>) -> String {
    // Only the encoding of the query is used; the address goes nowhere.
    let mut url = Url::parse("http://form.invalid/").unwrap_or_else(|_| unreachable!());
    url.query_pairs_mut().extend_pairs(fields);
    url.query().unwrap_or_default().to_owned()
}

impl Http {
    pub fn new(per_minute: u32, closed: Arc<Mutex<Option<Instant>>>) -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("Sumiya/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| Error::from_cause(ErrorKind::Internal, e))?;
        Ok(Self {
            client,
            pace: Mutex::new(Pace::new(per_minute, closed)),
        })
    }
    pub fn request(&self, method: Method, url: Url) -> RequestBuilder {
        self.client.request(method, url)
    }
    fn pace<T>(&self, f: impl FnOnce(&mut Pace) -> T) -> T {
        f(&mut self.pace.lock().unwrap_or_else(PoisonError::into_inner))
    }

    async fn turn(&self, ctl: &Ctl) -> Result<()> {
        loop {
            let wait = self.pace(|p| p.book(Instant::now()));
            if wait.is_zero() {
                return Ok(());
            }
            // List imports and the queue can span several minutes. Only an
            // interactive request needs a quick answer.
            if wait > MINUTE || wait > PATIENCE && ctl.priority() == Priority::Visible {
                return Err(limited(wait));
            }
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            }
        }
    }

    /// Send and read the whole answer, whatever its status.
    pub async fn send(&self, request: RequestBuilder, ctl: &Ctl) -> Result<(StatusCode, Vec<u8>)> {
        self.turn(ctl).await?;
        let _timer = Metric::Http.timer();
        let work = async {
            let mut response = request.send().await.map_err(network)?;
            self.learn(&response);
            let mut body = Vec::new();
            while let Some(part) = response.chunk().await.map_err(network)? {
                ensure!(
                    body.len() + part.len() <= MAX_BODY,
                    Corrupt,
                    "the answer is too large"
                );
                body.extend_from_slice(&part);
            }
            Ok((response.status(), body))
        };
        tokio::select! {
            answer = work => answer,
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
        }
    }
    fn learn(&self, response: &Response) {
        let number = |headers: &HeaderMap, name: &str| -> Option<u32> {
            headers.get(name)?.to_str().ok()?.trim().parse().ok()
        };
        let headers = response.headers();
        if let Some(limit) = number(headers, "x-ratelimit-limit") {
            self.pace(|p| p.learn(limit));
        }
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            let wait = number(headers, "retry-after").unwrap_or(60).clamp(1, 3600);
            self.close_for(Duration::from_secs(u64::from(wait)));
        }
    }
    pub fn close_for(&self, wait: Duration) {
        self.pace(|p| {
            let mut closed = p.closed.lock().unwrap_or_else(PoisonError::into_inner);
            *closed = (*closed).max(Some(Instant::now() + wait));
        });
    }
}

fn limited(wait: Duration) -> Error {
    Error::new(
        ErrorKind::RateLimited,
        format!("{} seconds until the next request", wait.as_secs()),
    )
}
/// Addresses may carry secrets, so they are left out of the message.
fn network(e: reqwest::Error) -> Error {
    let kind = if e.is_timeout() {
        ErrorKind::Timeout
    } else if e.is_connect() {
        ErrorKind::Offline
    } else {
        ErrorKind::Network
    };
    Error::from_cause(kind, e.without_url())
}

pub(crate) fn json<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    serde_json::from_slice(body)
        .map_err(|e| Error::from_cause(ErrorKind::Corrupt, e).context("answer of the service"))
}
/// What went wrong, in words short enough for a log.
pub(crate) fn refuse(status: u16, detail: &str) -> Result<()> {
    let detail: String = detail
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    let detail = format!("status {status}: {detail}");
    match status {
        200..=299 => Ok(()),
        400 | 422 => bail!(Invalid, "{detail}"),
        401 => Err(Error::new(ErrorKind::Auth, detail).key("error-tracking-login")),
        404 => bail!(NotFound, "{detail}"),
        429 => bail!(RateLimited, "{detail}"),
        // Both services answer 403 when they are overwhelmed or closed for repairs.
        _ => bail!(Network, "{detail}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pacing() {
        let start = Instant::now();
        let mut pace = Pace::new(2, Arc::default());
        assert!(pace.book(start).is_zero() && pace.book(start).is_zero());
        assert_eq!(
            pace.book(start + Duration::from_secs(20)),
            Duration::from_secs(40)
        );
        assert!(pace.book(start + MINUTE).is_zero());
        *pace.closed.lock().unwrap() = Some(start + MINUTE * 3);
        assert_eq!(pace.book(start + MINUTE * 2), MINUTE);
        assert!(pace.book(start + MINUTE * 3).is_zero());
    }
    #[test]
    fn a_higher_limit_restores_only_our_share_of_the_minute() {
        let mut pace = Pace::new(12, Arc::default());
        let mut now = Instant::now();
        for (limit, allowed) in [(90, 12), (30, 12), (10, 9), (90, 12)] {
            pace.learn(limit);
            for _ in 0..allowed {
                assert!(pace.book(now).is_zero());
            }
            assert_eq!(pace.book(now), MINUTE);
            now += MINUTE;
        }
    }
    #[test]
    fn a_list_import_waits_for_the_next_minute_and_can_be_cancelled() {
        let http = Http::new(1, Arc::default()).unwrap();
        let ctl = Ctl::new(Priority::Background);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            http.turn(&ctl).await.unwrap();
            let wait = http.turn(&ctl);
            tokio::pin!(wait);
            tokio::select! {
                biased;
                result = &mut wait => panic!("list stopped: {result:?}"),
                () = std::future::ready(()) => ctl.cancel.cancel(),
            }
            assert!(wait.await.unwrap_err().is_cancelled());
        });
    }
    #[test]
    fn both_anilist_clients_observe_the_longest_pause() {
        let closed = Arc::default();
        let http = Http::new(12, Arc::clone(&closed)).unwrap();
        let start = Instant::now();
        *closed.lock().unwrap() = Some(start + MINUTE);
        http.close_for(Duration::from_secs(10));
        assert_eq!(http.pace(|p| p.book(start)), MINUTE);
        http.close_for(2 * MINUTE);
        assert!(closed.lock().unwrap().unwrap() >= start + 2 * MINUTE);
    }
    #[test]
    fn addresses_and_forms() {
        assert!(endpoint("https://api.example.org/v2").is_ok());
        assert!(endpoint("http://127.0.0.1:8080/").is_ok());
        assert!(endpoint("http://api.example.org/").is_err());
        assert_eq!(
            form([("a", "1 & 2".to_owned()), ("b", "è".to_owned())]),
            "a=1+%26+2&b=%C3%A8"
        );
    }
}
