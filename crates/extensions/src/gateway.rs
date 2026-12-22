//! Requests to sources: shared, repeated when that helps, remembered for a moment.
use crate::{Extensions, lock};
use std::{
    collections::BTreeSet,
    future::Future,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use sumiya_core::{
    Ctl, Error, ErrorKind, Feed, Field, PageArrival, Priority, Result, SourceChapter,
    SourceDetails, SourceGateway, SourceId, SourceInfo, SourceManga, SourcePage, ensure,
};
use sumiya_jvm::{Artifact, Pool, retry_after};

/// How long an answer is good enough to be shown again.
const LISTS: Duration = Duration::from_secs(180);
const DETAILS: Duration = Duration::from_secs(60);
/// The longest pause a site asks for that is waited for in silence.
const PATIENCE: Duration = Duration::from_secs(10);

/// What identifies a request whose answer can be shared.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Question {
    pub source: SourceId,
    /// The request itself, as JSON.
    text: String,
}
#[derive(Clone)]
pub(crate) struct Answer {
    at: Instant,
    value: Value,
}
#[derive(Clone)]
enum Value {
    List(Arc<SourcePage>),
    Details(Arc<SourceDetails>),
}
impl Answer {
    fn is_fresh(&self) -> bool {
        self.at.elapsed()
            < match self.value {
                Value::List(_) => LISTS,
                Value::Details(_) => DETAILS,
            }
    }
}

/// The wait before another attempt, or nothing if there should not be one.
fn again(e: &Error, attempt: u32, retries: u32, ctl: &Ctl) -> Option<Duration> {
    if attempt >= retries {
        return None;
    }
    match e.kind() {
        ErrorKind::Network => Some(Duration::from_millis(500 << (attempt * 2).min(6))),
        ErrorKind::RateLimited => {
            let wait = retry_after(e).unwrap_or(Duration::from_secs(3 << attempt.min(4)));
            (wait <= PATIENCE).then_some(wait)
        }
        // Whoever looks at the screen has waited long enough.
        ErrorKind::Timeout if ctl.priority() == Priority::Background && attempt == 0 => {
            Some(Duration::from_secs(2))
        }
        _ => None,
    }
}

impl Extensions {
    fn online(&self) -> Result<()> {
        ensure!(!self.0.http.is_offline(), Offline, "offline mode is on");
        Ok(())
    }

    /// Run a request on the installed version of the extension of a source. If that
    /// cannot be loaded, the version before it takes its place.
    pub(crate) async fn with<T, Fut>(
        &self,
        source: SourceId,
        ctl: &Ctl,
        ask: impl Fn(Pool, Artifact, Ctl) -> Fut + Send + Sync,
    ) -> Result<T>
    where
        T: Send,
        Fut: Future<Output = Result<T>> + Send,
    {
        let mut restored = false;
        loop {
            let at = self.disk(ctl, move |this| this.artifact(source)).await?;
            let door = self.door(&at.package);
            let open = tokio::select! {
                open = door.read() => open,
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            };
            // An update may have come through while we stood in front of the door.
            let current = self.disk(ctl, move |this| this.artifact(source)).await?;
            let result = ask(self.0.pool.clone(), current.clone(), ctl.clone()).await;
            drop(open);
            if result.is_ok() {
                self.compare_later(&current);
            }
            match result {
                Err(e) if e.kind() == ErrorKind::Load && !restored => {
                    restored = true;
                    if !self.restore_previous(&current, source, ctl).await {
                        return Err(e);
                    }
                }
                other => return other,
            }
        }
    }

    /// `with`, for requests over the network that may be repeated. `timed` ones count
    /// for the average time the source takes.
    async fn request<T, Fut>(
        &self,
        source: SourceId,
        timed: bool,
        ctl: &Ctl,
        ask: impl Fn(Pool, Artifact, Ctl) -> Fut + Send + Sync,
    ) -> Result<T>
    where
        T: Send,
        Fut: Future<Output = Result<T>> + Send,
    {
        self.online()?;
        let retries = u32::from(lock(&self.0.settings).network.retries);
        let mut attempt = 0;
        loop {
            let start = Instant::now();
            let result = self.with(source, ctl, &ask).await;
            let time = timed.then(|| start.elapsed());
            self.note_result(source, result.as_ref().err(), time);
            let wait = match &result {
                Err(e) => again(e, attempt, retries, ctl),
                Ok(_) => None,
            };
            let Some(wait) = wait else { return result };
            attempt += 1;
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            }
        }
    }

    fn remembered(&self, question: &Question) -> Option<Value> {
        let answer = self.0.answers.get(question)?;
        if answer.is_fresh() {
            return Some(answer.value);
        }
        self.0.answers.remove(question);
        None
    }
    fn remember(&self, question: Question, value: Value, weight: usize) {
        let answer = Answer {
            at: Instant::now(),
            value,
        };
        self.0.answers.insert(question, answer, weight as u64);
    }
}

fn weight(items: &[SourceManga]) -> usize {
    let len = |s: &Option<String>| s.as_ref().map_or(0, String::len);
    items
        .iter()
        .map(|m| {
            256 + m.url.len() + m.title.len() + len(&m.cover) + len(&m.description) + len(&m.memo)
        })
        .sum()
}

#[async_trait::async_trait]
impl SourceGateway for Extensions {
    fn sources(&self) -> Result<Vec<SourceInfo>> {
        self.usable_sources()
    }

