//! What to read next, from the sources the reader chose and from the public catalogue.
use super::browse::{Known, known};
use crate::App;
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use sumiya_core::{
    Ctl, Error, ErrorKind, Feed, Field, FieldControl, FieldValue, MangaId, MangaSummary, Priority,
    Result, SourceId, SourceInfo, SourceManga, text::title_key,
};
use sumiya_metadata::{Asked, Brief, Found, WorkCandidate, group};

/// Sources that feed the page until the reader chooses them.
const USUAL: usize = 4;
/// Titles taken from one source for a mixed row.
const EACH: usize = 24;
const AT_ONCE: usize = 4;

/// What feeds the page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscoverChoice {
    /// `None` leaves the choice to [`usual`].
    pub sources: Option<Vec<SourceId>>,
}
const CHOICE: &str = "discover/choice";

/// One work of a row that mixes several sources.
#[derive(Clone, Debug, PartialEq)]
pub struct Mixed {
    pub title: MangaSummary,
    /// Names of the sources that listed it.
    pub sources: Vec<String>,
    /// A title of the library is this work.
    pub kept: bool,
}
/// A row of a page, with the sources that could not answer.
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub titles: Vec<Mixed>,
    pub failed: Vec<(SourceInfo, Error)>,
}
/// What readers of a title also like.
#[derive(Clone, Debug, PartialEq)]
pub struct Related {
    pub because: MangaSummary,
    pub entries: Vec<Brief>,
}

/// The sources to start from: favourites, else those in the languages of the reader.
fn usual(sources: &[SourceInfo], languages: &[String]) -> Vec<SourceId> {
    let speaks = |s: &&SourceInfo| {
        languages.is_empty()
            || languages
                .iter()
                .any(|l| s.language.split(['-', '_']).next() == l.split('-').next())
    };
    let favourites: Vec<SourceId> = sources
        .iter()
        .filter(|s| s.favorite)
        .map(|s| s.id)
        .collect();
    if !favourites.is_empty() {
        return favourites.into_iter().take(USUAL).collect();
    }
    // One for each extension: ten languages of one site would be ten times the same row.
    let mut seen = HashSet::new();
    let own: Vec<SourceId> = sources
        .iter()
        .filter(speaks)
        .filter(|s| seen.insert(&s.package))
        .map(|s| s.id)
        .take(USUAL)
        .collect();
    if own.is_empty() {
        seen.clear();
        return sources
            .iter()
            .filter(|s| seen.insert(&s.package))
            .map(|s| s.id)
            .take(USUAL)
            .collect();
    }
    own
}

