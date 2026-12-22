//! Titles as sources list them, with the identity the library gives them.
use crate::{App, Change, Undo};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use sumiya_core::{
    Ctl, Error, Feed, Field, FieldControl, FieldValue, LibraryQuery, MangaDetails, MangaId,
    MangaSummary, PackageName, Priority, Result, SourceGateway, SourceId, SourceInfo, SourceManga,
    Timestamp, text,
};
use sumiya_database::{Database, OptionalExtension};
use sumiya_extensions::{CatalogQuery, Installed, WebTexts};

/// A title of a source is asked for again only after this long.
const FRESH: i64 = 600;

/// What the database already has of a title a source lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    pub id: MangaId,
    pub revision: i64,
    pub favorite: bool,
    pub chapters: u32,
}
/// Which of these titles the database has met before.
pub(super) fn known<'a>(
    db: &Database,
    titles: impl Iterator<Item = (SourceId, &'a str)>,
) -> Result<HashMap<(SourceId, String), Known>> {
    let pairs: Vec<(i64, &str)> = titles.map(|(source, url)| (source.0, url)).collect();
    if pairs.is_empty() {
        return Ok(HashMap::new());
    }
    let pairs = serde_json::to_string(&pairs)?;
    db.read(|db| {
        // `CROSS JOIN` keeps the order: one look into the index of titles for each pair.
        let mut stmt = db.prepare_cached(
            "SELECT m.source,m.url,m.id,m.cover_revision,m.favorite,t.total
             FROM json_each(?) j CROSS JOIN source s ON s.id=j.value->>0
             CROSS JOIN manga m ON m.package=s.package AND m.source=s.id AND m.url=j.value->>1
             JOIN manga_stat t ON t.manga=m.id",
        )?;
        let rows = stmt.query_map([pairs], |r| {
            let known = Known {
                id: MangaId(r.get(2)?),
                revision: r.get(3)?,
                favorite: r.get(4)?,
                chapters: r.get(5)?,
            };
            Ok(((SourceId(r.get(0)?), r.get(1)?), known))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    })
}

/// One page of what a source lists.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub titles: Vec<MangaSummary>,
    /// The source has further pages.
    pub more: bool,
    /// Those the library already has, from this source or from another.
    pub kept: HashSet<MangaId>,
}
/// A title looked at without opening its page.
#[derive(Clone, Debug, PartialEq)]
pub struct Peek {
    pub details: MangaDetails,
    /// Why the source could not be asked; the rest is what was known before.
    pub trouble: Option<Error>,
}

/// Filters of a source kept under a name. Extensions name their controls by position,
/// which changes between versions, so the title is kept too.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FilterSet {
    pub name: String,
    #[serde(default)]
    pub query: String,
    pub values: Vec<(String, String, FieldValue)>,
}
impl FilterSet {
    pub fn new(
        name: String,
        query: String,
        fields: &[Field],
        values: &[(String, FieldValue)],
    ) -> Self {
        let titled = |(key, value): &(String, FieldValue)| {
            let field = fields.iter().find(|f| f.key == *key)?;
            Some((key.clone(), field.title.clone(), value.clone()))
        };
        Self {
            name,
            query,
            values: values.iter().filter_map(titled).collect(),
        }
    }
    /// The values for the controls as they are now, and how many no longer have one.
    pub fn apply(&self, fields: &[Field]) -> (Vec<(String, FieldValue)>, usize) {
        let mut out = Vec::new();
        let mut lost = 0;
        for (key, title, value) in &self.values {
            let named = |f: &&Field| f.title == *title && takes(&f.control, value);
            let found = fields
                .iter()
                .find(|f| f.key == *key && named(f))
                .or_else(|| fields.iter().find(named));
            match found {
                Some(field) => out.push((field.key.clone(), value.clone())),
                None => lost += 1,
            }
        }
        (out, lost)
    }
}
/// Whether a control can have this value.
pub fn takes(control: &FieldControl, value: &FieldValue) -> bool {
    match (control, value) {
        (FieldControl::Text { .. }, FieldValue::Text(_))
        | (FieldControl::Toggle { .. }, FieldValue::Toggle(_)) => true,
        (FieldControl::Tri { .. }, FieldValue::Select(n)) => (0..=2).contains(n),
        (FieldControl::Select { choices, .. }, FieldValue::Select(n)) => {
            usize::try_from(*n).is_ok_and(|n| n < choices.len())
        }
        _ => false,
    }
}

