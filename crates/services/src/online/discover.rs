//! What to read next, from the sources the reader chose and from the public catalogue.
use super::{
    browse::{kept_names, known},
    search::language_rank,
};
use crate::App;
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use sumiya_core::{
    Ctl, Error, ErrorKind, Feed, Field, FieldControl, FieldValue, MangaId, MangaSummary, Priority,
    Result, SourceId, SourceInfo, SourceManga, text::title_key,
};
use sumiya_metadata::{Asked, Brief, group};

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
        languages.is_empty() || language_rank(&s.language, languages) < languages.len()
    };
    let favourites: Vec<SourceId> = sources
        .iter()
        .filter(|s| s.favorite)
        .map(|s| s.id)
        .take(USUAL)
        .collect();
    if !favourites.is_empty() {
        return favourites;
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
            // The first choice is usually "any", unless nothing is selected.
            FieldControl::Select { choices, value } if about_genres(&field.title) => {
                out.extend(choices.iter().skip(usize::from(*value >= 0)).cloned());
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
/// A dedicated author filter can return a terse listing without credits. A plain
/// title search for the same name is not evidence that the author wrote it.
fn is_by(m: &SourceManga, wanted: &str, filtered: bool) -> bool {
    let mut credits = [&m.author, &m.artist]
        .into_iter()
        .flatten()
        .filter(|a| !a.trim().is_empty())
        .peekable();
    if credits.peek().is_none() {
        return filtered;
    }
    credits.any(|a| title_key(a).contains(wanted))
}

#[derive(Clone, Copy)]
enum Request<'a> {
    List(&'a Feed),
    Genre(&'a str),
    Author(&'a str),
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
        let usual_ids;
        let wanted = match &choice.sources {
            Some(list) => list,
            None => {
                usual_ids = usual(installed, &self.preferred_languages());
                &usual_ids
            }
        };
        let mut available: HashMap<_, _> = installed.iter().map(|s| (s.id, s)).collect();
        wanted
            .iter()
            .filter_map(|id| available.remove(id).cloned())
            .collect()
    }

    /// The same list of several sources in one row, each work once.
    pub async fn mixed(&self, sources: Vec<SourceInfo>, feed: Feed, ctl: &Ctl) -> Result<Row> {
        self.mix(sources, Request::List(&feed), ctl).await
    }
    /// A genre in every source that has a filter for it.
    pub async fn mixed_genre(
        &self,
        sources: Vec<SourceInfo>,
        genre: String,
        ctl: &Ctl,
    ) -> Result<Row> {
        self.mix(sources, Request::Genre(&genre), ctl).await
    }
    /// Works of one author: with the filter of the source if it has one, else by
    /// searching for the name and keeping what is really theirs.
    pub async fn mixed_author(
        &self,
        sources: Vec<SourceInfo>,
        name: String,
        ctl: &Ctl,
    ) -> Result<Row> {
        self.mix(sources, Request::Author(&name), ctl).await
    }
    /// The genres the filters of these sources offer, those most of them have first.
    pub async fn genres_of(&self, sources: Vec<SourceInfo>, ctl: &Ctl) -> Vec<String> {
        let mut found = HashMap::new();
        let mut answers = stream::iter(sources)
            .map(|source| async move {
                ctl.check()?;
                self.gateway().filters(source.id, ctl).await
            })
            .buffered(AT_ONCE);
        while let Some(answer) = answers.next().await {
            if ctl.cancel.is_cancelled() {
                return Vec::new();
            }
            let Ok(fields) = answer else { continue };
            for genre in genres_in(&fields) {
                found.entry(title_key(&genre)).or_insert((genre, 0usize)).1 += 1;
            }
        }
        let mut found: Vec<_> = found.into_iter().collect();
        found.sort_unstable_by(|(a, (_, n)), (b, (_, m))| m.cmp(n).then_with(|| a.cmp(b)));
        found.into_iter().map(|(_, (genre, _))| genre).collect()
    }

    async fn list_for(
        &self,
        source: SourceId,
        request: Request<'_>,
        ctl: &Ctl,
    ) -> Result<Vec<SourceManga>> {
        ctl.check()?;
        let gateway = self.gateway();
        let mut author = None;
        let search;
        let feed = match request {
            Request::List(feed) => feed,
            Request::Genre(genre) => {
                let fields = gateway.filters(source, ctl).await?;
                let Some(filter) = genre_filter(&fields, genre) else {
                    return Ok(Vec::new());
                };
                search = Feed::Search {
                    query: String::new(),
                    filters: vec![filter],
                };
                &search
            }
            Request::Author(name) => {
                let filter = match gateway.filters(source, ctl).await {
                    Ok(fields) => author_filter(&fields, name),
                    Err(e) if e.kind() == ErrorKind::Unsupported => None,
                    Err(e) => return Err(e),
                };
                author = Some((title_key(name), filter.is_some()));
                search = Feed::Search {
                    query: if filter.is_some() {
                        String::new()
                    } else {
                        name.to_owned()
                    },
                    filters: filter.into_iter().collect(),
                };
                &search
            }
        };
        ctl.check()?;
        let items = gateway.list(source, feed, 1, ctl).await?.items;
        Ok(items
            .into_iter()
            .filter(|m| {
                author
                    .as_ref()
                    .is_none_or(|(name, filtered)| is_by(m, name, *filtered))
            })
            .take(EACH)
            .collect())
    }

    async fn mix(&self, sources: Vec<SourceInfo>, request: Request<'_>, ctl: &Ctl) -> Result<Row> {
        ctl.check()?;
        // Filter discovery and listing share one bound. Keep the order the reader
        // chose, including when a source fails before it can list anything.
        let mut answers = stream::iter(sources)
            .map(|source| async move {
                let result = self.list_for(source.id, request, ctl).await;
                (source, result)
            })
            .buffered(AT_ONCE);
        let mut row = Row::default();
        let mut lists = Vec::new();
        let mut names = HashMap::new();
        while let Some((source, result)) = answers.next().await {
            ctl.check()?;
            match result {
                Ok(items) if !items.is_empty() => {
                    lists.push((source.id, items));
                    names.insert(source.id, source.name);
                }
                Ok(_) => {}
                // The caller's cancellation was checked above. A source may have
                // stopped independently; keep the other sources' answers.
                Err(e) if e.is_cancelled() => {}
                Err(e) => row.failed.push((source, e)),
            }
        }
        if !lists.is_empty() {
            row.titles = self.settle(lists, names, ctl).await?;
        }
        Ok(row)
    }
    /// Group what sources listed by work and give one title of each an identity.
    async fn settle(
        &self,
        lists: Vec<(SourceId, Vec<SourceManga>)>,
        names: HashMap<SourceId, String>,
        ctl: &Ctl,
    ) -> Result<Vec<Mixed>> {
        let db = self.database().clone();
        let (faces, captions): (Vec<_>, Vec<_>) = self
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
                Ok(works
                    .into_iter()
                    .filter_map(|work| {
                        let mut sources = Vec::new();
                        for item in &work.items {
                            if let Some(name) = names.get(&item.source)
                                && !sources.contains(name)
                            {
                                sources.push(name.clone());
                            }
                        }
                        // Prefer a title already kept, then one with a cover, then the first.
                        let one = work.items.into_iter().min_by_key(|i| {
                            if met
                                .get(&(i.source, i.manga.url.clone()))
                                .is_some_and(|k| k.favorite)
                            {
                                0
                            } else if i.manga.cover.is_some() {
                                1
                            } else {
                                2
                            }
                        })?;
                        Some(((one.source, one.manga), sources))
                    })
                    .unzip())
            })
            .await?;
        let titles = self.identify_with(faces, ctl).await?;
        let db = self.database().clone();
        let own = self.exec().disk(ctl, move || kept_names(&db)).await?;
        Ok(titles
            .into_iter()
            .zip(captions)
            .filter_map(|(found, sources)| {
                let (_, _, title) = found?;
                let kept = title.favorite || own.contains(&title_key(&title.title));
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
                Ok((titles, kept_names(library.database())?))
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
            let entry = match self.catalogue().entry(entry, asked, ctl).await {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                other => other?,
            };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;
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
        let unselected = [field(
            "5",
            "Genre",
            FieldControl::Select {
                value: -1,
                choices: vec!["Adventure".into(), "Action".into()],
            },
        )];
        assert_eq!(genres_in(&unselected), ["Adventure", "Action"]);
        assert_eq!(
            genre_filter(&unselected, "Adventure"),
            Some(("5".into(), FieldValue::Select(0)))
        );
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
    fn an_author_filter_not_the_source_position_explains_missing_credits() {
        let mut item = SourceManga {
            title: "Anna".into(),
            ..SourceManga::default()
        };
        assert!(!is_by(&item, "anna", false));
        assert!(is_by(&item, "anna", true));
        item.author = Some("Other".into());
        assert!(!is_by(&item, "anna", true));
        item.artist = Some("Anna Smith".into());
        assert!(is_by(&item, "anna", false));
    }

    #[test]
    fn disappearing_sources_do_not_shift_discovery_captions() {
        let b = Bench::new(1);
        let item = |url: &str, title: &str| SourceManga {
            url: url.into(),
            title: title.into(),
            ..SourceManga::default()
        };
        let titles = b
            .run(b.app.settle(
                vec![
                    (SourceId(8), vec![item("/lost", "Gone")]),
                    (
                        SourceId(7),
                        vec![item("/0", "Title 0"), item("/new", "New")],
                    ),
                ],
                HashMap::from([
                    (SourceId(8), "Removed".into()),
                    (SourceId(7), "Here".into()),
                ]),
                &Ctl::new(Priority::Visible),
            ))
            .unwrap();
        assert_eq!(titles.len(), 2);
        assert_eq!(titles[0].title.id, b.titles[0]);
        assert_eq!(titles[0].sources, ["Here"]);
        assert!(titles[0].kept);
        assert_eq!(titles[1].title.title, "New");
        assert!(!titles[1].kept);
    }

    #[test]
    fn cancelled_discovery_is_not_an_empty_success() {
        let b = Bench::new(0);
        let ctl = Ctl::new(Priority::Visible);
        ctl.cancel.cancel();
        let sources = vec![source(7, "pkg", "en", false)];
        let err = b
            .run(b.app.mixed_author(sources, "Anna".into(), &ctl))
            .unwrap_err();
        assert!(err.is_cancelled());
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
            ids(
                &["pt_BR"],
                &[
                    source(1, "a", "de", false),
                    source(2, "a", "PT-br", false),
                    source(3, "b", "multi", false),
                ]
            ),
            [2, 3]
        );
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
