//! What the library, the home page and the page of a title show, asked in one go.
use crate::App;
use std::collections::HashMap;
use sumiya_core::{
    Category, Chapter, Collection, CollectionId, ErrorKind, HomeSection, LibraryQuery,
    MangaDetails, MangaId, MangaSummary, PageMark, Release, Result, SortKey, Tag, text,
};
use sumiya_library::{
    ActivityDay, Facets, Library, Prediction, Resume, StatsRange, Streaks, WorkTime, Zone,
};

/// The titles of a shelf, ready to be narrowed while someone types.
#[derive(Clone, Debug, Default)]
pub struct Shelf {
    pub titles: Vec<MangaSummary>,
    /// For each title, every name it can be found by.
    keys: Vec<String>,
}
/// A tile and all its searchable names, prepared together off the UI thread.
pub struct ShelfUpdate {
    pub title: MangaSummary,
    key: String,
}

fn add_forms(key: &mut String, name: &str) {
    for form in text::search_forms(name) {
        key.push('\n');
        key.push_str(&form);
    }
}

fn shelf_key<'a>(
    m: &'a MangaSummary,
    aliases: &HashMap<MangaId, Vec<String>>,
    mut people: Option<&mut HashMap<&'a str, String>>,
) -> String {
    let mut key = String::new();
    for name in std::iter::once(&m.title).chain(aliases.get(&m.id).into_iter().flatten()) {
        add_forms(&mut key, name);
    }
    for name in [&m.author, &m.artist].into_iter().flatten() {
        if let Some(cache) = &mut people {
            key.push_str(cache.entry(name).or_insert_with(|| {
                let mut forms = String::new();
                add_forms(&mut forms, name);
                forms
            }));
        } else {
            add_forms(&mut key, name);
        }
    }
    key
}

impl Shelf {
    fn new(titles: Vec<MangaSummary>, aliases: &HashMap<MangaId, Vec<String>>) -> Self {
        let mut people = HashMap::new();
        let keys = titles
            .iter()
            .map(|m| shelf_key(m, aliases, Some(&mut people)))
            .collect();
        Self { titles, keys }
    }
    /// Places of the titles that contain every word of `typed`, in their order.
    pub fn find(&self, typed: &str) -> Vec<usize> {
        let forms: Vec<String> = text::search_forms(typed);
        if forms.is_empty() {
            return if typed.trim().is_empty() {
                (0..self.titles.len()).collect()
            } else {
                Vec::new()
            };
        }
        let forms: Vec<Vec<&str>> = forms.iter().map(|f| f.split(' ').collect()).collect();
        (0..self.titles.len())
            .filter(|i| {
                forms
                    .iter()
                    .any(|words| words.iter().all(|w| self.keys[*i].contains(w)))
            })
            .collect()
    }
    /// Replace a tile in place. True when a search may now have different results.
    pub fn replace(&mut self, at: usize, update: ShelfUpdate) -> bool {
        let changed = self.keys[at] != update.key;
        self.titles[at] = update.title;
        self.keys[at] = update.key;
        changed
    }
}

/// Groups a title can be put into, for menus and filters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelves {
    pub categories: Vec<Category>,
    pub tags: Vec<Tag>,
    pub collections: Vec<Collection>,
}
fn shelves(library: &Library) -> Result<Shelves> {
    Ok(Shelves {
        categories: library.categories()?,
        tags: library.tags()?,
        collections: library.collections()?,
    })
}

/// What a menu over some titles has to know.
#[derive(Clone, Debug, Default)]
pub struct Selected {
    pub titles: Vec<MangaSummary>,
    pub shelves: Shelves,
    /// Collections filled by hand, with how many of the titles are inside.
    pub collected: HashMap<CollectionId, u32>,
}

/// Everything on the page of a title.
#[derive(Clone, Debug, Default)]
pub struct TitlePage {
    /// The same title as shelves show it.
    pub title: MangaSummary,
    pub details: MangaDetails,
    pub resume: Option<Resume>,
    pub time: WorkTime,
    pub marks: Vec<PageMark>,
    pub next: Option<Prediction>,
    /// Groups whose chapters the reader hid.
    pub hidden_groups: Vec<String>,
    /// Services that follow this title.
    pub tracked: Vec<String>,
    /// The edition that stands for the work, when there are several.
    pub preferred: Option<MangaId>,
    /// Keep the title out of the daily sweep while any copy is on screen.
    _visit: std::sync::Arc<MangaId>,
}

