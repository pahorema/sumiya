//! One search over the library and every source, put together by work.
//!
//! [`GlobalSearch`](sumiya_metadata::GlobalSearch) asks and groups. Here the answers meet
//! the library: which of them are already in it, what each work was found as, and which
//! sources have it.
use super::browse::{Known, known};
use crate::App;
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};
use sumiya_core::{
    Context, Ctl, ErrorKind, MangaSummary, Priority, Result, SourceId, SourceInfo, SourceManga,
    text,
};
use sumiya_library::{MatchField, SearchResults, TitleHit};
use sumiya_metadata::{
    Edition, Found, GlobalUpdate, Grouper, SearchOptions, SourceState, SourceStatus, Subject,
    WorkCandidate, aliases_in, score,
};
use tokio::sync::watch;

/// Titles of the library that are compared with what sources found.
const KEPT: usize = 40;

/// What to ask, and whom.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wanted {
    pub query: String,
    /// Language codes; empty means all.
    pub languages: Vec<String>,
    pub only_favourites: bool,
    /// Exactly these sources.
    pub only: Option<Vec<SourceId>>,
}

/// Why a work is among the answers although its title does not say what was typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FoundAs {
    /// Another name of the work.
    Name(String),
    Person(String),
    Genre(String),
    /// Only nearly what was typed.
    Alike,
    Notes,
    Description,
}
/// One source that has the work.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub source: SourceId,
    pub source_name: String,
    pub language: String,
    pub manga: SourceManga,
    /// The title is already in the database, though maybe not in the library.
    pub known: Option<Known>,
}
/// Everything the search knows of one work, or of one edition of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Work {
    /// Stays the same while further sources answer.
    pub key: u64,
    pub title: String,
    pub author: Option<String>,
    pub editions: Vec<Edition>,
    /// The reader's favourite sources first.
    pub offers: Vec<Offer>,
    /// Titles of the library that are this work.
    pub kept: Vec<MangaSummary>,
    pub found_as: Option<FoundAs>,
    /// Sorted, each once.
    pub languages: Vec<String>,
}
impl Work {
    pub fn is_kept(&self) -> bool {
        !self.kept.is_empty()
            || self
                .offers
                .iter()
                .any(|o| o.known.as_ref().is_some_and(|k| k.favorite))
    }
    /// Chapters of the edition that has most, as far as any is known.
    pub fn chapters(&self) -> Option<u32> {
        let known = self
            .offers
            .iter()
            .filter_map(|o| o.known.as_ref())
            .map(|k| k.chapters);
        let kept = self.kept.iter().map(|m| m.counts.total);
        known.chain(kept).max().filter(|n| *n > 0)
    }
    /// How many different sources have it.
    pub fn sources(&self) -> usize {
        let kept = self.kept.iter().map(|m| m.source);
        self.offers
            .iter()
            .map(|o| o.source)
            .chain(kept)
            .collect::<HashSet<_>>()
            .len()
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    /// Best first.
    pub works: Vec<Work>,
    pub sources: Vec<SourceStatus>,
    pub finished: bool,
}

/// The words of a query in every way they may be spelled.
struct Query(Vec<Vec<String>>);
impl Query {
    fn new(typed: &str) -> Self {
        Self(
            text::search_forms(typed)
                .iter()
                .map(|f| f.split(' ').map(str::to_owned).collect())
                .collect(),
        )
    }
    /// Every word typed begins a word of the name.
    fn answers(&self, name: &str) -> bool {
        let forms = text::search_forms(name);
        self.0.iter().any(|words| {
            forms.iter().any(|form| {
                words
                    .iter()
                    .all(|w| form.split(' ').any(|v| v.starts_with(w.as_str())))
            })
        })
    }
    /// How far a work is from what was typed: the very name, one that starts with it, one
    /// that has its words, anything else. Another name counts a little less.
    fn distance(&self, w: &Work) -> u8 {
        let of = |name: &str| {
            let forms = text::search_forms(name);
            let typed = self.0.iter().map(|words| words.join(" "));
            let mut best = if self.answers(name) { 4 } else { 6 };
            for typed in typed {
                if forms.contains(&typed) {
                    best = 0;
                } else if forms.iter().any(|f| f.starts_with(&typed)) {
                    best = best.min(2);
                }
            }
            best
        };
        let other = match &w.found_as {
            Some(FoundAs::Name(name)) => of(name) + 1,
            _ => 7,
        };
        of(&w.title).min(other)
    }
}

fn found_as<'a>(
    query: &Query,
    typed: &str,
    title: &str,
    others: impl Iterator<Item = &'a str>,
    author: Option<&str>,
) -> Option<FoundAs> {
    if query.answers(title) {
        return None;
    }
    let mut names = others.filter(|n| *n != title);
    if let Some(name) = names.find(|n| query.answers(n)) {
        return Some(FoundAs::Name(name.to_owned()));
    }
    if let Some(author) = author.filter(|a| query.answers(a)) {
        return Some(FoundAs::Person(author.to_owned()));
    }
    (text::similarity(typed, title) >= 0.55).then_some(FoundAs::Alike)
}
fn of_hit(hit: &TitleHit) -> Option<FoundAs> {
    let what = hit.matched.clone();
    match hit.field {
        MatchField::Title => None,
        MatchField::Alias => what.map(FoundAs::Name),
        MatchField::People => what.map(FoundAs::Person),
        MatchField::Genre => what.map(FoundAs::Genre),
        MatchField::Notes => Some(FoundAs::Notes),
        MatchField::Description => Some(FoundAs::Description),
    }
}
fn key_of(source: SourceId, url: &str) -> u64 {
    let mut state = DefaultHasher::new();
    (source.0, url).hash(&mut state);
    state.finish()
}
fn languages<'a>(all: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = all
        .filter(|l| !l.is_empty())
        .map(str::to_lowercase)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Give each group its sources, its titles of the library, and the reason it is there.
