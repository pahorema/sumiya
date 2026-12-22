//! One question for many sources, with the answers put together as they arrive.
use crate::matching::{Grouper, WorkCandidate};
use futures_util::{StreamExt, stream};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use sumiya_core::{Ctl, Error, ErrorKind, Feed, Result, SourceGateway, SourceId, SourceInfo};

/// Results taken from one source. The right title is among the first or nowhere.
const PER_SOURCE: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub struct SearchOptions {
    pub query: String,
    /// Language codes; empty means all. Sources in every language always take part.
    pub languages: Vec<String>,
    pub only_favourites: bool,
    /// Exactly these sources, whatever their language.
    pub only: Option<Vec<SourceId>>,
    /// Sources asked at the same time.
    pub at_once: usize,
    /// How long one source may take.
    pub timeout: Duration,
}
impl SearchOptions {
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            languages: Vec::new(),
            only_favourites: false,
            only: None,
            at_once: 8,
            timeout: Duration::from_secs(25),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SourceState {
    Waiting,
    Running,
    Done {
        found: u32,
        /// The source has further pages.
        more: bool,
        took: Duration,
    },
    Failed(Error),
    /// The search was stopped before its turn.
    Stopped,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SourceStatus {
    pub source: SourceId,
    pub name: String,
    pub language: String,
    pub state: SourceState,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GlobalUpdate {
    /// Best answers first.
    pub works: Vec<WorkCandidate>,
    /// In the order they are asked: the reader's favourites first.
    pub sources: Vec<SourceStatus>,
    pub finished: bool,
}
impl GlobalUpdate {
    /// Sources that have nothing more to say.
    pub fn done(&self) -> usize {
        self.sources
            .iter()
            .filter(|s| !matches!(s.state, SourceState::Waiting | SourceState::Running))
            .count()
    }
}

pub struct GlobalSearch {
    gateway: Arc<dyn SourceGateway>,
}

/// "en" speaks for "en-US" too, and a source for all languages for every one.
fn speaks(source: &str, wanted: &[String]) -> bool {
    let source = source.to_ascii_lowercase();
    wanted.is_empty()
        || matches!(source.as_str(), "" | "all" | "multi" | "other")
        || wanted.iter().any(|w| {
            let w = w.to_ascii_lowercase();
            source == w
                || source.starts_with(&format!("{w}-"))
                || w.starts_with(&format!("{source}-"))
        })
}
fn choose(mut sources: Vec<SourceInfo>, o: &SearchOptions) -> Vec<SourceInfo> {
    sources.retain(|s| {
        s.enabled
            && match &o.only {
                Some(only) => only.contains(&s.id),
                None => speaks(&s.language, &o.languages) && (s.favorite || !o.only_favourites),
            }
    });
    sources.sort_by(|a, b| {
        b.favorite
            .cmp(&a.favorite)
            .then(a.order.cmp(&b.order))
            .then_with(|| a.name.cmp(&b.name))
            .then(a.id.cmp(&b.id))
    });
    sources
}

impl GlobalSearch {
    pub fn new(gateway: Arc<dyn SourceGateway>) -> Self {
        Self { gateway }
    }

    /// Ask the sources and report after each one. A source that fails or takes too long
    /// only changes its own state. When the search is cancelled the last update, with
    /// what was found until then, is still returned.
    pub async fn run(
        &self,
        options: &SearchOptions,
        on_update: &(dyn Fn(&GlobalUpdate) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<GlobalUpdate> {
        let query = options.query.trim().to_owned();
        let sources = if query.is_empty() {
            Vec::new()
        } else {
            choose(self.gateway.sources()?, options)
        };
        let mut update = GlobalUpdate {
            sources: sources
                .iter()
                .map(|s| SourceStatus {
                    source: s.id,
                    name: s.name.clone(),
                    language: s.language.clone(),
                    state: SourceState::Waiting,
                })
                .collect(),
            ..GlobalUpdate::default()
        };
        let mut grouper = Grouper::default();
        let feed = Feed::Search {
            query: query.clone(),
            filters: Vec::new(),
        };
        let (started, mut starts) = tokio::sync::mpsc::unbounded_channel();
        let mut answers = stream::iter(sources.iter().enumerate().map(|(at, source)| {
            let (feed, started, gateway) = (&feed, started.clone(), &self.gateway);
            async move {
                let _ = started.send(at);
                let start = Instant::now();
                let one = Ctl { cancel: ctl.cancel.child_token(), ..ctl.clone() }.timeout(options.timeout);
                let result = tokio::select! {
                    result = gateway.list(source.id, feed, 1, &one) => result,
                    () = tokio::time::sleep(options.timeout) => {
                        // The other side learns that nobody is waiting any more.
                        one.cancel.cancel();
                        Err(Error::new(ErrorKind::Timeout, format!("no answer in {:?}", options.timeout)))
                    }
                    () = ctl.cancel.cancelled() => Err(Error::cancelled()),
                };
                (at, result, start.elapsed())
            }
        }))
        .buffer_unordered(options.at_once.max(1));
        on_update(&update);
        loop {
            tokio::select! {
                biased;
                Some(at) = starts.recv() => {
                    if update.sources[at].state == SourceState::Waiting {
                        update.sources[at].state = SourceState::Running;
                    }
                }
                answer = answers.next() => {
                    let Some((at, result, took)) = answer else { break };
                    let source = update.sources[at].source;
                    update.sources[at].state = match result {
                        Ok(page) => {
                            let found = page.items.len() as u32;
                            for manga in page.items.into_iter().take(PER_SOURCE) {
                                grouper.add(source, manga);
                            }
                            SourceState::Done { found, more: page.more, took }
                        }
                        Err(e) if e.is_cancelled() => SourceState::Stopped,
                        Err(e) => {
                            tracing::debug!(%source, "global search: {e:#}");
                            SourceState::Failed(e)
                        }
                    };
                    update.works = grouper.ranked(&query);
                    if ctl.cancel.is_cancelled() {
                        break;
                    }
                    on_update(&update);
                }
            }
        }
        drop(answers);
        for s in &mut update.sources {
            if matches!(s.state, SourceState::Waiting | SourceState::Running) {
                s.state = SourceState::Stopped;
            }
        }
        update.finished = !ctl.cancel.is_cancelled();
        if update.finished {
            on_update(&update);
        }
        Ok(update)
    }
}
