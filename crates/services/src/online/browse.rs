//! Titles as sources list them, with the identity the library gives them.
use crate::{App, Change, Undo};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use sumiya_core::{
    Ctl, Error, Event, Feed, Field, FieldControl, FieldValue, MangaDetails, MangaId, MangaSummary,
    PackageName, Priority, RepoId, Result, SourceId, SourceInfo, SourceManga, Timestamp, text,
};
use sumiya_database::{Database, OptionalExtension};
use sumiya_extensions::{Installed, WebTexts};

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

/// Cross-source matches need only the folded titles, not a fully decorated and
/// sorted shelf for every page a source returns.
pub(super) fn kept_names(db: &Database) -> Result<HashSet<String>> {
    db.read(|db| {
        let mut stmt = db.prepare_cached("SELECT title_key(title) FROM manga WHERE favorite=1")?;
        Ok(stmt
            .query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?)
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
    /// Menu entries can move too. Older sets have only the numeric values.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    choices: HashMap<String, String>,
}
impl FilterSet {
    pub fn new(
        name: String,
        query: String,
        fields: &[Field],
        values: &[(String, FieldValue)],
    ) -> Self {
        let mut set = Self {
            name,
            query,
            ..Self::default()
        };
        for (key, value) in values {
            let Some(field) = fields.iter().find(|f| f.key == *key) else {
                continue;
            };
            if let (FieldControl::Select { choices, .. }, FieldValue::Select(n)) =
                (&field.control, value)
                && let Some(label) = usize::try_from(*n).ok().and_then(|i| choices.get(i))
            {
                set.choices.insert(key.clone(), label.clone());
            }
            set.values
                .push((key.clone(), field.title.clone(), value.clone()));
        }
        set
    }
    /// The values for the controls as they are now, and how many no longer have one.
    pub fn apply(&self, fields: &[Field]) -> (Vec<(String, FieldValue)>, usize) {
        let mut out = Vec::new();
        let mut lost = 0;
        for (key, title, value) in &self.values {
            let restore = |field: &Field| {
                if field.title != *title {
                    return None;
                }
                let value = match self.choices.get(key) {
                    Some(label) => {
                        let (FieldControl::Select { choices, .. }, FieldValue::Select(old)) =
                            (&field.control, value)
                        else {
                            return None;
                        };
                        let i = usize::try_from(*old).ok()?;
                        if choices.get(i) == Some(label) {
                            value.clone()
                        } else {
                            let mut matches =
                                choices.iter().enumerate().filter(|(_, s)| *s == label);
                            let (now, _) = matches.next()?;
                            // An ambiguous label is not enough to pick a different option.
                            if matches.next().is_some() {
                                return None;
                            }
                            FieldValue::Select(now as i64)
                        }
                    }
                    None if takes(&field.control, value) => value.clone(),
                    None => return None,
                };
                Some((field.key.clone(), value))
            };
            let found = fields
                .iter()
                .find(|f| f.key == *key && f.title == *title)
                .map_or_else(|| fields.iter().find_map(restore), restore);
            match found {
                Some(edit) => out.push(edit),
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
    /// Installed extensions by name, those turned off included. File sizes are read
    /// separately for the open detail panel.
    pub async fn installed_extensions(&self) -> Result<Vec<Extension>> {
        let extensions = self.extensions().clone();
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                // A new release may target a different interface. Only the icon and
                // presence in the catalogue describe the installed version too.
                let mut offers = db.read(|db| {
                    let mut stmt = db.prepare_cached(
                        "SELECT i.repo,i.package,c.icon_url FROM install i
                         JOIN catalog_entry c ON c.repo=i.repo AND c.package=i.package",
                    )?;
                    let rows = stmt.query_map([], |r| {
                        Ok((
                            (RepoId(r.get(0)?), PackageName(r.get(1)?)),
                            r.get::<_, Option<String>>(2)?,
                        ))
                    })?;
                    Ok(rows.collect::<std::result::Result<HashMap<_, _>, _>>()?)
                })?;
                Ok(extensions
                    .installed_brief()?
                    .into_iter()
                    .map(|installed| {
                        let icon = offers.remove(&(installed.repo, installed.package.clone()));
                        Extension {
                            offered: icon.is_some(),
                            icon: icon.flatten(),
                            installed,
                        }
                    })
                    .collect())
            })
            .await
    }
    pub async fn extension_size(&self, package: PackageName) -> Result<(u64, u64)> {
        let extensions = self.extensions().clone();
        self.query(move |_| {
            let one = extensions.installed_one(&package)?;
            Ok((one.code_bytes, one.data_bytes))
        })
        .await
    }
    pub async fn footing(&self) -> Result<Footing> {
        self.query(|library| {
            library.database().read(|db| {
                Ok(db.query_row(
                    "SELECT (SELECT count(*) FROM repo), (SELECT count(*) FROM install),
                        (SELECT count(*) FROM source s JOIN install i ON i.package=s.package
                         LEFT JOIN source_state t ON t.source=s.id WHERE i.enabled AND coalesce(t.enabled,1))",
                    [],
                    |r| Ok(Footing {
                        repositories: r.get::<_, i64>(0)? as usize,
                        extensions: r.get::<_, i64>(1)? as usize,
                        sources: r.get::<_, i64>(2)? as usize,
                    }),
                )?)
            })
        }).await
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
            .filter(|m| m.has_usable_url() && seen.insert(m.url.clone()))
            .collect();
        if items.is_empty() {
            ctl.check()?;
            return Ok(Listing {
                more: found.more,
                ..Listing::default()
            });
        }
        let (titles, kept) = self
            .query_with(ctl, move |library| {
                let ids = library.upsert_listing(&source, &items)?;
                let titles = library.summaries_of(&ids)?;
                let own = kept_names(library.database())?;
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
        Ok(self
            .identify_with(titles, &Ctl::new(Priority::Visible))
            .await?
            .into_iter()
            .flatten()
            .collect())
    }

    /// Keep a slot for each input: a vanished source must not shift another work's
    /// caption onto its neighbour. Writes are still batched by source.
    pub(super) async fn identify_with(
        &self,
        titles: Vec<(SourceId, SourceManga)>,
        ctl: &Ctl,
    ) -> Result<Vec<Option<(SourceId, String, MangaSummary)>>> {
        let gateway = self.gateway().clone();
        let cancel = ctl.clone();
        self.query_with(ctl, move |library| {
            let mut out = vec![None; titles.len()];
            let mut batches: HashMap<SourceId, (Vec<usize>, Vec<SourceManga>)> = HashMap::new();
            for (at, (source, manga)) in titles.into_iter().enumerate() {
                if manga.has_usable_url() {
                    let (positions, items) = batches.entry(source).or_default();
                    positions.push(at);
                    items.push(manga);
                }
            }
            for source in gateway.sources()? {
                let Some((positions, items)) = batches.remove(&source.id) else {
                    continue;
                };
                cancel.check()?;
                let ids = library.upsert_listing(&source, &items)?;
                cancel.check()?;
                // summaries_of returns the first occurrence of each surviving id in order.
                let mut found = library.summaries_of(&ids)?.into_iter().peekable();
                let mut first = HashMap::new();
                for ((at, item), id) in positions.into_iter().zip(items).zip(ids) {
                    if let Some(summary) = found.next_if(|m| m.id == id) {
                        out[at] = Some((source.id, item.url, summary));
                        first.insert(id, at);
                    } else if let Some(&previous) = first.get(&id) {
                        out[at] = out[previous].clone();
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
    /// Separate tabs edit different parts of this preference. Read, merge and write
    /// within the same transaction so one cannot restore the other's stale snapshot.
    pub async fn change_sources_view(
        &self,
        edit: impl FnOnce(&mut SourcesView) -> bool + Send + 'static,
    ) -> Result<()> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                db.change_setting(VIEW, edit)
            })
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
        let fields = async {
            #[cfg(feature = "fake-sources")]
            if let Some(fake) = self.fake() {
                return fake.keep_fields(source, edits, ctl).await;
            }
            self.extensions().set_preferences(source, edits, ctl).await
        }
        .await?;
        self.exec().emit(Event::SourcePreferences(source));
        Ok(fields)
    }
    /// Open the site of a source in a window of its own, for a check only the reader can
    /// pass. Returns once they have closed it and agreed.
    pub async fn check_site(
        &self,
        source: SourceId,
        page: Option<String>,
        texts: WebTexts,
        ctl: &Ctl,
    ) -> Result<u32> {
        let cookies = async {
            #[cfg(feature = "fake-sources")]
            if let Some(fake) = self.fake() {
                return fake.check(ctl).await;
            }
            self.extensions()
                .web_check(source, page.as_deref(), &texts, ctl)
                .await
        }
        .await?;
        self.downloads().site_checked(source).await?;
        Ok(cookies)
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
    fn the_source_count_excludes_disabled_sources_and_packages() {
        let b = Bench::new(0);
        b.app
            .database()
            .write(|db| {
                db.execute_batch(
                    "INSERT INTO install(package,repo,version,hash,classes,sources,enabled)
                    VALUES('other',1,1,'h','c','[]',0);
                 INSERT INTO source(id,package,name,language) VALUES
                    (8,'other','Other','it'),(9,'pkg','Second','it');
                 INSERT INTO source_state(source,enabled) VALUES(9,0);",
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            b.run(b.app.footing()).unwrap(),
            Footing {
                repositories: 1,
                extensions: 2,
                sources: 1,
            }
        );
        b.app.shutdown();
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
    fn saved_menu_choices_follow_the_label_not_a_reordered_index() {
        let menu = |key: &str, labels: &[&str]| {
            field(
                key,
                "Order",
                FieldControl::Select {
                    value: 0,
                    choices: labels.iter().map(|s| (*s).into()).collect(),
                },
            )
        };
        let set = FilterSet::new(
            "New".into(),
            String::new(),
            &[menu("0", &["Popular", "Latest"])],
            &[("0".into(), FieldValue::Select(1))],
        );
        let set: FilterSet = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
        assert_eq!(
            set.apply(&[menu("2", &["Popular", "Title", "Latest"])]),
            (vec![("2".into(), FieldValue::Select(2))], 0)
        );
        assert_eq!(set.apply(&[menu("0", &["Popular", "Title"])]), (vec![], 1));
        let old: FilterSet =
            serde_json::from_str(r#"{"name":"old","values":[["0","Order",1]]}"#).unwrap();
        assert_eq!(
            old.apply(&[menu("0", &["Popular", "Latest"])]),
            (vec![("0".into(), FieldValue::Select(1))], 0)
        );
    }

    #[test]
    fn identity_keeps_interleaved_sources_duplicates_and_valid_neighbours() {
        let b = Bench::new(1);
        b.app
            .database()
            .write(|tx| {
                tx.execute(
                    "INSERT INTO source(id,package,name,language) VALUES(8,'pkg','Other','it')",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        let title = |source, url: &str| {
            (
                SourceId(source),
                SourceManga {
                    title: "Listed".into(),
                    url: url.into(),
                    ..SourceManga::default()
                },
            )
        };
        let list = vec![
            title(7, "/0"),
            title(8, "/0"),
            title(9, "/gone"),
            title(7, ""),
            title(8, &"x".repeat(sumiya_core::URL_BYTES + 1)),
            title(7, "/1"),
            title(7, "/0"),
        ];
        let found = b.run(b.app.identify(list)).unwrap();
        let order: Vec<_> = found
            .iter()
            .map(|(s, url, m)| {
                assert_eq!(m.source, *s);
                (s.0, url.as_str())
            })
            .collect();
        assert_eq!(order, [(7, "/0"), (8, "/0"), (7, "/1"), (7, "/0")]);
        assert_eq!(found[0].2.id, b.titles[0]);
        assert_eq!(found[0], found[3]);
        assert_ne!(found[0].2.id, found[1].2.id);
        assert!(found[0].2.favorite && !found[1].2.favorite);
        assert_eq!(
            kept_names(b.app.database()).unwrap(),
            HashSet::from(["title 0".into()])
        );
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
            tokio::try_join!(
                b.app.change_sources_view(|v| {
                    v.languages = vec!["it".into()];
                    true
                }),
                b.app.change_sources_view(|v| {
                    v.picked.insert(PackageName("a".into()), SourceId(3));
                    true
                })
            )?;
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