#[derive(Clone, Debug)]
pub struct Reading {
    pub title: MangaSummary,
    pub resume: Resume,
    pub chapter: Chapter,
}
/// The newest chapter of a title, and how many came with it.
#[derive(Clone, Debug)]
pub struct Arrived {
    pub title: MangaSummary,
    pub release: Release,
    pub count: u32,
}
#[derive(Clone, Debug)]
pub struct Suggested {
    pub title: MangaSummary,
    /// The title that speaks most for it.
    pub because: Option<String>,
    pub shared: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct Gathered {
    pub collection: Collection,
    /// The first titles in it.
    pub titles: Vec<MangaSummary>,
}
#[derive(Clone, Debug, Default)]
pub struct Week {
    pub seconds: u64,
    pub chapters: u32,
    pub pages: u64,
    /// Oldest first, today last.
    pub days: Vec<ActivityDay>,
    pub streak: Streaks,
}
#[derive(Clone, Debug, Default)]
pub struct HomePage {
    /// How many titles the library holds.
    pub kept: u32,
    pub reading: Vec<Reading>,
    pub releases: Vec<Arrived>,
    pub added: Vec<MangaSummary>,
    pub favourites: Vec<MangaSummary>,
    pub collections: Vec<Gathered>,
    pub suggestions: Vec<Suggested>,
    pub week: Option<Week>,
}
/// Titles in a row of the home page.
const ROW: usize = 24;
/// From this rating on, out of a hundred, a title is a favourite.
pub const LOVED: u8 = 80;

fn gather(library: &Library, collection: Collection, count: usize) -> Result<Gathered> {
    let query = LibraryQuery {
        collection: Some(collection.id),
        sort: if collection.rule.is_some() {
            SortKey::Updated
        } else {
            SortKey::Manual
        },
        descending: collection.rule.is_some(),
        ..LibraryQuery::default()
    };
    let titles = match library.summaries_limit(&query, count) {
        Ok(titles) => titles,
        // Keep the collection available for editing even if its rule cannot run.
        Err(e)
            if collection.rule.is_some()
                && matches!(e.kind(), ErrorKind::Invalid | ErrorKind::Corrupt) =>
        {
            Vec::new()
        }
        Err(e) => return Err(e),
    };
    Ok(Gathered { collection, titles })
}

fn home(
    library: &Library,
    sections: &[HomeSection],
    mut first: Option<impl FnOnce(HomePage)>,
) -> Result<HomePage> {
    let zone = Zone::local();
    let mut page = HomePage {
        kept: library.count(&LibraryQuery::default())?,
        ..HomePage::default()
    };
    for (index, section) in sections.iter().enumerate() {
        match section {
            HomeSection::Continue => {
                for (title, resume) in library.continue_reading(9)? {
                    page.reading.push(Reading {
                        chapter: library.chapter(resume.chapter)?,
                        title,
                        resume,
                    });
                }
            }
            HomeSection::Releases => {
                let mut arrived: Vec<(Release, u32)> = Vec::new();
                for release in library
                    .releases(None, 240, &zone)?
                    .into_iter()
                    .flat_map(|d| d.releases)
                {
                    match arrived.iter_mut().find(|(r, _)| r.manga == release.manga) {
                        Some((_, count)) => *count += 1,
                        None => arrived.push((release, 1)),
                    }
                }
                arrived.truncate(ROW);
                let ids: Vec<MangaId> = arrived.iter().map(|(r, _)| r.manga).collect();
                let mut titles: HashMap<MangaId, MangaSummary> = library
                    .summaries_of(&ids)?
                    .into_iter()
                    .map(|m| (m.id, m))
                    .collect();
                page.releases = arrived
                    .into_iter()
                    .filter_map(|(release, count)| {
                        Some(Arrived {
                            title: titles.remove(&release.manga)?,
                            release,
                            count,
                        })
                    })
                    .collect();
            }
            HomeSection::Added => page.added = library.recently_added(ROW)?,
            HomeSection::Favourites => {
                let mut list = library.summaries_limit(
                    &LibraryQuery {
                        sort: SortKey::Rating,
                        descending: true,
                        ..LibraryQuery::default()
                    },
                    ROW,
                )?;
                list.retain(|m| m.pinned || m.rating.is_some_and(|r| r >= LOVED));
                page.favourites = list;
            }
            HomeSection::Collections => {
                for collection in library.collections()?.into_iter().take(12) {
                    page.collections.push(gather(library, collection, 4)?);
                }
            }
            HomeSection::Suggestions => {
                let found = library.suggestions(ROW)?;
                let ids: Vec<MangaId> = found
                    .iter()
                    .filter_map(|s| s.because.first().copied())
                    .collect();
                let names: HashMap<MangaId, String> = library
                    .summaries_of(&ids)?
                    .into_iter()
                    .map(|m| (m.id, m.title))
                    .collect();
                page.suggestions = found
                    .into_iter()
                    .map(|s| Suggested {
                        because: s.because.first().and_then(|id| names.get(id).cloned()),
                        title: s.title,
                        shared: s.shared,
                    })
                    .collect();
            }
            HomeSection::Statistics => {
                let today = zone.today();
                let from = today.plus(-6);
                let s = library.statistics(StatsRange::days(from, today), &zone)?;
                page.week = Some(Week {
                    seconds: s.totals.seconds,
                    chapters: s.totals.chapters,
                    pages: s.totals.pages,
                    days: library.activity(from, today, &zone)?,
                    streak: s.streaks,
                });
            }
        }
        // A phone can show the first two rows while suggestions and statistics load.
        if first.is_some()
            && index + 1 < sections.len()
            && (page.kept > 0 || !page.reading.is_empty())
        {
            let rows = [
                !page.reading.is_empty(),
                !page.releases.is_empty(),
                !page.added.is_empty(),
                !page.favourites.is_empty(),
                !page.collections.is_empty(),
                !page.suggestions.is_empty(),
                page.week.is_some(),
            ];
            if rows.into_iter().filter(|row| *row).count() >= 2
                && let Some(show) = first.take()
            {
                show(page.clone());
            }
        }
    }
    Ok(page)
}

impl App {
    /// The titles a question finds, in order. Its text is left out: use [`Shelf::find`].
    pub async fn shelf(&self, mut query: LibraryQuery) -> Result<Shelf> {
        query.text.clear();
        self.query(move |library| {
            let titles = library.summaries(&query)?;
            Ok(Shelf::new(titles, &library.all_aliases()?))
        })
        .await
    }
    /// Refresh only the titles that changed, including aliases absent from summaries.
    pub async fn shelf_updates(&self, ids: Vec<MangaId>) -> Result<HashMap<MangaId, ShelfUpdate>> {
        self.query(move |library| {
            let titles = library.summaries_of(&ids)?;
            let aliases = library.database().read(|db| {
                let mut aliases: HashMap<MangaId, Vec<String>> = HashMap::new();
                let mut stmt = db.prepare_cached(
                    "SELECT manga,title FROM manga_alias WHERE manga IN (SELECT value FROM json_each(?))",
                )?;
                let mut rows = stmt.query([serde_json::to_string(&ids)?])?;
                while let Some(r) = rows.next()? {
                    aliases.entry(MangaId(r.get(0)?)).or_default().push(r.get(1)?);
                }
                Ok(aliases)
            })?;
            Ok(titles
                .into_iter()
                .map(|title| {
                    let key = shelf_key(&title, &aliases, None);
                    (title.id, ShelfUpdate { title, key })
                })
                .collect())
        })
        .await
    }
    pub async fn shelves(&self) -> Result<Shelves> {
        self.query(shelves).await
    }
    pub async fn filters(&self) -> Result<(Facets, Shelves)> {
        self.query(|library| Ok((library.facets()?, shelves(library)?)))
            .await
    }
    pub async fn selected(&self, ids: Vec<MangaId>) -> Result<Selected> {
        self.query(move |library| {
            let shelves = shelves(library)?;
            let mut collected = HashMap::new();
            library.database().read(|db| {
                let list: Vec<String> = ids.iter().map(ToString::to_string).collect();
                let mut stmt = db.prepare_cached(
                    "SELECT collection,count(*) FROM collection_item WHERE manga IN (SELECT value FROM json_each(?)) GROUP BY collection",
                )?;
                let mut rows = stmt.query([format!("[{}]", list.join(","))])?;
                while let Some(r) = rows.next()? {
                    collected.insert(CollectionId(r.get(0)?), r.get(1)?);
                }
                Ok(())
            })?;
            Ok(Selected { titles: library.summaries_of(&ids)?, shelves, collected })
        })
        .await
    }

