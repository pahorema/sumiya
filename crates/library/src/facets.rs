//! What the filter menus offer: every value in use, with how many titles have it.
use crate::{Library, row};
use sumiya_core::Result;
use sumiya_database::Connection;

/// One choice of a filter menu. `value` goes into a rule; `label` is for reading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facet {
    pub value: String,
    pub label: String,
    pub count: u32,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facets {
    /// Most frequent first.
    pub genres: Vec<Facet>,
    pub authors: Vec<Facet>,
    pub artists: Vec<Facet>,
    pub scanlators: Vec<Facet>,
    pub languages: Vec<Facet>,
    pub sources: Vec<Facet>,
    /// Newest first.
    pub years: Vec<Facet>,
    /// Codes, as rules want them.
    pub states: Vec<Facet>,
    pub publications: Vec<Facet>,
    pub kinds: Vec<Facet>,
}

/// How many people or groups a menu lists at most.
const NAMES: i64 = 500;

fn load(db: &Connection, sql: &str) -> Result<Vec<Facet>> {
    row::collect(db, sql, [], |r| {
        let value = match r.get_ref(0)? {
            sumiya_database::types::ValueRef::Integer(n) => n.to_string(),
            _ => r.get::<_, String>(0)?,
        };
        Ok(Facet {
            label: r
                .get::<_, Option<String>>(1)?
                .unwrap_or_else(|| value.clone()),
            value,
            count: r.get(2)?,
        })
    })
}

/// The language rule for `pt` also finds `pt-BR`. A parent sorts before every
/// variant, so each exact count can be added to all its listed parents once.
fn languages(db: &Connection) -> Result<Vec<Facet>> {
    let mut list = load(
        db,
        "SELECT min(language),NULL,count(*) FROM manga WHERE favorite=1 AND language IS NOT NULL
         GROUP BY language COLLATE NOCASE ORDER BY language COLLATE NOCASE",
    )?;
    let mut places = std::collections::HashMap::<String, usize>::new();
    for i in 0..list.len() {
        let key = list[i].value.to_ascii_lowercase();
        let count = list[i].count;
        for (end, _) in key.match_indices('-') {
            if let Some(&parent) = places.get(&key[..end]) {
                list[parent].count += count;
            }
        }
        places.insert(key, i);
    }
    list.sort_unstable_by(|a, b| b.count.cmp(&a.count).then(a.value.cmp(&b.value)));
    Ok(list)
}

impl Library {
    pub fn facets(&self) -> Result<Facets> {
        self.read(|db| {
            let column = |column: &str, order: &str| {
                load(
                    db,
                    &format!(
                        "SELECT {column},NULL,count(*) AS n FROM manga WHERE favorite=1 AND {column} IS NOT NULL
                         GROUP BY {column} ORDER BY {order}"
                    ),
                )
            };
            let people = |role: u8| {
                load(
                    db,
                    &format!(
                        "SELECT min(p.name),NULL,count(*) AS n FROM manga_person p JOIN manga m ON m.id=p.manga
                         WHERE m.favorite=1 AND p.role={role} GROUP BY p.name ORDER BY n DESC,p.name LIMIT {NAMES}"
                    ),
                )
            };
            Ok(Facets {
                genres: load(
                    db,
                    "SELECT min(g.genre),NULL,count(*) AS n FROM manga_genre g JOIN manga m ON m.id=g.manga
                     WHERE m.favorite=1 GROUP BY g.genre ORDER BY n DESC,g.genre",
                )?,
                authors: people(0)?,
                artists: people(1)?,
                // Probe favorites once per distinct pair, without building a
                // temporary index of all pairs keyed by title for a join.
                scanlators: load(
                    db,
                    &format!(
                        "SELECT name,NULL,count(*) AS n FROM (SELECT DISTINCT scanlator COLLATE NOCASE AS name,manga FROM chapter
                         WHERE scanlator IS NOT NULL AND NOT hidden) AS pairs
                         WHERE EXISTS(SELECT 1 FROM manga m WHERE m.id=pairs.manga AND m.favorite=1)
                         GROUP BY name ORDER BY n DESC,name LIMIT {NAMES}"
                    ),
                )?,
                languages: languages(db)?,
                sources: load(
                    db,
                    "SELECT m.source,coalesce(s.name,''),count(*) AS n FROM manga m LEFT JOIN source s ON s.id=m.source
                     WHERE m.favorite=1 GROUP BY m.source ORDER BY n DESC,s.name",
                )?,
                years: column("year", "year DESC")?,
                states: column("state", "state")?,
                publications: column("publication", "publication")?,
                kinds: column("kind", "kind")?,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::*;
    use std::collections::HashMap;
    use sumiya_core::{LibraryQuery, Rule, RuleField, RuleOp};

    #[test]
    fn counts_are_those_the_filter_finds() {
        let t = Fixture::new();
        t.varied(40);
        let facets = t.lib.facets().unwrap();
        let mut used = HashMap::new();
        for (field, list) in [
            (RuleField::Genre, &facets.genres),
            (RuleField::Author, &facets.authors),
            (RuleField::Artist, &facets.artists),
            (RuleField::Scanlator, &facets.scanlators),
            (RuleField::Language, &facets.languages),
            (RuleField::Source, &facets.sources),
            (RuleField::Year, &facets.years),
            (RuleField::State, &facets.states),
            (RuleField::Publication, &facets.publications),
            (RuleField::Kind, &facets.kinds),
        ] {
            for facet in list {
                // Zero is the code for "not known", which rules call empty.
                let op = if facet.value == "0" && field != RuleField::Source {
                    RuleOp::Empty
                } else {
                    RuleOp::Is
                };
                let rule = Rule::is(field, op, facet.value.as_str());
                let query = LibraryQuery {
                    rule: Some(rule),
                    ..LibraryQuery::default()
                };
                assert_eq!(
                    t.lib.count(&query).unwrap(),
                    facet.count,
                    "{field:?} {facet:?}"
                );
                *used.entry(format!("{field:?}")).or_insert(0) += 1;
            }
        }
        assert_eq!(used.len(), 10);
    }

    #[test]
    fn scanlator_filters_and_counts_follow_visibility_per_title() {
        let t = Fixture::new();
        let a = t.title_at("/a", "A", &["2", "1"]);
        let b = t.title_at("/b", "B", &["1"]);
        t.lib
            .database()
            .write(|tx| {
                tx.execute("UPDATE chapter SET scanlator='Moon Group'", [])?;
                Ok(())
            })
            .unwrap();
        let count = |op, value: &str| {
            t.lib
                .count(&LibraryQuery {
                    rule: Some(Rule::is(RuleField::Scanlator, op, value)),
                    ..Default::default()
                })
                .unwrap()
        };
        t.lib.hide_group(a, "Moon Group", true).unwrap();
        assert_eq!(t.lib.facets().unwrap().scanlators[0].count, 1);
        assert_eq!(count(RuleOp::Is, "moon group"), 1);
        assert_eq!(count(RuleOp::Contains, "Moon"), 1);
        assert_eq!(count(RuleOp::Empty, ""), 1);
        t.lib.hide_group(b, "Moon Group", true).unwrap();
        assert!(t.lib.facets().unwrap().scanlators.is_empty());
        assert_eq!(count(RuleOp::Is, "moon group"), 0);
        t.lib.hide_group(a, "Moon Group", false).unwrap();
        assert_eq!(t.lib.facets().unwrap().scanlators[0].count, 1);
    }
}