/// `kept` are the hits of the library, best first; those no source has come as works of
/// their own, before what matches them less.
/// Within a work the reader's favourite sources come first, then the languages in `prefer`.
pub(super) fn arrange(
    typed: &str,
    prefer: &[String],
    groups: &[WorkCandidate],
    sources: &HashMap<SourceId, SourceInfo>,
    known: &HashMap<(SourceId, String), Known>,
    kept: &[TitleHit],
) -> Vec<Work> {
    let query = Query::new(typed);
    let mut works: Vec<Work> = groups
        .iter()
        .filter_map(|g| {
            let first = g.items.first()?;
            let mut offers: Vec<(usize, Offer)> = g
                .items
                .iter()
                .filter_map(|Found { source, manga }| {
                    let about = sources.get(source)?;
                    let rank = usize::from(!about.favorite);
                    let known = known.get(&(*source, manga.url.clone())).cloned();
                    let offer = Offer {
                        source: *source,
                        source_name: about.name.clone(),
                        language: about.language.clone(),
                        manga: manga.clone(),
                        known,
                    };
                    Some((rank, offer))
                })
                .collect();
            offers.sort_by_key(|(rank, o)| {
                (
                    !o.known.as_ref().is_some_and(|k| k.favorite),
                    *rank,
                    language_rank(&o.language, prefer),
                )
            });
            let names: Vec<String> = g
                .items
                .iter()
                .map(|i| i.manga.title.clone())
                .chain(
                    g.items
                        .iter()
                        .filter_map(|i| i.manga.description.as_deref())
                        .flat_map(aliases_in),
                )
                .collect();
            Some(Work {
                key: key_of(first.source, &first.manga.url),
                title: g.title.clone(),
                author: g.author().map(str::to_owned),
                editions: g.editions.clone(),
                found_as: found_as(
                    &query,
                    typed,
                    &g.title,
                    names.iter().map(String::as_str),
                    g.author(),
                ),
                languages: languages(offers.iter().map(|(_, o)| o.language.as_str())),
                offers: offers.into_iter().map(|(_, o)| o).collect(),
                kept: Vec::new(),
            })
        })
        .filter(|w| !w.offers.is_empty())
        .collect();
    let mut alone: Vec<Work> = Vec::new();
    for hit in kept.iter().take(KEPT) {
        let m = &hit.title;
        match home(&works, m) {
            Some(at) => {
                let work = &mut works[at];
                work.kept.push(m.clone());
                if work.found_as == Some(FoundAs::Alike) {
                    work.found_as = of_hit(hit).or(Some(FoundAs::Alike));
                }
                work.languages = languages(
                    work.languages
                        .iter()
                        .map(String::as_str)
                        .chain(m.language.as_deref()),
                );
            }
            None => match alone
                .iter_mut()
                .find(|w| w.kept[0].work.is_some() && w.kept[0].work == m.work)
            {
                Some(work) => work.kept.push(m.clone()),
                None => alone.push(Work {
                    key: key_of(m.source, &format!("library/{}", m.id)),
                    title: m.title.clone(),
                    author: m.author.clone(),
                    editions: Vec::new(),
                    offers: Vec::new(),
                    kept: vec![m.clone()],
                    found_as: of_hit(hit),
                    languages: languages(m.language.as_deref().into_iter()),
                }),
            },
        }
    }
    // The closest name first, wherever it comes from; among equals what the reader has.
    let mut all: Vec<Work> = alone.into_iter().chain(works).collect();
    all.sort_by_cached_key(|w| query.distance(w));
    all
}
/// How early the reader would choose a language. A source for all of them suits as well as
/// the first.
fn language_rank(code: &str, prefer: &[String]) -> usize {
    let base = |l: &str| l.split(['-', '_']).next().unwrap_or(l).to_lowercase();
    if matches!(code, "all" | "multi") {
        return 0;
    }
    prefer
        .iter()
        .position(|p| base(p) == base(code))
        .unwrap_or(prefer.len())
}
/// The work a title of the library belongs to: the very same title, or one that is the
/// same work beyond doubt.
fn home(works: &[Work], m: &MangaSummary) -> Option<usize> {
    let same = |o: &Offer| o.known.as_ref().is_some_and(|k| k.id == m.id);
    if let Some(at) = works.iter().position(|w| w.offers.iter().any(same)) {
        return Some(at);
    }
    let subject = Subject::from(m);
    let mut best: Option<(usize, f32)> = None;
    for (at, work) in works.iter().enumerate() {
        // Comparing takes a while: only names that are somewhat alike get that far.
        let near = work
            .offers
            .iter()
            .map(|o| o.manga.title.as_str())
            .any(|t| text::similarity(t, &m.title) >= 0.6);
        if !near {
            continue;
        }
        let fit = work
            .offers
            .iter()
            .take(6)
            .map(|o| score(&subject, &Subject::from(&o.manga)))
            .filter(|s| s.is_same())
            .map(|s| s.confidence)
            .fold(0., f32::max);
        if fit > 0. && best.is_none_or(|(_, b)| fit > b) {
            best = Some((at, fit));
        }
    }
    best.map(|(at, _)| at)
}