    /// What titles are about, for those that say it.
    pub async fn synopses(&self, ids: Vec<MangaId>) -> Result<HashMap<MangaId, String>> {
        self.query(move |library| {
            let list: Vec<String> = ids.iter().map(ToString::to_string).collect();
            library.database().read(|db| {
                let mut stmt = db.prepare_cached(
                    "SELECT id,description FROM manga WHERE description IS NOT NULL AND id IN (SELECT value FROM json_each(?))",
                )?;
                let rows = stmt.query_map([format!("[{}]", list.join(","))], |r| Ok((MangaId(r.get(0)?), r.get(1)?)))?;
                Ok(rows.collect::<std::result::Result<HashMap<_, _>, _>>()?)
            })
        })
        .await
    }

    pub async fn title_page(&self, id: MangaId) -> Result<TitlePage> {
        self.query(move |library| {
            let zone = Zone::local();
            let details = library.get(id)?;
            let visit = library.visit_title(&details.manga)?;
            let tracked = library.database().read(|db| {
                let mut stmt = db.prepare_cached(
                    "SELECT service FROM tracking WHERE manga=? ORDER BY service",
                )?;
                let rows = stmt.query_map([id.0], |r| r.get(0))?;
                Ok(rows.collect::<std::result::Result<Vec<String>, _>>()?)
            })?;
            let preferred = match details.manga.work.filter(|_| !details.editions.is_empty()) {
                Some(work) => library.editions(work)?.first().map(|m| m.id),
                None => None,
            };
            Ok(TitlePage {
                _visit: visit,
                preferred,
                title: library.summary(id)?.unwrap_or_default(),
                resume: library.resume(id)?,
                time: library.title_time(id, &zone)?,
                marks: library.page_marks(Some(id), None)?,
                next: library.next_release(id, &zone)?,
                hidden_groups: library.hidden_groups(id)?,
                tracked,
                details,
            })
        })
        .await
    }

