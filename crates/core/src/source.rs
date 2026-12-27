//! The contract with online sources. The extension host implements [`SourceGateway`];
//! downloads, library updates and global search only ever see the trait.
use crate::{
    CancellationToken, Chapter, ErrorKind, Manga, PackageName, Priority, Result, SourceId,
    Timestamp,
};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

#[derive(Debug)]
struct Level {
    priority: AtomicU8,
    // Only allocated if someone actually waits for a promotion.
    changed: Mutex<Option<CancellationToken>>,
}

/// A priority that can still rise while the work waits or runs: a page fetched ahead
/// becomes the page on screen.
#[derive(Clone, Debug)]
pub struct Urgency(Arc<Level>);
impl Urgency {
    pub fn new(priority: Priority) -> Self {
        Self(Arc::new(Level {
            priority: AtomicU8::new(priority as u8),
            changed: Mutex::default(),
        }))
    }
    pub fn get(&self) -> Priority {
        Priority::ALL[usize::from(self.0.priority.load(Ordering::Relaxed))]
    }
    fn changed(&self) -> MutexGuard<'_, Option<CancellationToken>> {
        self.0
            .changed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
    /// Make the work at least this urgent. It never becomes less so.
    pub fn raise(&self, to: Priority) {
        if to >= self.get() {
            return;
        }
        let signal = {
            let mut changed = self.changed();
            if to >= self.get() {
                return;
            }
            self.0.priority.store(to as u8, Ordering::Relaxed);
            changed.take()
        };
        if let Some(signal) = signal {
            signal.cancel();
        }
    }
    /// Wait until the priority is higher than `from`, even if it rose before the wait.
    pub async fn raised(&self, from: Priority) -> Priority {
        loop {
            let signal = {
                let mut changed = self.changed();
                let now = self.get();
                if now < from {
                    return now;
                }
                changed.get_or_insert_with(CancellationToken::new).clone()
            };
            signal.cancelled().await;
        }
    }
}

/// How a request should be treated while it runs.
#[derive(Clone, Debug)]
pub struct Ctl {
    pub urgency: Urgency,
    pub cancel: CancellationToken,
    pub timeout: Option<Duration>,
}
#[cfg(any(target_os = "android", test))]
thread_local! {
    static CURRENT: std::cell::RefCell<Option<CancellationToken>> = const { std::cell::RefCell::new(None) };
}

impl Ctl {
    /// Android document providers can block inside an ordinary file operation. Let them
    /// check the cancellation of the job that made the call, on that job's own thread.
    #[inline]
    pub fn in_job<T>(cancel: CancellationToken, work: impl FnOnce() -> T) -> T {
        #[cfg(any(target_os = "android", test))]
        let _scope = {
            struct Scope(Option<CancellationToken>);
            impl Drop for Scope {
                fn drop(&mut self) {
                    CURRENT.set(self.0.take());
                }
            }
            Scope(CURRENT.replace(Some(cancel)))
        };
        #[cfg(not(any(target_os = "android", test)))]
        drop(cancel);
        work()
    }

    #[cfg(any(target_os = "android", test))]
    pub fn job_cancelled() -> bool {
        CURRENT.with_borrow(|current| {
            current
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
        })
    }

    pub fn new(priority: Priority) -> Self {
        Self {
            urgency: Urgency::new(priority),
            cancel: CancellationToken::new(),
            timeout: None,
        }
    }
    pub fn priority(&self) -> Priority {
        self.urgency.get()
    }
    #[must_use]
    pub fn cancel_with(mut self, cancel: CancellationToken) -> Self {
        self.cancel = cancel;
        self
    }
    #[must_use]
    pub fn timeout(mut self, limit: Duration) -> Self {
        self.timeout = Some(limit);
        self
    }
    /// Fails once the work is no longer wanted.
    pub fn check(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            Err(crate::Error::cancelled())
        } else {
            Ok(())
        }
    }
}