impl App {
    /// What the library itself has: titles, chapters and recognised text. Quick enough to
    /// run at every keystroke.
    pub async fn search_library(&self, typed: String, limit: usize) -> Result<SearchResults> {
        self.query(move |library| {
            let mut found = library.search(&typed, limit)?;
            // The database also remembers titles that were only listed by a source.
            found.titles.retain(|h| h.title.favorite);
            Ok(found)
        })
        .await
    }

    /// Works of the library alone, in the form the whole search has.
    pub fn works_of(&self, typed: &str, hits: &[TitleHit]) -> Vec<Work> {
        arrange(typed, &[], &[], &HashMap::new(), &HashMap::new(), hits)
    }

    /// Ask the sources. `tell` hears of every step, with the works found so far; a slow
    /// listener misses some, never the last.
    pub async fn search_online(
        &self,
        wanted: Wanted,
        kept: Vec<TitleHit>,
        tell: impl Fn(Answer) + Send + Sync + 'static,
        ctl: &Ctl,
    ) -> Result<()> {
        let options = SearchOptions {
            languages: wanted.languages,
            only_favourites: wanted.only_favourites,
            only: wanted.only,
            ..SearchOptions::new(wanted.query.clone())
        };
        self.ask(options, Vec::new(), kept, Arc::new(tell), ctl)
            .await
    }
    /// Ask one source again and add what it says to an earlier answer.
    pub async fn search_again(
        &self,
        query: String,
        source: SourceId,
        before: Vec<Work>,
        kept: Vec<TitleHit>,
        tell: impl Fn(Answer) + Send + Sync + 'static,
        ctl: &Ctl,
    ) -> Result<()> {
        self.extensions().forget_answers(Some(source));
        let items = before
            .into_iter()
            .flat_map(|w| w.offers)
            .filter(|o| o.source != source)
            .map(|o| Found {
                source: o.source,
                manga: o.manga,
            })
            .collect();
        let options = SearchOptions {
            only: Some(vec![source]),
            ..SearchOptions::new(query)
        };
        self.ask(options, items, kept, Arc::new(tell), ctl).await
    }