    pub async fn home_page(&self, sections: Vec<HomeSection>) -> Result<HomePage> {
        self.query(move |library| home(library, &sections, None::<fn(HomePage)>))
            .await
    }
    /// Deliver the first screenful before finishing the rest of the same request.
    pub async fn home_in_stages(
        &self,
        sections: Vec<HomeSection>,
        partial: impl FnOnce(HomePage) + Send + 'static,
    ) -> Result<HomePage> {
        self.query(move |library| home(library, &sections, Some(partial)))
            .await
    }
    /// Every collection with the covers of its first titles.
    pub async fn gathered(&self, covers: usize) -> Result<Vec<Gathered>> {
        self.query(move |library| {
            library
                .collections()?
                .into_iter()
                .map(|c| gather(library, c, covers))
                .collect()
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Change, testing::Bench};
    use sumiya_core::Alias;

    #[test]
    fn opened_and_recently_removed_titles_survive_cleanup_but_a_missing_title_cannot_be_added() {
        let b = Bench::new(4);
        let library = b.app.library();
        let (open, recent, removed, gone) = (b.titles[0], b.titles[1], b.titles[2], b.titles[3]);
        library.set_favorite(&[open, recent, gone], false).unwrap();
        b.app
            .database()
            .write(|tx| {
                tx.execute("UPDATE manga SET listed=1,refreshed=1", [])?;
                Ok(())
            })
            .unwrap();
        let page = b.run(b.app.title_page(open)).unwrap();
        drop(b.run(b.app.title_page(recent)).unwrap());
        library.set_favorite(&[removed], false).unwrap();
        b.app
            .database()
            .write(|tx| {
                tx.execute("UPDATE manga SET listed=1 WHERE id=?", [open.0])?;
                Ok(())
            })
            .unwrap();
        assert_eq!(library.sweep(30).unwrap(), 1);
        assert_eq!(
            b.run(b.app.change_titles(vec![gone], Change::Kept(true)))
                .unwrap_err()
                .kind(),
            ErrorKind::NotFound
        );
        assert!(library.manga(recent).is_ok() && library.manga(removed).is_ok());
        library.set_favorite(&[page.title.id], true).unwrap();
        library.set_favorite(&[page.title.id], true).unwrap();
        assert!(library.manga(open).unwrap().favorite);
        b.app.shutdown();
    }

    #[test]
    fn a_shelf_is_searched_by_every_name() {
        let b = Bench::new(3);
        let library = b.app.library();
        let alias = |t: &str| Alias {
            title: t.into(),
            language: None,
        };
        library
            .set_aliases(b.titles[1], &[alias("ナルト"), alias("Città d’inverno")])
            .unwrap();
        let shelf = b.run(b.app.shelf(LibraryQuery::default())).unwrap();
        let find = |typed: &str| -> Vec<MangaId> {
            shelf
                .find(typed)
                .into_iter()
                .map(|i| shelf.titles[i].id)
                .collect()
        };
        assert_eq!(find(""), b.titles);
        assert_eq!(find("  "), b.titles);
        assert_eq!(find("title 2"), b.titles[2..]);
        assert_eq!(find("2 TITLE"), b.titles[2..]);
        for typed in ["naruto", "ナル", "citta", "inverno città"] {
            assert_eq!(find(typed), b.titles[1..2], "{typed}");
        }
        assert_eq!(find("author 0"), b.titles[..1]);
        assert!(find("nothing like it").is_empty());
    }

    #[test]
    fn shelf_search_follows_edits_and_replaced_aliases() {
        let b = Bench::new(2);
        let id = b.titles[1];
        let library = b.app.library();
        let alias = |name: &str| Alias {
            title: name.into(),
            language: None,
        };
        library.set_aliases(id, &[alias("Sunrise")]).unwrap();
        let mut shelf = b.run(b.app.shelf(LibraryQuery::default())).unwrap();
        let update = || {
            b.run(b.app.shelf_updates(vec![id]))
                .unwrap()
                .remove(&id)
                .unwrap()
        };
        library
            .edit(
                id,
                vec![
                    sumiya_library::FieldEdit::Title("New Name".into()),
                    sumiya_library::FieldEdit::Author(Some("ナルト".into())),
                ],
            )
            .unwrap();
        assert!(shelf.replace(1, update()));
        assert!(shelf.find("title 1").is_empty());
        assert!(shelf.find("author 1").is_empty());
        assert_eq!(shelf.find("sunrise new naruto"), [1]);
        library.set_aliases(id, &[alias("Sunset")]).unwrap();
        assert!(shelf.replace(1, update()));
        assert!(shelf.find("sunrise").is_empty());
        assert_eq!(shelf.find("sunset"), [1]);
        assert_eq!(shelf.find("title 0"), [0]);
    }

    #[test]
    fn an_order_made_by_hand_is_kept_even_with_pinned_titles() {
        let b = Bench::new(3);
        let library = b.app.library();
        let id = library.create_collection("By hand", "", None).unwrap();
        library.add_to_collection(id, &b.titles).unwrap();
        b.run(b.app.change_titles(vec![b.titles[2]], Change::Pinned(true)))
            .unwrap();
        let shown = |sort| {
            let query = LibraryQuery {
                collection: Some(id),
                sort,
                ..Default::default()
            };
            let shelf = b.run(b.app.shelf(query)).unwrap();
            shelf.titles.iter().map(|m| m.id).collect::<Vec<_>>()
        };
        assert_eq!(shown(SortKey::Manual), b.titles);
        let first = &b.run(b.app.gathered(1)).unwrap()[0].titles;
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].id, b.titles[0]);
        assert_eq!(shown(SortKey::Title)[0], b.titles[2]);
        let order = [b.titles[1], b.titles[2], b.titles[0]];
        library.reorder_collection(id, &order).unwrap();
        assert_eq!(shown(SortKey::Manual), order);
    }

