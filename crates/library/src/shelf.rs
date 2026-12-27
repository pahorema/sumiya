//! The library screen: which titles, in which order, in which groups.
use crate::{Library, row, rules, search, titles};
use std::{collections::HashMap, sync::atomic::Ordering};
use sumiya_core::{
    GroupBy, LibraryQuery, MangaId, MangaSummary, Publication, ReadingState, Result, SortKey,
    Timestamp, text,
};
use sumiya_database::{Connection, types::Value};
use sumiya_diagnostics::Metric;

/// Titles that share something. An empty `key` gathers those that lack it, and comes
/// last. `title` is what the group is called when that is a name; for states and
/// publications it is empty and `key` holds the code.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    pub key: String,
    pub title: String,
    pub ids: Vec<MangaId>,
}

/// `WHERE …` and the values it binds, over `manga m` and `manga_stat t`.
pub(crate) fn filter(db: &Connection, query: &LibraryQuery) -> Result<rules::Filter> {
    let now = Timestamp::now();
    let mut parts: Vec<String> = Vec::new();
    let mut values: Vec<Value> = Vec::new();
    let mut by_hand = false;
    if let Some(id) = query.collection {
        by_hand = rules::collection_rule(db, id)?.is_none();
        let f = rules::compile_collection(db, id, now)?;
        parts.push(f.sql);
        values.extend(f.values);
    }
    // What was put into a collection by hand is shown there, kept or not.
    let scope = if by_hand {
        search::Scope::Any
    } else if query.include_unsaved {
        search::Scope::Opened
    } else {
        search::Scope::Kept
    };
    parts.push(scope.sql().to_owned());
    if let Some(rule) = &query.rule {
        let f = rules::compile(db, rule, now)?;
        parts.push(f.sql);
        values.extend(f.values);
    }
    if !query.text.trim().is_empty() {
        let hits = search::matching(db, &query.text, scope)?;
        parts.push("m.id IN (SELECT value FROM json_each(?))".to_owned());
        values.push(Value::Text(hits));
    }
    Ok(rules::Filter {
        sql: parts.join(" AND "),
        values,
    })
}

/// Pinned titles come first except in a collection ordered by hand.
fn order(query: &LibraryQuery, seed: i64, values: &mut Vec<Value>) -> String {
    let key = match query.sort {
        SortKey::Title => "m.sort_key",
        SortKey::LastRead => "t.visited",
        SortKey::Unread => "t.unread",
        SortKey::Chapters => "t.total",
        SortKey::Author => "m.author COLLATE NOCASE",
        SortKey::Added => "m.added",
        SortKey::Updated => "t.latest",
        SortKey::Rating => "m.rating",
        SortKey::Year => "m.year",
        SortKey::Progress => "1.0*(t.total-t.unread)/nullif(t.total,0)",
        SortKey::Source => "s.name COLLATE NOCASE",
        SortKey::Artist => "m.artist COLLATE NOCASE",
        SortKey::Publication => "nullif(m.publication,0)",
        SortKey::Random => {
            // A different but steady order for every seed.
            values.push(Value::Integer(seed.rem_euclid(1_000_003) + 1));
            "((m.id+7)*48271%2147483647*?)%2147483647"
        }
        SortKey::Manual => match query.collection {
            Some(id) => {
                values.push(Value::Integer(id.0));
                return "ORDER BY (SELECT i.position FROM collection_item i WHERE i.collection=? AND i.manga=m.id),m.id".to_owned();
            }
            None => "m.sort_key",
        },
    };
    let direction = if query.descending { "DESC" } else { "ASC" };
    if query.sort == SortKey::Title {
        return format!("ORDER BY m.pinned DESC,m.sort_key {direction},m.id");
    }
    format!("ORDER BY m.pinned DESC,{key} {direction} NULLS LAST,m.sort_key,m.id")
}

fn summaries(
    db: &Connection,
    filter: rules::Filter,
    order: &str,
    limit: Option<usize>,
) -> Result<Vec<MangaSummary>> {
    let rules::Filter { sql, mut values } = filter;
    let limit = if let Some(limit) = limit {
        values.push(Value::Integer(limit.try_into()?));
        " LIMIT ?"
    } else {
        ""
    };
    let mut list = row::collect_with(
        db,
        &format!(
            "SELECT {} FROM {} WHERE {sql} {order}{limit}",
            row::SUMMARY,
            row::SUMMARY_FROM
        ),
        &values,
        row::summary,
    )?;
    titles::decorate(db, &mut list)?;
    Ok(list)
}