    async fn list(
        &self,
        source: SourceId,
        feed: &Feed,
        page: u32,
        ctl: &Ctl,
    ) -> Result<SourcePage> {
        let question = Question {
            source,
            text: serde_json::to_string(&(feed, page))?,
        };
        if let Some(Value::List(known)) = self.remembered(&question) {
            return Ok((*known).clone());
        }
        let (this, feed, key) = (self.clone(), feed.clone(), question.clone());
        let found = self
            .0
            .lists
            .run(question, ctl, move |ctl| async move {
                let found = this
                    .request(source, true, &ctl, |pool, at, ctl| {
                        let feed = feed.clone();
                        async move { pool.list(&at, source, &feed, page, &ctl).await }
                    })
                    .await?;
                let found = Arc::new(found);
                // An empty list may be a hiccup of the site.
                if !found.items.is_empty() {
                    this.remember(key, Value::List(found.clone()), weight(&found.items));
                }
                Ok(found)
            })
            .await?;
        Ok((*found).clone())
    }

    async fn details(
        &self,
        source: SourceId,
        manga: &SourceManga,
        ctl: &Ctl,
    ) -> Result<SourceDetails> {
        let question = Question {
            source,
            text: serde_json::to_string(&(&manga.url, &manga.memo))?,
        };
        // An update of the library wants to know what is new, not what was.
        if ctl.priority() != Priority::Background
            && let Some(Value::Details(known)) = self.remembered(&question)
        {
            return Ok((*known).clone());
        }
        let (this, manga, key) = (self.clone(), manga.clone(), question.clone());
        let found = self
            .0
            .details
            .run(question, ctl, move |ctl| async move {
                let found = this
                    .request(source, true, &ctl, |pool, at, ctl| {
                        let manga = manga.clone();
                        async move { pool.details(&at, source, &manga, &ctl).await }
                    })
                    .await?;
                let found = Arc::new(found);
                let size = weight(std::slice::from_ref(&found.manga)) + found.chapters.len() * 200;
                this.remember(key, Value::Details(found.clone()), size);
                Ok(found)
            })
            .await?;
        Ok((*found).clone())
    }

    async fn pages(
        &self,
        source: SourceId,
        chapter: &SourceChapter,
        first: u32,
        limit: u32,
        dir: &Path,
        arrival: &(dyn Fn(PageArrival) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<u32> {
        self.online()?;
        let retries = u32::from(lock(&self.0.settings).network.retries);
        let end = first.saturating_add(limit);
        let arrived = Mutex::new((None, BTreeSet::new()));
        // Repeated attempts bring some pages again; each is announced once.
        let announce = |a: PageArrival| {
            let mut seen = lock(&arrived);
            let new = match a {
                PageArrival::Count(n) => seen.0.replace(n) != Some(n),
                PageArrival::Page { index, .. } => seen.1.insert(index),
            };
            drop(seen);
            if new {
                arrival(a);
            }
        };
        let mut attempt = 0;
        let mut before = 0;
        loop {
            let from = {
                let seen = lock(&arrived);
                (first..end).find(|i| !seen.1.contains(i)).unwrap_or(end)
            };
            let result = self
                .with(source, ctl, |pool, at, ctl| {
                    let announce = &announce;
                    async move {
                        pool.pages(&at, source, chapter, from, end - from, dir, announce, &ctl)
                            .await
                    }
                })
                .await;
            self.note_result(source, result.as_ref().err(), None);
            let have = lock(&arrived).1.len();
            if have > before {
                attempt = 0;
                before = have;
            }
            let wait = match &result {
                Err(e) => again(e, attempt, retries, ctl),
                Ok(_) => None,
            };
            let Some(wait) = wait else { return result };
            attempt += 1;
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            }
        }
    }

    async fn cover(&self, source: SourceId, url: &str, ctl: &Ctl) -> Result<Vec<u8>> {
        let (this, address) = (self.clone(), url.to_owned());
        let key = (source, url.to_owned());
        let bytes = self
            .0
            .covers
            .run(key, ctl, move |ctl| async move {
                let bytes = this
                    .request(source, false, &ctl, |pool, at, ctl| {
                        let address = address.clone();
                        async move { pool.cover(&at, source, &address, &ctl).await }
                    })
                    .await?;
                Ok(Arc::new(bytes))
            })
            .await?;
        Ok(Arc::try_unwrap(bytes).unwrap_or_else(|shared| (*shared).clone()))
    }

    async fn filters(&self, source: SourceId, ctl: &Ctl) -> Result<Vec<Field>> {
        let this = self.clone();
        let fields = self
            .0
            .fields
            .run(source, ctl, move |ctl| async move {
                let fields = this
                    .with(source, &ctl, |pool, at, ctl| async move {
                        pool.filters(&at, source, &ctl).await
                    })
                    .await?;
                Ok(Arc::new(fields))
            })
            .await?;
        Ok((*fields).clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_only_what_can_succeed() {
        let ctl = |p| Ctl::new(p);
        let e = |kind| Error::new(kind, "");
        let screen = ctl(Priority::Visible);
        assert!(again(&e(ErrorKind::Network), 0, 2, &screen).is_some());
        assert!(again(&e(ErrorKind::Network), 2, 2, &screen).is_none());
        assert!(again(&e(ErrorKind::Timeout), 0, 2, &screen).is_none());
        assert!(again(&e(ErrorKind::Timeout), 0, 2, &ctl(Priority::Background)).is_some());
        for kind in [
            ErrorKind::Challenge,
            ErrorKind::Corrupt,
            ErrorKind::Load,
            ErrorKind::Worker,
        ] {
            assert!(again(&e(kind), 0, 2, &screen).is_none());
        }
        let long = e(ErrorKind::RateLimited).arg("seconds", 120);
        assert!(again(&long, 0, 2, &screen).is_none());
        let short = e(ErrorKind::RateLimited).arg("seconds", 4);
        assert_eq!(again(&short, 0, 2, &screen), Some(Duration::from_secs(4)));
    }
}