    #[test]
    fn an_unknown_rule_leaves_its_collection_and_the_other_covers_in_sight() {
        let b = Bench::new(1);
        let library = b.app.library();
        let unknown = library.create_collection("Unknown", "", None).unwrap();
        let hand = library.create_collection("Hand", "", None).unwrap();
        library.add_to_collection(hand, &b.titles).unwrap();
        b.app
            .database()
            .write(|tx| {
                tx.execute(
                    "UPDATE collection SET rule='{\"Future\":true}' WHERE id=?",
                    [unknown.0],
                )?;
                Ok(())
            })
            .unwrap();
        let all = b.run(b.app.gathered(4)).unwrap();
        assert_eq!(all[0].collection.id, unknown);
        assert!(all[0].titles.is_empty());
        assert_eq!(all[1].titles[0].id, b.titles[0]);
        b.app.shutdown();
    }

    #[test]
    fn an_oversized_saved_rule_does_not_hide_home() {
        use sumiya_core::{Rule, RuleField, RuleOp};
        let b = Bench::new(1);
        let id = b
            .app
            .library()
            .create_collection("Large", "", None)
            .unwrap();
        let rule = Rule::Any(vec![Rule::is(RuleField::Unread, RuleOp::AtLeast, 1); 2000]);
        b.app
            .database()
            .write(|tx| {
                tx.execute(
                    "UPDATE collection SET rule=? WHERE id=?",
                    (serde_json::to_string(&rule)?, id.0),
                )?;
                Ok(())
            })
            .unwrap();
        let page = b
            .run(b.app.home_page(vec![HomeSection::Collections]))
            .unwrap();
        assert_eq!(page.collections[0].collection.id, id);
        assert!(page.collections[0].titles.is_empty());
        b.app.shutdown();
    }