/// How the reader likes the list of sources.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourcesView {
    /// Only sources in these languages; empty shows all.
    pub languages: Vec<String>,
    /// The source opened last, for extensions that have several.
    pub picked: HashMap<PackageName, SourceId>,
    /// The same for what repositories offer.
    pub offered_languages: Vec<String>,
    pub hide_adult: bool,
}
impl Default for SourcesView {
    fn default() -> Self {
        Self {
            languages: Vec::new(),
            picked: HashMap::new(),
            offered_languages: Vec::new(),
            // Plain to see on the page, and one press away.
            hide_adult: true,
        }
    }
}
const VIEW: &str = "sources/view";
fn sets_key(source: SourceId) -> String {
    format!("source/{source}/filters")
}

/// An installed extension with what its repository says of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Extension {
    pub installed: Installed,
    pub icon: Option<String>,
    /// The interface it was made for, and whether the host implements it.
    pub library: String,
    pub supported: bool,
    /// Still among those the repository offers.
    pub offered: bool,
}
/// How far a profile is from having something to read online.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Footing {
    pub repositories: usize,
    pub extensions: usize,
    /// Sources that are turned on.
    pub sources: usize,
}

impl App {
    /// Installed extensions by name, those turned off included.
    pub async fn installed_extensions(&self) -> Result<Vec<Extension>> {
        let extensions = self.extensions().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                let offers: HashMap<_, _> = extensions
                    .available(&CatalogQuery::default())?
                    .into_iter()
                    .map(|a| ((a.repo, a.package.clone()), a))
                    .collect();
                Ok(extensions
                    .installed()?
                    .into_iter()
                    .map(|installed| {
                        let offer = offers.get(&(installed.repo, installed.package.clone()));
                        Extension {
                            icon: offer.and_then(|o| o.icon.clone()),
                            library: offer.map(|o| o.library.clone()).unwrap_or_default(),
                            supported: offer.is_none_or(|o| o.supported),
                            offered: offer.is_some(),
                            installed,
                        }
                    })
                    .collect())
            })
            .await
    }
    pub async fn footing(&self) -> Result<Footing> {
        let extensions = self.extensions().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                let repositories = extensions.repositories()?.len();
                let count = extensions.installed()?.len();
                Ok(Footing {
                    repositories,
                    extensions: count,
                    sources: extensions.sources()?.len(),
                })
            })
            .await
    }

    /// Sources that can be asked.
    pub async fn sources(&self) -> Result<Vec<SourceInfo>> {
        let gateway = self.gateway().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || gateway.sources())
            .await
    }

    /// A page of what a source lists. Each title gets an identity, so that it has a cover
    /// and a page of its own; none of them enters the library.
    pub async fn browse(
        &self,
        source: SourceInfo,
        feed: &Feed,
        page: u32,
        ctl: &Ctl,
    ) -> Result<Listing> {
        let found = self.gateway().list(source.id, feed, page, ctl).await?;
        let mut seen = HashSet::new();
        let items: Vec<SourceManga> = found
            .items
            .into_iter()
            .filter(|m| !m.url.is_empty() && seen.insert(m.url.clone()))
            .collect();
        let (titles, kept) = self
            .query_with(ctl, move |library| {
                let ids = library.upsert_listing(&source, &items)?;
                let titles = library.summaries_of(&ids)?;
                let own: HashSet<String> = library
                    .summaries(&LibraryQuery::default())?
                    .iter()
                    .map(|m| text::title_key(&m.title))
                    .collect();
                let kept = titles
                    .iter()
                    .filter(|m| m.favorite || own.contains(&text::title_key(&m.title)))
                    .map(|m| m.id)
                    .collect();
                Ok((titles, kept))
            })
            .await?;
        Ok(Listing {
            titles,
            more: found.more,
            kept,
        })
    }

    /// Give titles found by a search their identity. Returns them in the same order;
    /// those of sources that are gone are left out.
    pub async fn identify(
        &self,
        titles: Vec<(SourceId, SourceManga)>,
    ) -> Result<Vec<(SourceId, String, MangaSummary)>> {
        let gateway = self.gateway().clone();
        self.query(move |library| {
            let sources: HashMap<SourceId, SourceInfo> =
                gateway.sources()?.into_iter().map(|s| (s.id, s)).collect();
            let mut by_source: Vec<(SourceId, Vec<SourceManga>)> = Vec::new();
            for (source, manga) in titles {
                match by_source.iter_mut().find(|(s, _)| *s == source) {
                    Some((_, list)) => list.push(manga),
                    None => by_source.push((source, vec![manga])),
                }
            }
            let mut out = Vec::new();
            for (id, items) in by_source {
                let Some(source) = sources.get(&id) else {
                    continue;
                };
                let ids = library.upsert_listing(source, &items)?;
                let mut found: HashMap<MangaId, MangaSummary> = library
                    .summaries_of(&ids)?
                    .into_iter()
                    .map(|m| (m.id, m))
                    .collect();
                for (item, manga) in items.into_iter().zip(ids) {
                    if let Some(m) = found.remove(&manga) {
                        out.push((id, item.url, m));
                    }
                }
            }
            Ok(out)
        })
        .await
    }

    /// Description and chapters of a title, from its source unless it was asked a moment
    /// ago. When the source does not answer, what is known is better than nothing.
    pub async fn peek(&self, id: MangaId, ctl: &Ctl) -> Result<Peek> {
        let details = self.query_with(ctl, move |library| library.get(id)).await?;
        let m = &details.manga;
        let fresh = m
            .refreshed
            .is_some_and(|t| Timestamp::now().since(t) < FRESH);
        if m.source.is_local() || fresh {
            return Ok(Peek {
                details,
                trouble: None,
            });
        }
        match self
            .gateway()
            .details(m.source, &SourceManga::from(m), ctl)
            .await
        {
            Ok(found) => {
                let details = self
                    .query_with(ctl, move |library| {
                        library.upsert_details(id, &found)?;
                        library.get(id)
                    })
                    .await?;
                Ok(Peek {
                    details,
                    trouble: None,
                })
            }
            Err(e) if e.is_cancelled() => Err(e),
            Err(e) => Ok(Peek {
                details,
                trouble: Some(e),
            }),
        }
    }

    /// Put a title into the library as the edition to read. `others` are editions of the
    /// same work already there: they stay, one press away.
    pub async fn keep_edition(&self, id: MangaId, others: Vec<MangaId>) -> Result<Undo> {
        let undo = self.change_titles(vec![id], Change::Kept(true)).await?;
        if !others.is_empty() {
            self.query(move |library| {
                let all: Vec<MangaId> = std::iter::once(id).chain(others).collect();
                library.group_editions(&all, true)?;
                library.prefer_edition(id)
            })
            .await?;
        }
        Ok(undo)
    }

    /// Filters kept for a source.
    pub async fn filter_sets(&self, source: SourceId) -> Result<Vec<FilterSet>> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                Ok(db.get(&sets_key(source))?.unwrap_or_default())
            })
            .await
    }
    pub async fn save_filter_sets(&self, source: SourceId, sets: Vec<FilterSet>) -> Result<()> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                if sets.is_empty() {
                    db.forget(&sets_key(source))
                } else {
                    db.set(&sets_key(source), &sets)
                }
            })
            .await
    }
    pub async fn sources_view(&self) -> Result<SourcesView> {
        let db = self.database().clone();
        // Written by a later version, or damaged: start from the usual view.
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                Ok(db.get(VIEW).ok().flatten().unwrap_or_default())
            })
            .await
    }
    pub async fn save_sources_view(&self, view: SourcesView) -> Result<()> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || db.set(VIEW, &view))
            .await
    }

    /// The address of the site of a source, as its repository gives it.
    pub async fn site_of(&self, source: SourceId) -> Result<Option<String>> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                db.read(|db| {
                    Ok(db
                        .prepare_cached(
                            "SELECT j.value->>'url' FROM source s JOIN install i ON i.package=s.package
                             JOIN catalog_entry c ON c.repo=i.repo AND c.package=i.package, json_each(c.sources) j
                             WHERE s.id=?1 AND j.value->>'id'=?1 AND j.value->>'url'<>''",
                        )?
                        .query_row([source.0], |r| r.get(0))
                        .optional()?)
                })
            })
            .await
    }

    /// Settings of a source, the texts in them only as saved or not.
    pub async fn source_preferences(&self, source: SourceId, ctl: &Ctl) -> Result<Vec<Field>> {
        #[cfg(feature = "fake-sources")]
        if let Some(fake) = self.fake() {
            return fake.fields(source, ctl).await;
        }
        self.extensions().preferences(source, ctl).await
    }
    pub async fn set_source_preferences(
        &self,
        source: SourceId,
        edits: Vec<(String, FieldValue)>,
        ctl: &Ctl,
    ) -> Result<Vec<Field>> {
        #[cfg(feature = "fake-sources")]
        if let Some(fake) = self.fake() {
            return fake.keep_fields(source, edits, ctl).await;
        }
        self.extensions().set_preferences(source, edits, ctl).await
    }
    /// Open the site of a source in a window of its own, for a check only the reader can
    /// pass. Returns once they have closed it and agreed.
    pub async fn check_site(&self, source: SourceId, texts: WebTexts, ctl: &Ctl) -> Result<u32> {
        #[cfg(feature = "fake-sources")]
        if let Some(fake) = self.fake() {
            return fake.check(ctl).await;
        }
        self.extensions().web_check(source, None, &texts, ctl).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    fn field(key: &str, title: &str, control: FieldControl) -> Field {
        Field {
            key: key.into(),
            title: title.into(),
            summary: None,
            control,
        }
    }

    #[test]
    fn kept_filters_find_their_controls_again() {
        let select = |n: usize| FieldControl::Select {
            value: 0,
            choices: vec!["x".into(); n],
        };
        let before = [
            field("0", "Order", select(3)),
            field("1", "Genre / Drama", FieldControl::Tri { value: 0 }),
            field(
                "2",
                "Author",
                FieldControl::Text {
                    value: String::new(),
                    secret: false,
                    saved: false,
                },
            ),
        ];
        let values = [
            ("0".to_owned(), FieldValue::Select(2)),
            ("1".to_owned(), FieldValue::Select(1)),
            ("2".to_owned(), FieldValue::Text("Anna".into())),
        ];
        let set = FilterSet::new("Mine".into(), String::new(), &before, &values);
        assert_eq!(set.apply(&before), (values.to_vec(), 0));
        // A new version put something in front and shortened the menu.
        let after = [
            field("0", "Kind", select(3)),
            field("1", "Order", select(2)),
            field("2", "Genre / Drama", FieldControl::Tri { value: 0 }),
            field("3", "Author", before[2].control.clone()),
        ];
        let (found, lost) = set.apply(&after);
        assert_eq!(
            found,
            [
                ("2".to_owned(), FieldValue::Select(1)),
                ("3".to_owned(), FieldValue::Text("Anna".into()))
            ]
        );
        assert_eq!(lost, 1);
    }
    #[test]
    fn titles_met_before_are_recognised() {
        let b = Bench::new(3);
        let db = b.app.database();
        let ask = [
            (SourceId(7), "/0"),
            (SourceId(7), "/2"),
            (SourceId(7), "/none"),
            (SourceId(8), "/0"),
        ];
        let found = known(db, ask.into_iter()).unwrap();
        assert_eq!(found.len(), 2);
        let one = &found[&(SourceId(7), "/2".to_owned())];
        assert_eq!((one.id, one.favorite, one.chapters), (b.titles[2], true, 6));
        assert!(known(db, std::iter::empty()).unwrap().is_empty());
    }
    #[test]
    fn choices_about_the_list_are_kept() {
        let b = Bench::new(0);
        b.run(async {
            assert_eq!(b.app.sources_view().await?, SourcesView::default());
            let view = SourcesView {
                languages: vec!["it".into()],
                picked: HashMap::from([(PackageName("a".into()), SourceId(3))]),
                ..SourcesView::default()
            };
            b.app.save_sources_view(view.clone()).await?;
            assert_eq!(b.app.sources_view().await?, view);
            let set = FilterSet {
                name: "A".into(),
                ..FilterSet::default()
            };
            b.app
                .save_filter_sets(SourceId(7), vec![set.clone()])
                .await?;
            assert_eq!(b.app.filter_sets(SourceId(7)).await?, [set]);
            b.app.save_filter_sets(SourceId(7), Vec::new()).await?;
            assert!(b.app.filter_sets(SourceId(7)).await?.is_empty());
            Ok(())
        })
        .unwrap();
    }
}