/// The name of an option without the group it is in.
fn bare(title: &str) -> &str {
    title
        .split_once(" / ")
        .map_or(title, |(_, name)| name)
        .trim()
}
fn head(title: &str) -> &str {
    title.split_once(" / ").map_or("", |(head, _)| head)
}
/// Whether a group of options is about genres, in the languages sources are written in.
fn about_genres(name: &str) -> bool {
    let name = title_key(name);
    [
        "genre", "genere", "generi", "genero", "tag", "categor", "tema", "theme",
    ]
    .iter()
    .any(|w| name.contains(w))
}
/// The genres the filters of a source can ask for.
pub fn genres_in(fields: &[Field]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for field in fields {
        match &field.control {
            FieldControl::Tri { .. } | FieldControl::Toggle { .. }
                if about_genres(head(&field.title)) =>
            {
                out.push(bare(&field.title).to_owned());
            }
            // The first choice is usually "any".
            FieldControl::Select { choices, .. } if about_genres(&field.title) => {
                out.extend(choices.iter().skip(1).cloned());
            }
            _ => {}
        }
    }
    out.retain(|g| !g.trim().is_empty());
    let mut seen = HashSet::new();
    out.retain(|g| seen.insert(title_key(g)));
    out
}
/// The filter that asks a source for a genre.
fn genre_filter(fields: &[Field], genre: &str) -> Option<(String, FieldValue)> {
    let wanted = title_key(genre);
    fields.iter().find_map(|field| {
        let value = match &field.control {
            FieldControl::Tri { .. }
                if about_genres(head(&field.title)) && title_key(bare(&field.title)) == wanted =>
            {
                FieldValue::Select(1)
            }
            FieldControl::Toggle { .. }
                if about_genres(head(&field.title)) && title_key(bare(&field.title)) == wanted =>
            {
                FieldValue::Toggle(true)
            }
            FieldControl::Select { choices, .. } if about_genres(&field.title) => {
                FieldValue::Select(choices.iter().position(|c| title_key(c) == wanted)? as i64)
            }
            _ => return None,
        };
        Some((field.key.clone(), value))
    })
}
fn author_filter(fields: &[Field], name: &str) -> Option<(String, FieldValue)> {
    let field = fields.iter().find(|f| {
        matches!(f.control, FieldControl::Text { .. })
            && matches!(
                title_key(bare(&f.title)).as_str(),
                "author" | "authors" | "autore" | "autor" | "auteur" | "author name"
            )
    })?;
    Some((field.key.clone(), FieldValue::Text(name.to_owned())))
}
fn is_by(m: &SourceManga, name: &str) -> bool {
    let wanted = title_key(name);
    [&m.author, &m.artist]
        .into_iter()
        .flatten()
        .any(|a| title_key(a).contains(&wanted))
}

/// Take one from each list in turn, so that no source fills the row alone.
fn interleave(lists: Vec<(SourceId, Vec<SourceManga>)>) -> Vec<(SourceId, SourceManga)> {
    let mut lists: Vec<_> = lists
        .into_iter()
        .map(|(id, l)| (id, l.into_iter().take(EACH)))
        .collect();
    let mut out = Vec::new();
    loop {
        let before = out.len();
        for (id, list) in &mut lists {
            out.extend(list.next().map(|m| (*id, m)));
        }
        if out.len() == before {
            return out;
        }
    }
}