    #[test]
    fn an_old_pin_does_not_displace_a_new_title_from_recent_additions() {
        let b = Bench::new(ROW + 1);
        b.app
            .database()
            .write(|tx| {
                tx.execute("UPDATE manga SET pinned=id=?1,added=id", [b.titles[0].0])?;
                Ok(())
            })
            .unwrap();
        let page = b.run(b.app.home_page(vec![HomeSection::Added])).unwrap();
        assert_eq!(page.added.len(), ROW);
        assert_eq!(page.added[0].id, b.titles[ROW]);
        assert!(!page.added.iter().any(|m| m.pinned));
        b.app.shutdown();
    }

    #[test]
    fn home_starts_with_visible_rows_in_the_chosen_order() {
        use HomeSection::{Added, Continue, Favourites, Statistics};
        let b = Bench::new(2);
        b.run(b.app.change_titles(vec![b.titles[0]], Change::Pinned(true)))
            .unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let full = b
            .run(b.app.home_in_stages(
                vec![Continue, Favourites, Added, Statistics],
                move |first| {
                    send.send(first).unwrap();
                },
            ))
            .unwrap();
        let first = receive.try_recv().unwrap();
        assert_eq!(first.favourites[0].id, b.titles[0]);
        assert_eq!(first.added.len(), 2);
        assert!(first.week.is_none());
        assert_eq!(full.added, first.added);
        assert!(full.week.is_some());
        // The first row is empty; if the next two finish the page there is no intermediate view.
        b.run(
            b.app
                .home_in_stages(vec![Continue, Added, Favourites], |_| {
                    panic!("already complete")
                }),
        )
        .unwrap();
        b.app.shutdown();
    }

    #[test]
    fn home_shows_what_was_asked() {
        let b = Bench::new(5);
        let library = b.app.library();
        let empty = b
            .run(b.app.home_page(vec![HomeSection::Statistics]))
            .unwrap();
        assert_eq!(empty.kept, 5);
        assert!(empty.added.is_empty());
        assert_eq!(empty.week.unwrap().days.len(), 7);

        let chapters = library.chapters(b.titles[2]).unwrap();
        library.progress(sumiya_library::Progress {
            chapter: chapters[4].id,
            page: 2,
            offset: 0.,
            pages: 9,
        });
        b.run(
            b.app
                .change_titles(vec![b.titles[3]], Change::Rating(Some(90))),
        )
        .unwrap();
        b.run(b.app.change_titles(vec![b.titles[4]], Change::Pinned(true)))
            .unwrap();
        let hand = library.create_collection("Hand", "", None).unwrap();
        library
            .add_to_collection(hand, &[b.titles[4], b.titles[0]])
            .unwrap();
        let page = b.run(b.app.home_page(HomeSection::ALL.to_vec())).unwrap();
        assert_eq!(page.reading[0].title.id, b.titles[2]);
        assert_eq!(
            (page.reading[0].chapter.id, page.reading[0].resume.page),
            (chapters[4].id, 2)
        );
        assert_eq!(
            page.favourites.iter().map(|m| m.id).collect::<Vec<_>>(),
            [b.titles[4], b.titles[3]]
        );
        assert_eq!(
            page.collections[0]
                .titles
                .iter()
                .map(|m| m.id)
                .collect::<Vec<_>>(),
            [b.titles[4], b.titles[0]]
        );
        assert_eq!(page.added.len(), 5);
        let title = b.run(b.app.title_page(b.titles[2])).unwrap();
        assert_eq!(title.resume.unwrap().chapter, chapters[4].id);
        assert_eq!(title.details.chapters.len(), 6);
    }
}