#[test]
fn a_panicking_job_cannot_cancel_the_next_document_open() {
    let cancel = CancellationToken::new();
    let nested = cancel.clone();
    Ctl::in_job(CancellationToken::new(), || {
        let seen = std::sync::atomic::AtomicBool::new(false);
        let result = std::panic::catch_unwind(|| {
            Ctl::in_job(nested, || {
                cancel.cancel();
                seen.store(Ctl::job_cancelled(), Ordering::Relaxed);
                panic!("worker failed");
            });
        });
        assert!(result.is_err() && seen.load(Ordering::Relaxed));
        assert!(!Ctl::job_cancelled());
    });
}

/// Maximum stored length of a source's title, cover or chapter address.
pub const URL_BYTES: usize = 8192;

/// A title as a source describes it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceManga {
    pub url: String,
    pub title: String,
    pub cover: Option<String>,
    pub description: Option<String>,
    pub artist: Option<String>,
    pub author: Option<String>,
    pub status: i64,
    pub genres: Vec<String>,
    /// Private state of the extension, returned to it untouched.
    pub memo: Option<String>,
}
impl SourceManga {
    /// An extension may use a relative address or a private identifier, but not an
    /// empty or oversized one: it is part of the title's identity.
    pub fn has_usable_url(&self) -> bool {
        !self.url.is_empty() && self.url.len() <= URL_BYTES
    }
}
impl From<&Manga> for SourceManga {
    fn from(m: &Manga) -> Self {
        Self {
            url: m.url.clone(),
            title: m.title.clone(),
            cover: m.cover_url.clone(),
            description: m.description.clone(),
            artist: m.artist.clone(),
            author: m.author.clone(),
            status: m.publication.code(),
            genres: m.genres.clone(),
            memo: m.memo.clone(),
        }
    }
}