impl App {
    pub async fn discover_choice(&self) -> Result<DiscoverChoice> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                Ok(db.get(CHOICE).ok().flatten().unwrap_or_default())
            })
            .await
    }
    pub async fn save_discover_choice(&self, choice: DiscoverChoice) -> Result<()> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                db.set(CHOICE, &choice)
            })
            .await
    }
    /// The languages to read in, the likeliest first: those of the settings, else the one of
    /// the interface and English.
    pub fn preferred_languages(&self) -> Vec<String> {
        let own = self.settings().network.languages.clone();
        if own.is_empty() {
            vec![sumiya_i18n::current().tag().to_owned(), "en".to_owned()]
        } else {
            own
        }
    }
    /// The sources that feed the page, among those installed.
    pub fn discover_sources(
        &self,
        choice: &DiscoverChoice,
        installed: &[SourceInfo],
    ) -> Vec<SourceInfo> {
        let wanted = match &choice.sources {
            Some(list) => list.clone(),
            None => usual(installed, &self.preferred_languages()),
        };
        wanted
            .iter()
            .filter_map(|id| installed.iter().find(|s| s.id == *id).cloned())
            .collect()
    }

    /// The same list of several sources in one row, each work once.
    pub async fn mixed(&self, sources: Vec<SourceInfo>, feed: Feed, ctl: &Ctl) -> Row {
        let jobs = sources.into_iter().map(|s| (s, feed.clone())).collect();
        self.mix(jobs, None, ctl).await
    }
    /// A genre in every source that has a filter for it.
    pub async fn mixed_genre(&self, sources: Vec<SourceInfo>, genre: String, ctl: &Ctl) -> Row {
        let mut jobs = Vec::new();
        let mut failed = Vec::new();
        for source in sources {
            match self.gateway().filters(source.id, ctl).await {
                Ok(fields) => {
                    if let Some(filter) = genre_filter(&fields, &genre) {
                        jobs.push((
                            source,
                            Feed::Search {
                                query: String::new(),
                                filters: vec![filter],
                            },
                        ));
                    }
                }
                Err(e) if e.is_cancelled() => return Row::default(),
                Err(e) => failed.push((source, e)),
            }
        }
        let mut row = self.mix(jobs, None, ctl).await;
        row.failed.extend(failed);
        row
    }
    /// Works of one author: with the filter of the source if it has one, else by
    /// searching for the name and keeping what is really theirs.
    pub async fn mixed_author(&self, sources: Vec<SourceInfo>, name: String, ctl: &Ctl) -> Row {
        let mut jobs = Vec::new();
        for source in sources {
            let fields = self
                .gateway()
                .filters(source.id, ctl)
                .await
                .unwrap_or_default();
            let feed = match author_filter(&fields, &name) {
                Some(filter) => Feed::Search {
                    query: String::new(),
                    filters: vec![filter],
                },
                None => Feed::Search {
                    query: name.clone(),
                    filters: Vec::new(),
                },
            };
            jobs.push((source, feed));
        }
        self.mix(jobs, Some(name), ctl).await
    }
    /// The genres the filters of these sources offer, those most of them have first.
    pub async fn genres_of(&self, sources: Vec<SourceInfo>, ctl: &Ctl) -> Vec<String> {
        let mut found: Vec<(String, u32)> = Vec::new();
        for source in sources {
            for genre in genres_in(
                &self
                    .gateway()
                    .filters(source.id, ctl)
                    .await
                    .unwrap_or_default(),
            ) {
                let key = title_key(&genre);
                match found.iter_mut().find(|(g, _)| title_key(g) == key) {
                    Some((_, n)) => *n += 1,
                    None => found.push((genre, 1)),
                }
            }
        }
        found.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| title_key(&a.0).cmp(&title_key(&b.0)))
        });
        found.into_iter().map(|(g, _)| g).collect()
    }

    async fn mix(&self, jobs: Vec<(SourceInfo, Feed)>, only_by: Option<String>, ctl: &Ctl) -> Row {
        let answers: Vec<(SourceInfo, Result<Vec<SourceManga>>)> = stream::iter(jobs)
            .map(|(source, feed)| async move {
                let result = self.gateway().list(source.id, &feed, 1, ctl).await;
                (source, result.map(|page| page.items))
            })
            // In the order of the reader, whoever answers first.
            .buffered(AT_ONCE)
            .collect()
            .await;
        let mut row = Row::default();
        let mut lists = Vec::new();
        let mut about = HashMap::new();
        for (source, result) in answers {
            match result {
                Ok(mut items) => {
                    if let Some(name) = &only_by {
                        items.retain(|m| {
                            is_by(m, name)
                                || m.author.is_none() && m.artist.is_none() && lists.is_empty()
                        });
                    }
                    lists.push((source.id, items));
                    about.insert(source.id, source);
                }
                Err(e) if e.is_cancelled() => return Row::default(),
                Err(e) => row.failed.push((source, e)),
            }
        }
        match self.settle(lists, about, ctl).await {
            Ok(titles) => row.titles = titles,
            Err(e) => tracing::warn!("a row of discoveries: {e:#}"),
        }
        row
    }
    /// Group what sources listed by work and give one title of each an identity.
    async fn settle(
        &self,
        lists: Vec<(SourceId, Vec<SourceManga>)>,
        about: HashMap<SourceId, SourceInfo>,
        ctl: &Ctl,
    ) -> Result<Vec<Mixed>> {
        let db = self.database().clone();
        let names: HashMap<SourceId, String> =
            about.iter().map(|(id, s)| (*id, s.name.clone())).collect();
        let (works, met) = self
            .exec()
            .disk(ctl, move || {
                let works = group(interleave(lists));
                let met = known(
                    &db,
                    works
                        .iter()
                        .flat_map(|w| &w.items)
                        .map(|i| (i.source, i.manga.url.as_str())),
                )?;
                Ok((works, met))
            })
            .await?;
        let faces: Vec<(SourceId, SourceManga)> =
            works.iter().filter_map(|w| face(w, &met)).collect();
        let mut found: HashMap<(SourceId, String), MangaSummary> = self
            .identify(faces.clone())
            .await?
            .into_iter()
            .map(|(source, url, m)| ((source, url), m))
            .collect();
        let library = self
            .query_with(ctl, |library| library.summaries(&Default::default()))
            .await?;
        let own: HashSet<String> = library.iter().map(|m| title_key(&m.title)).collect();
        Ok(works
            .iter()
            .zip(faces)
            .filter_map(|(work, (source, manga))| {
                let title = found.remove(&(source, manga.url))?;
                let mut sources: Vec<String> = Vec::new();
                for item in &work.items {
                    if let Some(name) = names.get(&item.source).filter(|n| !sources.contains(n)) {
                        sources.push(name.clone());
                    }
                }
                let kept = title.favorite
                    || own.contains(&title_key(&title.title))
                    || work.items.iter().any(|i| {
                        met.get(&(i.source, i.manga.url.clone()))
                            .is_some_and(|k| k.favorite)
                    });
                Some(Mixed {
                    title,
                    sources,
                    kept,
                })
            })
            .collect())
    }

    /// The titles read most that the public catalogue knows, with what their readers
    /// recommend. Titles of the library are left out.
    pub async fn related(&self, asked: Asked, limit: usize, ctl: &Ctl) -> Result<Vec<Related>> {
        let (reading, names) = self
            .query_with(ctl, move |library| {
                let recent = library.continue_reading(limit * 3)?;
                let mut titles: Vec<MangaSummary> = Vec::new();
                for (m, _) in recent {
                    // Editions of one work would bring the same row twice.
                    if titles.iter().all(|t| t.work.is_none() || t.work != m.work) {
                        titles.push(m);
                    }
                }
                let all = library.summaries(&Default::default())?;
                let names: HashSet<String> = all.iter().map(|m| title_key(&m.title)).collect();
                Ok((titles, names))
            })
            .await?;
        let mut out = Vec::new();
        for title in reading {
            if out.len() >= limit {
                break;
            }
            let Some(entry) = self.entry_of(title.id, asked, ctl).await? else {
                continue;
            };
            let entry = self.catalogue().entry(entry, asked, ctl).await?;
            let entries: Vec<Brief> = entry
                .recommendations
                .into_iter()
                .filter(|b| {
                    !b.adult
                        && ![&b.titles.english, &b.titles.romaji]
                            .into_iter()
                            .flatten()
                            .any(|t| names.contains(&title_key(t)))
                })
                .collect();
            if !entries.is_empty() {
                out.push(Related {
                    because: title,
                    entries,
                });
            }
        }
        Ok(out)
    }
    /// The entry of the catalogue a title is linked to, or the one it is without doubt.
    async fn entry_of(&self, id: MangaId, asked: Asked, ctl: &Ctl) -> Result<Option<i64>> {
        if let (Some(entry), _) = self
            .query_with(ctl, move |library| library.work_links(id))
            .await?
        {
            return Ok(Some(entry));
        }
        let offers = match self.enricher().propose(id, asked, ctl).await {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        Ok(offers
            .into_iter()
            .find(|o| o.fit.is_same())
            .map(|o| o.entry.brief.id))
    }
}
/// The member of a work that stands for it: one the reader already has, else one with a
/// cover, else the first.
fn face(
    work: &WorkCandidate,
    met: &HashMap<(SourceId, String), Known>,
) -> Option<(SourceId, SourceManga)> {
    let kept = |i: &&Found| {
        met.get(&(i.source, i.manga.url.clone()))
            .is_some_and(|k| k.favorite)
    };
    let one = work
        .items
        .iter()
        .find(kept)
        .or_else(|| work.items.iter().find(|i| i.manga.cover.is_some()))
        .or_else(|| work.items.first())?;
    Some((one.source, one.manga.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::{PackageName, SourceHealth};

    fn field(key: &str, title: &str, control: FieldControl) -> Field {
        Field {
            key: key.into(),
            title: title.into(),
            summary: None,
            control,
        }
    }
    fn source(id: i64, package: &str, language: &str, favorite: bool) -> SourceInfo {
        SourceInfo {
            id: SourceId(id),
            package: PackageName(package.into()),
            name: format!("Source {id}"),
            language: language.into(),
            version: 1,
            configurable: false,
            latest: true,
            favorite,
            enabled: true,
            order: id,
            health: SourceHealth::default(),
        }
    }

    #[test]
    fn genres_are_read_from_any_kind_of_filter() {
        let tri = FieldControl::Tri { value: 0 };
        let fields = [
            field(
                "0",
                "Order",
                FieldControl::Select {
                    value: 0,
                    choices: vec!["A".into(), "B".into()],
                },
            ),
            field("1.0", "Genres / Action", tri.clone()),
            field("1.1", "Genres / Slice of Life", tri),
            field("2.0", "Tag / Ninja", FieldControl::Toggle { value: false }),
            field(
                "3.0",
                "Status / Ongoing",
                FieldControl::Toggle { value: false },
            ),
            field(
                "4",
                "Genere",
                FieldControl::Select {
                    value: 0,
                    choices: vec!["Tutti".into(), "Azione".into(), "Drammatico".into()],
                },
            ),
        ];
        assert_eq!(
            genres_in(&fields),
            ["Action", "Slice of Life", "Ninja", "Azione", "Drammatico"]
        );
        assert_eq!(
            genre_filter(&fields, "slice of life"),
            Some(("1.1".into(), FieldValue::Select(1)))
        );
        assert_eq!(
            genre_filter(&fields, "NINJA"),
            Some(("2.0".into(), FieldValue::Toggle(true)))
        );
        assert_eq!(
            genre_filter(&fields, "drammatico"),
            Some(("4".into(), FieldValue::Select(2)))
        );
        assert_eq!(genre_filter(&fields, "Ongoing"), None);
        let text = FieldControl::Text {
            value: String::new(),
            secret: false,
            saved: false,
        };
        assert_eq!(
            author_filter(&[field("9", "Author", text)], "Anna"),
            Some(("9".into(), FieldValue::Text("Anna".into())))
        );
        assert_eq!(author_filter(&fields, "Anna"), None);
    }
    #[test]
    fn no_source_fills_a_row_alone() {
        let item = |url: &str| SourceManga {
            url: url.into(),
            title: url.into(),
            ..SourceManga::default()
        };
        let mixed = interleave(vec![
            (
                SourceId(1),
                (0..40).map(|n| item(&format!("a{n}"))).collect(),
            ),
            (SourceId(2), vec![item("b0"), item("b1")]),
        ]);
        let first: Vec<&str> = mixed.iter().take(5).map(|(_, m)| m.url.as_str()).collect();
        assert_eq!(first, ["a0", "b0", "a1", "b1", "a2"]);
        assert_eq!(mixed.len(), EACH + 2);
    }
    #[test]
    fn the_page_starts_from_what_the_reader_prefers() {
        let all = [
            source(1, "a", "en", false),
            source(2, "a", "it", false),
            source(3, "b", "ja", false),
            source(4, "c", "en", false),
        ];
        let ids = |languages: &[&str], list: &[SourceInfo]| {
            let languages: Vec<String> = languages.iter().map(|l| (*l).to_owned()).collect();
            usual(list, &languages)
                .into_iter()
                .map(|s| s.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&["it", "en"], &all), [1, 4]);
        assert_eq!(
            ids(&["ko"], &all),
            [1, 3, 4],
            "something is better than nothing"
        );
        let mut liked = all.to_vec();
        liked[2].favorite = true;
        assert_eq!(ids(&["it"], &liked), [3]);
    }
}
