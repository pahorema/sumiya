//! One search over the library and every source, put together by work.
//!
//! [`GlobalSearch`](sumiya_metadata::GlobalSearch) asks and groups. Here the answers meet
//! the library: which of them are already in it, what each work was found as, and which
//! sources have it.
use super::browse::{Known, known};
use crate::App;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};
use sumiya_core::{
    Context, Ctl, ErrorKind, MangaSummary, Result, SourceId, SourceInfo, SourceManga, text,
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
struct Query(Vec<String>);
impl Query {
    fn new(typed: &str) -> Self {
        Self(text::search_forms(typed))
    }
    /// Every word typed begins a word of the name.
    fn answers(&self, name: &str) -> bool {
        self.distance_to(name) < 6
    }
    fn distance_to(&self, name: &str) -> u8 {
        let mut best = 6;
        for form in text::search_forms(name) {
            for typed in &self.0 {
                if typed == &form {
                    return 0;
                }
                if form.starts_with(typed) {
                    best = 2;
                } else if best > 4
                    && typed
                        .split(' ')
                        .all(|w| form.split(' ').any(|v| v.starts_with(w)))
                {
                    best = 4;
                }
            }
        }
        best
    }
    /// How far a work is from what was typed: the very name, one that starts with it, one
    /// that has its words, anything else. Another name counts a little less.
    fn distance(&self, w: &Work) -> u8 {
        let title = self.distance_to(&w.title);
        match &w.found_as {
            Some(FoundAs::Name(name)) if title > 0 => title.min(self.distance_to(name) + 1),
            _ => title,
        }
    }
}

fn found_as<S: AsRef<str>>(
    query: &Query,
    typed: &str,
    title: &str,
    mut others: impl Iterator<Item = S>,
    author: Option<&str>,
) -> Option<FoundAs> {
    if query.answers(title) {
        return None;
    }
    if let Some(name) = others.find(|n| n.as_ref() != title && query.answers(n.as_ref())) {
        return Some(FoundAs::Name(name.as_ref().to_owned()));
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
            let mut offers: Vec<_> = g
                .items
                .iter()
                .filter_map(|Found { source, manga }| {
                    let about = sources.get(source)?;
                    let known = known.get(&(*source, manga.url.clone())).cloned();
                    // Equal favourites and languages follow the reader's source
                    // order, never the order in which the requests happened to finish.
                    let rank = (
                        !known.as_ref().is_some_and(|k| k.favorite),
                        !about.favorite,
                        language_rank(&about.language, prefer),
                        about.order,
                        about.name.as_str(),
                        about.id,
                    );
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
            offers.sort_by_key(|(rank, _)| *rank);
            let names = g
                .items
                .iter()
                .map(|i| Cow::Borrowed(i.manga.title.as_str()))
                .chain(
                    g.items
                        .iter()
                        .filter_map(|i| i.manga.description.as_deref())
                        .flat_map(aliases_in)
                        .map(Cow::Owned),
                );
            Some(Work {
                key: key_of(first.source, &first.manga.url),
                title: g.title.clone(),
                author: g.author().map(str::to_owned),
                editions: g.editions.clone(),
                found_as: found_as(&query, typed, &g.title, names, g.author()),
                languages: Vec::new(),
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
                    languages: Vec::new(),
                }),
            },
        }
    }
    // The closest name first, wherever it comes from; among equals what the reader has.
    let mut all: Vec<Work> = alone.into_iter().chain(works).collect();
    for work in &mut all {
        work.languages = languages(
            work.offers
                .iter()
                .map(|o| o.language.as_str())
                .chain(work.kept.iter().filter_map(|m| m.language.as_deref())),
        );
    }
    all.sort_by_cached_key(|w| (query.distance(w), !w.is_kept()));
    all
}
/// How early the reader would choose a language. A source for all of them suits as well as
/// the first.
pub(super) fn language_rank(code: &str, prefer: &[String]) -> usize {
    fn base(code: &str) -> &str {
        code.split(['-', '_']).next().unwrap_or(code)
    }
    if ["", "all", "multi", "other"]
        .iter()
        .any(|tag| code.eq_ignore_ascii_case(tag))
    {
        return 0;
    }
    let code = base(code);
    prefer
        .iter()
        .position(|p| base(p).eq_ignore_ascii_case(code))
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
        self.query(move |library| library.search_kept(&typed, limit))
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
            ..SearchOptions::new(wanted.query)
        };
        self.ask(options, Vec::new(), kept, &tell, ctl).await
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
        ctl.check()?;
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
        self.ask(options, items, kept, &tell, ctl).await
    }

    async fn ask(
        &self,
        options: SearchOptions,
        before: Vec<Found>,
        kept: Vec<TitleHit>,
        tell: &(dyn Fn(Answer) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<()> {
        let (send, mut updates) = watch::channel(Arc::new(GlobalUpdate::default()));
        let gateway = self.gateway().clone();
        let sources: HashMap<SourceId, SourceInfo> = self
            .exec()
            .disk(ctl, move || {
                Ok(gateway.sources()?.into_iter().map(|s| (s.id, s)).collect())
            })
            .await?;
        let (sources, before, kept) = (Arc::new(sources), Arc::new(before), Arc::new(kept));
        let query = Arc::<str>::from(options.query.as_str());
        let prefer = Arc::new(self.preferred_languages());
        let search = self.global_search().clone();
        let handle = self.exec().handle().clone();
        let asker = ctl.clone().cancel_with(ctl.cancel.child_token());
        // Dropping a blocking JoinHandle does not stop it. A failed result assembly
        // or a dropped listener must stop the source requests too, not the caller.
        let _cancel_on_drop = asker.cancel.clone().drop_guard();
        // On a thread of its own: the compiler cannot see that this future may move
        // between threads. The thread only waits.
        let asking = tokio::task::spawn_blocking(move || {
            let tell = |update: &GlobalUpdate| drop(send.send(Arc::new(update.clone())));
            handle
                .block_on(search.run(&options, &tell, &asker))
                .map(drop)
            // Dropping the sender ends the other half.
        });
        let asking = async { asking.await.or_kind(ErrorKind::Internal, "searching")? };
        let arranging = async {
            while updates.changed().await.is_ok() {
                ctl.check()?;
                let update = updates.borrow_and_update().clone();
                let (sources, before, kept, query) =
                    (sources.clone(), before.clone(), kept.clone(), query.clone());
                let prefer = prefer.clone();
                let (db, inner) = (self.database().clone(), ctl.clone());
                let answer = self
                    .exec()
                    .disk(ctl, move || {
                        let combined;
                        let groups = if before.is_empty() {
                            &update.works
                        } else {
                            combined = regroup(&query, &before, &update.works);
                            &combined
                        };
                        inner.check()?;
                        let pairs = groups
                            .iter()
                            .flat_map(|g| &g.items)
                            .map(|i| (i.source, i.manga.url.as_str()));
                        let known = known(&db, pairs)?;
                        inner.check()?;
                        Ok(Answer {
                            works: arrange(&query, &prefer, groups, &sources, &known, &kept),
                            sources: update.sources.clone(),
                            finished: update.finished,
                        })
                    })
                    .await?;
                ctl.check()?;
                tell(answer);
            }
            ctl.check()
        };
        tokio::try_join!(asking, arranging)?;
        Ok(())
    }
}
/// Earlier results and new ones as if they had come together.
fn regroup(query: &str, before: &[Found], new: &[WorkCandidate]) -> Vec<WorkCandidate> {
    let mut grouper = Grouper::default();
    for item in before
        .iter()
        .chain(new.iter().flat_map(|w| &w.items))
        .cloned()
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
    use crate::testing::Bench;
    use sumiya_core::{MangaId, PackageName, Priority, SourceHealth, WorkId};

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
    fn source_order_beats_arrival_order_and_every_kept_edition_has_a_language() {
        let (groups, mut sources) = setup(vec![
            (2, item("/s", "Saga", "Anna")),
            (1, item("/s", "Saga", "Anna")),
        ]);
        let offers = |sources: &HashMap<SourceId, SourceInfo>| {
            let works = arrange("Saga", &[], &groups, sources, &HashMap::new(), &[]);
            works[0]
                .offers
                .iter()
                .map(|o| o.source.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(offers(&sources), [1, 2]);
        sources.get_mut(&SourceId(2)).unwrap().order = -1;
        assert_eq!(offers(&sources), [2, 1]);

        let mut kept = [hit(1, "Saga", "Anna"), hit(2, "Saga", "Anna")];
        for hit in &mut kept {
            hit.title.work = Some(WorkId(4));
        }
        kept[1].title.language = Some("EN".into());
        let works = arrange("Saga", &[], &[], &sources, &HashMap::new(), &kept);
        assert_eq!(works.len(), 1);
        assert_eq!(works[0].languages, ["en", "it"]);
    }

    #[test]
    fn a_failed_result_lookup_is_not_a_successful_search() {
        let b = Bench::new(1);
        // A damaged chapter count must not turn a retry into an empty success.
        b.app
            .database()
            .write(|tx| {
                tx.execute("UPDATE manga_stat SET total=-1", [])?;
                Ok(())
            })
            .unwrap();
        let before = vec![Found {
            source: SourceId(7),
            manga: item("/0", "Title 0", "Author 0"),
        }];
        let options = SearchOptions {
            only: Some(vec![]),
            ..SearchOptions::new("Title 0")
        };
        let ctl = Ctl::new(Priority::Visible);
        let result = b.run(b.app.ask(options, before, Vec::new(), &|_| {}, &ctl));
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Database);
        assert!(!ctl.cancel.is_cancelled());
    }

    #[test]
    fn stopping_from_an_answer_never_delivers_a_later_one() {
        let b = Bench::new(0);
        let ctl = Ctl::new(Priority::Visible);
        let cancel = ctl.cancel.clone();
        let wanted = Wanted {
            query: "Title".into(),
            only: Some(vec![]),
            ..Wanted::default()
        };
        let result = b.run(b.app.search_online(
            wanted,
            vec![],
            move |_| {
                assert!(!cancel.is_cancelled());
                cancel.cancel();
            },
            &ctl,
        ));
        assert!(result.unwrap_err().is_cancelled());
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
        let all = regroup("vinland", &before, &grouper.ranked("vinland"));
        assert_eq!((all.len(), all[0].items.len()), (1, 2));
    }
}