/// Sort titles already at hand into groups, keeping their order inside each one. A
/// title with three genres is in three groups. `categories` gives the reader's order.
pub fn group(list: &[MangaSummary], by: GroupBy, categories: &[String]) -> Vec<Group> {
    if by == GroupBy::None {
        return vec![Group {
            ids: list.iter().map(|m| m.id).collect(),
            ..Group::default()
        }];
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut put = |key: String, title: &str, id: MangaId| {
        let place = *places.entry(key.to_lowercase()).or_insert_with(|| {
            groups.push(Group {
                key,
                title: title.to_owned(),
                ids: Vec::new(),
            });
            groups.len() - 1
        });
        // "A. Uno, a. uno" is one person.
        if groups[place].ids.last() != Some(&id) {
            groups[place].ids.push(id);
        }
    };
    let mut names = |list: &mut dyn Iterator<Item = &str>, id: MangaId| {
        let mut any = false;
        for name in list {
            any = true;
            put(name.to_owned(), name, id);
        }
        if !any {
            put(String::new(), "", id);
        }
    };
    for m in list {
        let one = |s: &'_ Option<String>| s.clone().unwrap_or_default();
        match by {
            GroupBy::None => {}
            GroupBy::Category => names(&mut m.categories.iter().map(String::as_str), m.id),
            GroupBy::Tag => names(&mut m.tags.iter().map(String::as_str), m.id),
            GroupBy::Genre => names(&mut m.genres.iter().map(String::as_str), m.id),
            GroupBy::Author => names(
                &mut row::people(m.author.as_deref().unwrap_or_default()),
                m.id,
            ),
            GroupBy::Language => {
                let language = one(&m.language);
                names(
                    &mut Some(language.as_str())
                        .into_iter()
                        .filter(|l| !l.is_empty()),
                    m.id,
                );
            }
            GroupBy::Year => {
                let year = m.year.map(|y| y.to_string());
                names(&mut year.as_deref().into_iter(), m.id);
            }
            GroupBy::State => {
                let code = m.state.code().to_string();
                put_code(&mut names, &code, m.state == ReadingState::Unset, m.id);
            }
            GroupBy::Publication => {
                let code = m.publication.code().to_string();
                put_code(
                    &mut names,
                    &code,
                    m.publication == Publication::Unknown,
                    m.id,
                );
            }
            GroupBy::Source | GroupBy::Work => {}
        }
    }
    drop(names);
    match by {
        GroupBy::Source => {
            for m in list {
                if m.source.is_local() {
                    put(String::new(), "", m.id);
                } else {
                    put(m.source.to_string(), &m.source_name, m.id);
                }
            }
        }
        GroupBy::Work => {
            for m in list {
                let key = m
                    .work
                    .map_or_else(|| format!("title/{}", m.id), |w| w.to_string());
                put(key, &m.title, m.id);
            }
        }
        _ => {}
    }
    if matches!(by, GroupBy::State | GroupBy::Publication) {
        for g in &mut groups {
            g.title.clear();
        }
    }
    let rank = |g: &Group| match by {
        GroupBy::Category => categories
            .iter()
            .position(|c| c.eq_ignore_ascii_case(&g.key))
            .unwrap_or(usize::MAX),
        GroupBy::State => [2, 1, 4, 3, 5]
            .iter()
            .position(|code| g.key == code.to_string())
            .unwrap_or(usize::MAX),
        _ => 0,
    };
    match by {
        // Works stay where their first edition is.
        GroupBy::Work => {}
        GroupBy::Year => groups.sort_by(|a, b| b.key.cmp(&a.key)),
        _ => groups.sort_by_cached_key(|g| {
            let name = if g.title.is_empty() { &g.key } else { &g.title };
            (
                g.key.is_empty() && by != GroupBy::Source,
                rank(g),
                text::natural_key(&text::fold(name)),
            )
        }),
    }
    groups
}
/// A code groups by its number, and the code for "not known" counts as nothing.
fn put_code(
    names: &mut impl FnMut(&mut dyn Iterator<Item = &str>, MangaId),
    code: &str,
    blank: bool,
    id: MangaId,
) {
    names(&mut Some(code).into_iter().filter(|_| !blank), id);
}

impl Library {
    pub fn summaries(&self, query: &LibraryQuery) -> Result<Vec<MangaSummary>> {
        self.list(query, None)
    }
    /// The first few matches, in the same order as the full shelf.
    pub fn summaries_limit(&self, query: &LibraryQuery, limit: usize) -> Result<Vec<MangaSummary>> {
        self.list(query, Some(limit))
    }
    fn list(&self, query: &LibraryQuery, limit: Option<usize>) -> Result<Vec<MangaSummary>> {
        let _timer = Metric::LibraryQuery.timer();
        let seed = self.0.seed.load(Ordering::Relaxed);
        self.read(|db| {
            let mut f = filter(db, query)?;
            let order = order(query, seed, &mut f.values);
            summaries(db, f, &order, limit)
        })
    }
    /// Only the date matters here; pinning breaks ties.
    pub fn recently_added(&self, limit: usize) -> Result<Vec<MangaSummary>> {
        self.read(|db| {
            summaries(
                db,
                filter(db, &LibraryQuery::default())?,
                "ORDER BY m.added DESC,m.pinned DESC,m.sort_key,m.id",
                Some(limit),
            )
        })
    }
    /// Another order for titles sorted at random.
    pub fn shuffle(&self) {
        self.0.seed.fetch_add(7919, Ordering::Relaxed);
    }
    /// How many titles a question finds, without loading them.
    pub fn count(&self, query: &LibraryQuery) -> Result<u32> {
        self.read(|db| {
            let f = filter(db, query)?;
            let n: i64 = db
                .prepare_cached(&format!(
                    "SELECT count(*) FROM manga m JOIN manga_stat t ON t.manga=m.id WHERE {}",
                    f.sql
                ))?
                .query_row(
                    sumiya_database::rusqlite::params_from_iter(&f.values),
                    |r| r.get(0),
                )?;
            Ok(n.try_into()?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FieldEdit, Mark, testing::*};

    fn titles(list: &[MangaSummary]) -> Vec<&str> {
        list.iter().map(|m| m.title.as_str()).collect()
    }

    #[test]
    fn every_order_is_total_and_puts_blanks_last() {
        let t = Fixture::new();
        t.varied(50);
        let ids = t.all();
        t.lib.set_favorite(&ids, true).unwrap();
        for sort in SortKey::ALL {
            for descending in [false, true] {
                let query = LibraryQuery {
                    sort: *sort,
                    descending,
                    ..LibraryQuery::default()
                };
                let list = t.lib.summaries(&query).unwrap();
                assert_eq!(list.len(), ids.len(), "{sort:?}");
                assert_eq!(list, t.lib.summaries(&query).unwrap(), "{sort:?}");
                let pins = list.iter().take_while(|m| m.pinned).count();
                assert!(pins > 0 && list[pins..].iter().all(|m| !m.pinned));
                let value = |m: &MangaSummary| -> Option<f64> {
                    Some(match sort {
                        SortKey::LastRead => m.counts.visited?.0 as f64,
                        SortKey::Unread => m.counts.unread.into(),
                        SortKey::Chapters => m.counts.total.into(),
                        SortKey::Added => m.added?.0 as f64,
                        SortKey::Updated => m.counts.latest?.0 as f64,
                        SortKey::Rating => m.rating?.into(),
                        SortKey::Year => m.year?.into(),
                        SortKey::Progress => {
                            (m.counts.total > 0).then(|| m.counts.fraction())?.into()
                        }
                        SortKey::Publication => {
                            Some(m.publication.code()).filter(|c| *c > 0)? as f64
                        }
                        _ => 0.,
                    })
                };
                for pair in list[pins..].windows(2) {
                    match (value(&pair[0]), value(&pair[1])) {
                        (Some(a), Some(b)) if descending => assert!(a >= b, "{sort:?}"),
                        (Some(a), Some(b)) => assert!(a <= b, "{sort:?}"),
                        (None, Some(_)) => panic!("{sort:?}: blanks come last"),
                        _ => {}
                    }
                }
            }
        }
        let random = LibraryQuery {
            sort: SortKey::Random,
            ..LibraryQuery::default()
        };
        let before = t.lib.summaries(&random).unwrap();
        t.lib.shuffle();
        assert_ne!(titles(&before), titles(&t.lib.summaries(&random).unwrap()));
    }

    #[test]
    fn articles_and_numbers_in_titles() {
        let t = Fixture::new();
        for (n, title) in ["Volume 10", "The Beast", "volume 9", "Àncora"]
            .iter()
            .enumerate()
        {
            t.title_at(&format!("/{n}"), title, &["1"]);
        }
        assert_eq!(
            titles(&t.lib.summaries(&LibraryQuery::default()).unwrap()),
            ["Àncora", "The Beast", "volume 9", "Volume 10"]
        );
    }

    #[test]
    fn groups_hold_every_title() {
        let t = Fixture::new();
        t.varied(40);
        t.lib.set_favorite(&t.all(), true).unwrap();
        let list = t.lib.summaries(&LibraryQuery::default()).unwrap();
        let categories: Vec<_> = t
            .lib
            .categories()
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        for by in GroupBy::ALL {
            let groups = group(&list, *by, &categories);
            let mut ids: Vec<_> = groups.iter().flat_map(|g| g.ids.clone()).collect();
            ids.sort();
            ids.dedup();
            assert_eq!(ids.len(), t.all().len(), "{by:?}");
            let mut keys: Vec<_> = groups.iter().map(|g| g.key.to_lowercase()).collect();
            keys.sort();
            keys.dedup();
            assert_eq!(keys.len(), groups.len(), "{by:?}");
        }
        let years = group(&list, GroupBy::Year, &[]);
        assert!(years.windows(2).all(|w| w[0].key > w[1].key));
        assert_eq!(years.last().unwrap().key, "");
    }

    #[test]
    fn shelf_search_uses_the_same_visibility_as_the_shelf() {
        let t = Fixture::new();
        let kept = t.title_at("/kept", "Berserk", &["1"]);
        let opened = t.title_at("/opened", "Bersrek", &["1"]);
        t.lib.set_favorite(&[opened], false).unwrap();
        let query = LibraryQuery {
            text: "bersrek".into(),
            ..Default::default()
        };
        // The exact match outside the shelf must not suppress typo correction.
        assert_eq!(t.lib.summaries(&query).unwrap()[0].id, kept);
        let listed = t
            .lib
            .upsert_listing(&info(7, "en"), &[item("/listed", "Unopened")])
            .unwrap()[0];
        let hand = t.lib.create_collection("Hand", "", None).unwrap();
        t.lib.add_to_collection(hand, &[listed]).unwrap();
        for include_unsaved in [false, true] {
            let query = LibraryQuery {
                text: "unopened".into(),
                collection: Some(hand),
                include_unsaved,
                ..Default::default()
            };
            assert_eq!(t.lib.summaries(&query).unwrap()[0].id, listed);
        }
    }

    #[test]
    fn filters_combine() {
        let t = Fixture::new();
        let a = t.title_at("/a", "Alpha Road", &["2", "1"]);
        let b = t.title_at("/b", "Beta Road", &["1"]);
        let c = t.title_at("/c", "Gamma", &["1"]);
        t.lib.set_favorite(&[c], false).unwrap();
        t.lib
            .edit(a, vec![FieldEdit::Genres(vec!["Drama".into()])])
            .unwrap();
        let ids = |q: LibraryQuery| {
            t.lib
                .summaries(&q)
                .unwrap()
                .iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(LibraryQuery {
                text: "road".into(),
                ..Default::default()
            }),
            [a, b]
        );
        let drama = sumiya_core::Rule::is(
            sumiya_core::RuleField::Genre,
            sumiya_core::RuleOp::Is,
            "drama",
        );
        let query = LibraryQuery {
            text: "road".into(),
            rule: Some(drama),
            ..Default::default()
        };
        assert_eq!(t.lib.count(&query).unwrap(), 1);
        assert_eq!(ids(query), [a]);
        assert_eq!(
            ids(LibraryQuery {
                include_unsaved: true,
                ..Default::default()
            }),
            [a, b, c]
        );
        let hand = t.lib.create_collection("Hand", "", None).unwrap();
        t.lib.add_to_collection(hand, &[c, a]).unwrap();
        let query = LibraryQuery {
            collection: Some(hand),
            sort: SortKey::Manual,
            ..Default::default()
        };
        assert_eq!(ids(query), [c, a]);
        let chapters = t.lib.chapters(b).unwrap();
        t.lib.mark(&[chapters[0].id], Mark::Read).unwrap();
        assert_eq!(t.lib.summary(b).unwrap().unwrap().counts.unread, 0);
    }
}