    async fn ask(
        &self,
        options: SearchOptions,
        before: Vec<Found>,
        kept: Vec<TitleHit>,
        tell: Arc<dyn Fn(Answer) + Send + Sync>,
        ctl: &Ctl,
    ) -> Result<()> {
        let (send, mut updates) = watch::channel(GlobalUpdate::default());
        let gateway = self.gateway().clone();
        let sources: HashMap<SourceId, SourceInfo> = self
            .exec()
            .disk(ctl, move || {
                Ok(gateway.sources()?.into_iter().map(|s| (s.id, s)).collect())
            })
            .await?;
        let (sources, before, kept) = (Arc::new(sources), Arc::new(before), Arc::new(kept));
        let query = options.query.clone();
        let prefer = Arc::new(self.preferred_languages());
        let search = self.global_search().clone();
        let (handle, asker) = (self.exec().handle().clone(), ctl.clone());
        // On a thread of its own: the compiler cannot see that this future may move
        // between threads. The thread only waits.
        let asking = tokio::task::spawn_blocking(move || {
            let tell = |update: &GlobalUpdate| drop(send.send(update.clone()));
            handle
                .block_on(search.run(&options, &tell, &asker))
                .map(drop)
            // Dropping the sender ends the other half.
        });
        let arranging = async {
            while updates.changed().await.is_ok() {
                let update = updates.borrow_and_update().clone();
                let (sources, before, kept, query) =
                    (sources.clone(), before.clone(), kept.clone(), query.clone());
                let prefer = prefer.clone();
                let (db, inner) = (self.database().clone(), ctl.clone());
                let answer = self
                    .exec()
                    .disk(
                        &Ctl::new(Priority::Visible).cancel_with(ctl.cancel.clone()),
                        move || {
                            let groups = if before.is_empty() {
                                update.works
                            } else {
                                regroup(&query, &before, update.works)
                            };
                            inner.check()?;
                            let pairs = groups
                                .iter()
                                .flat_map(|g| &g.items)
                                .map(|i| (i.source, i.manga.url.as_str()));
                            let known = known(&db, pairs)?;
                            Ok(Answer {
                                works: arrange(&query, &prefer, &groups, &sources, &known, &kept),
                                sources: update.sources,
                                finished: update.finished,
                            })
                        },
                    )
                    .await;
                match answer {
                    Ok(answer) => tell(answer),
                    Err(e) if e.is_cancelled() => return,
                    Err(e) => tracing::warn!("putting a search together: {e:#}"),
                }
            }
        };
        let (result, ()) = tokio::join!(asking, arranging);
        result.or_kind(ErrorKind::Internal, "searching")?
    }
}
/// Earlier results and new ones as if they had come together.
fn regroup(query: &str, before: &[Found], new: Vec<WorkCandidate>) -> Vec<WorkCandidate> {
    let mut grouper = Grouper::default();
    for item in before
        .iter()
        .cloned()
        .chain(new.into_iter().flat_map(|w| w.items))
    {
        grouper.add(item.source, item.manga);
    }
    grouper.ranked(query)
}