/// A chapter as a source describes it. `uploaded` is in milliseconds, as extensions
/// give it; zero means unknown.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceChapter {
    pub url: String,
    pub title: String,
    pub scanlator: Option<String>,
    pub uploaded: i64,
    /// Negative when the source has no number.
    pub number: f64,
    pub memo: Option<String>,
}
impl SourceChapter {
    pub fn uploaded_at(&self) -> Option<Timestamp> {
        (self.uploaded > 0).then_some(Timestamp(self.uploaded / 1000))
    }
}
impl From<&Chapter> for SourceChapter {
    fn from(c: &Chapter) -> Self {
        Self {
            url: c.url.clone(),
            title: c.title.clone(),
            scanlator: c.scanlator.clone(),
            uploaded: c.uploaded.map_or(0, |t| t.0 * 1000),
            number: c.number.unwrap_or(-1.),
            memo: c.memo.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourcePage {
    pub items: Vec<SourceManga>,
    pub more: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceDetails {
    pub manga: SourceManga,
    pub chapters: Vec<SourceChapter>,
}

/// What the reader asks a source to list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Feed {
    Popular,
    Latest,
    Search {
        query: String,
        /// Changed filters by key, as [`Field::key`] names them.
        filters: Vec<(String, FieldValue)>,
    },
}

/// One control of a source's filters or preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub key: String,
    /// Related options come as "Group / Option".
    pub title: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(flatten)]
    pub control: FieldControl,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum FieldControl {
    /// For preferences the stored text is never revealed: it may be a password.
    Text {
        value: String,
        #[serde(default)]
        secret: bool,
        /// A text is stored, though `value` does not show it.
        #[serde(default)]
        saved: bool,
    },
    Toggle {
        value: bool,
    },
    /// 0 ignores the option, 1 asks for it, 2 excludes it. Changed with
    /// [`FieldValue::Select`].
    Tri {
        value: i64,
    },
    /// `value` is -1 while nothing is chosen.
    Select {
        value: i64,
        choices: Vec<String>,
    },
    /// A heading or an explanation between the others: nothing to set. The title of a
    /// separator is empty.
    Label,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FieldValue {
    Toggle(bool),
    Select(i64),
    Text(String),
}

/// What is known about an installed source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceInfo {
    pub id: SourceId,
    pub package: PackageName,
    pub name: String,
    pub language: String,
    pub version: i64,
    pub configurable: bool,
    /// The extension offers a feed of recent updates.
    pub latest: bool,
    pub favorite: bool,
    pub enabled: bool,
    /// Lower comes first.
    pub order: i64,
    pub health: SourceHealth,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceHealth {
    pub last_success: Option<Timestamp>,
    pub last_failure: Option<Timestamp>,
    pub last_error: Option<String>,
    /// Moving average of the time an answer takes.
    pub latency_ms: Option<u32>,
    pub successes: u32,
    pub failures: u32,
}

/// Progress of a request that brings pages to disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageArrival {
    /// The chapter's length is known.
    Count(u32),
    /// The file `<index>.img` is complete in the requested directory.
    Page { index: u32, bytes: u64 },
}

#[async_trait::async_trait]
pub trait SourceGateway: Send + Sync + 'static {
    /// Installed and enabled sources.
    fn sources(&self) -> Result<Vec<SourceInfo>>;
    async fn list(&self, source: SourceId, feed: &Feed, page: u32, ctl: &Ctl)
    -> Result<SourcePage>;
    async fn details(
        &self,
        source: SourceId,
        manga: &SourceManga,
        ctl: &Ctl,
    ) -> Result<SourceDetails>;
    /// Fetch pages `first..first + limit` of a chapter into `dir`, reporting each one
    /// as soon as its file is complete. Returns how many pages the chapter has.
    async fn pages(
        &self,
        source: SourceId,
        chapter: &SourceChapter,
        first: u32,
        limit: u32,
        dir: &Path,
        arrival: &(dyn Fn(PageArrival) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<u32>;
    /// Fetch a cover through the extension's own client, so its headers apply.
    async fn cover(&self, source: SourceId, url: &str, ctl: &Ctl) -> Result<Vec<u8>>;
    async fn filters(&self, source: SourceId, ctl: &Ctl) -> Result<Vec<Field>>;
}

/// A gateway for machines without the online components: every request says so.
pub struct NoSources;
#[async_trait::async_trait]
impl SourceGateway for NoSources {
    fn sources(&self) -> Result<Vec<SourceInfo>> {
        Ok(Vec::new())
    }
    async fn list(&self, _: SourceId, _: &Feed, _: u32, _: &Ctl) -> Result<SourcePage> {
        Err(missing())
    }
    async fn details(&self, _: SourceId, _: &SourceManga, _: &Ctl) -> Result<SourceDetails> {
        Err(missing())
    }
    async fn pages(
        &self,
        _: SourceId,
        _: &SourceChapter,
        _: u32,
        _: u32,
        _: &Path,
        _: &(dyn Fn(PageArrival) + Send + Sync),
        _: &Ctl,
    ) -> Result<u32> {
        Err(missing())
    }
    async fn cover(&self, _: SourceId, _: &str, _: &Ctl) -> Result<Vec<u8>> {
        Err(missing())
    }
    async fn filters(&self, _: SourceId, _: &Ctl) -> Result<Vec<Field>> {
        Err(missing())
    }
}
fn missing() -> crate::Error {
    crate::Error::new(
        ErrorKind::Component,
        "the online sources component is not installed",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fields_match_the_worker_protocol() {
        let raw = r#"{"key":"1.2","title":"Genere / Azione","type":"select","value":0,"choices":["Ignora","Includi"]}"#;
        let field: Field = serde_json::from_str(raw).unwrap();
        assert!(
            matches!(&field.control, FieldControl::Select { value: 0, choices } if choices.len() == 2)
        );
        assert_eq!(serde_json::to_string(&FieldValue::Select(1)).unwrap(), "1");
        assert_eq!(
            serde_json::from_str::<FieldValue>("true").unwrap(),
            FieldValue::Toggle(true)
        );
    }
}