/// How many sources have nothing more to say, and how many there are.
pub fn progress(sources: &[SourceStatus]) -> (usize, usize) {
    let done = sources
        .iter()
        .filter(|s| !matches!(s.state, SourceState::Waiting | SourceState::Running))
        .count();
    (done, sources.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::{MangaId, PackageName, SourceHealth};

    fn about(id: i64, language: &str) -> SourceInfo {
        SourceInfo {
            id: SourceId(id),
            package: PackageName(format!("pkg{id}")),
            name: format!("Source {id}"),
            language: language.into(),
            version: 1,
            configurable: false,
            latest: true,
            favorite: id == 3,
            enabled: true,
            order: id,
            health: SourceHealth::default(),
        }
    }
    fn item(url: &str, title: &str, author: &str) -> SourceManga {
        SourceManga {
            url: url.into(),
            title: title.into(),
            author: Some(author.to_owned()).filter(|a| !a.is_empty()),
            ..SourceManga::default()
        }
    }
    fn hit(id: i64, title: &str, author: &str) -> TitleHit {
        TitleHit {
            title: MangaSummary {
                id: MangaId(id),
                title: title.into(),
                author: Some(author.into()),
                favorite: true,
                language: Some("it".into()),
                ..MangaSummary::default()
            },
            score: 1.,
            field: MatchField::Title,
            matched: None,
        }
    }
    fn setup(
        items: Vec<(i64, SourceManga)>,
    ) -> (Vec<WorkCandidate>, HashMap<SourceId, SourceInfo>) {
        let mut sources = HashMap::new();
        for id in 1..=3 {
            sources.insert(SourceId(id), about(id, ["en", "it", "en"][id as usize - 1]));
        }
        let mut grouper = Grouper::default();
        for (source, manga) in items {
            grouper.add(SourceId(source), manga);
        }
        (grouper.ranked("vinland saga"), sources)
    }

    #[test]
    fn answers_meet_the_library() {
        let (groups, sources) = setup(vec![
            (1, item("/v", "Vinland Saga", "Makoto Yukimura")),
            (2, item("/vs", "Vinland Saga", "Makoto Yukimura")),
            (3, item("/vinland", "Vinland Saga", "Makoto Yukimura")),
            (
                1,
                item("/c", "Vinland Saga (Official Colored)", "Makoto Yukimura"),
            ),
        ]);
        let mut seen = HashMap::new();
        seen.insert(
            (SourceId(2), "/vs".to_owned()),
            Known {
                id: MangaId(9),
                revision: 0,
                favorite: false,
                chapters: 40,
            },
        );
        let kept = [
            hit(5, "Vinland Saga", "Makoto Yukimura"),
            hit(6, "Vinland, a history", "Somebody"),
        ];
        let works = arrange(
            "vinland saga",
            &["it".to_owned()],
            &groups,
            &sources,
            &seen,
            &kept,
        );
        // The coloured edition is a work of its own.
        let plain = works.iter().find(|w| w.offers.len() == 3).unwrap();
        assert!(plain.is_kept() && plain.kept.len() == 1 && plain.found_as.is_none());
        let order: Vec<i64> = plain.offers.iter().map(|o| o.source.0).collect();
        assert_eq!(
            order,
            [3, 2, 1],
            "favourite sources first, then the language of the reader"
        );
        assert_eq!(plain.languages, ["en", "it"]);
        assert_eq!((plain.sources(), plain.chapters()), (4, Some(40)));
        let color = works
            .iter()
            .find(|w| w.editions == [Edition::Color])
            .unwrap();
        assert!(!color.is_kept());
        // What only the library has is there too.
        assert!(
            works
                .iter()
                .any(|w| w.offers.is_empty() && w.kept[0].id == MangaId(6))
        );
        // The very name first, what only shares a word last.
        assert_eq!(works[0].key, plain.key);
        assert_eq!(works.last().unwrap().title, "Vinland, a history");
        let keys: HashSet<u64> = works.iter().map(|w| w.key).collect();
        assert_eq!(keys.len(), works.len());
    }
    #[test]
    fn reasons_are_told_only_when_the_title_hides_them() {
        let query = |typed: &str, title: &str, others: &[&str], author: Option<&str>| {
            found_as(
                &Query::new(typed),
                typed,
                title,
                others.iter().copied(),
                author,
            )
        };
        assert_eq!(query("vinland", "Vinland Saga", &[], None), None);
        assert_eq!(query("saga vin", "Vinland Saga", &[], None), None);
        assert_eq!(
            query(
                "shingeki",
                "Attack on Titan",
                &["Attack on Titan", "Shingeki no Kyojin"],
                None
            ),
            Some(FoundAs::Name("Shingeki no Kyojin".into()))
        );
        assert_eq!(
            query("yukimura", "Planetes", &[], Some("Makoto Yukimura")),
            Some(FoundAs::Person("Makoto Yukimura".into()))
        );
        assert_eq!(
            query("vinlnad saga", "Vinland Saga", &[], None),
            Some(FoundAs::Alike)
        );
        assert_eq!(query("cooking", "Vinland Saga", &[], None), None);
    }
    #[test]
    fn a_second_answer_joins_the_first() {
        let before = vec![Found {
            source: SourceId(1),
            manga: item("/v", "Vinland Saga", "Makoto Yukimura"),
        }];
        let mut grouper = Grouper::default();
        grouper.add(SourceId(2), item("/w", "Vinland Saga", "Makoto Yukimura"));
        let all = regroup("vinland", &before, grouper.ranked("vinland"));
        assert_eq!((all.len(), all[0].items.len()), (1, 2));
    }
}
