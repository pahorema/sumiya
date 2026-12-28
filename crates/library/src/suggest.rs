//! What to read next, from what was read most.
use crate::{Library, row, titles};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};
use sumiya_core::{MangaId, MangaSummary, ReadingState, Result, text};

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub title: MangaSummary,
    /// From 0 to 1.
    pub score: f32,
    /// The titles read that speak for it, strongest first.
    pub because: Vec<MangaId>,
    /// Genres and people it shares with them.
    pub shared: Vec<String>,
}

/// Traits of a title: genres and people, folded, with the name to show.
type Traits = HashMap<Rc<str>, Rc<str>>;

impl Library {
    /// Titles of the library not opened yet that resemble those read most.
    pub fn suggestions(&self, limit: usize) -> Result<Vec<Suggestion>> {
        self.read(|db| {
            let mut traits: HashMap<MangaId, Traits> = HashMap::new();
            for (sql, person) in [
                ("SELECT g.manga,g.genre FROM manga_genre g JOIN manga m ON m.id=g.manga WHERE m.favorite=1", false),
                ("SELECT p.manga,p.name FROM manga_person p JOIN manga m ON m.id=p.manga WHERE m.favorite=1", true),
            ] {
                // Thousands of titles share the same few genres and authors. Fold each
                // spelling once, keeping the spelling of the suggested title for display.
                let mut names: HashMap<Rc<str>, Rc<str>> = HashMap::new();
                let mut statement = db.prepare_cached(sql)?;
                let mut rows = statement.query([])?;
                while let Some(row) = rows.next()? {
                    let id = MangaId(row.get(0)?);
                    let raw = row.get_ref(1)?.as_str().map_err(sumiya_database::rusqlite::Error::from)?;
                    let (key, name) = if let Some((name, key)) = names.get_key_value(raw) {
                        (key.clone(), name.clone())
                    } else {
                        let mut folded = text::title_key(raw);
                        if person {
                            folded.insert(0, '@');
                        }
                        let (key, name) = (Rc::<str>::from(folded), Rc::<str>::from(raw));
                        names.insert(name.clone(), key.clone());
                        (key, name)
                    };
                    traits.entry(id).or_default().insert(key, name);
                }
            }
            // Liking a title: time spent, chapters read, and what the reader said of it.
            let read = row::collect(
                db,
                "SELECT m.id,coalesce((SELECT sum(seconds) FROM session WHERE manga=m.id),0),t.total-t.unread,m.rating,
                   m.state,t.visited IS NOT NULL
                 FROM manga m JOIN manga_stat t ON t.manga=m.id WHERE m.favorite=1",
                [],
                |r| {
                    Ok((
                        MangaId(r.get(0)?),
                        r.get::<_, f64>(1)?,
                        r.get::<_, f64>(2)?,
                        r.get::<_, Option<f64>>(3)?,
                        ReadingState::from_code(r.get(4)?),
                        r.get::<_, bool>(5)?,
                    ))
                },
            )?;
            let mut liked: Vec<(MangaId, f32)> = Vec::new();
            let mut fresh: Vec<MangaId> = Vec::new();
            for (id, seconds, chapters, rating, state, opened) in read {
                if !opened && chapters == 0. {
                    if !matches!(state, ReadingState::Dropped | ReadingState::Completed) {
                        fresh.push(id);
                    }
                    continue;
                }
                // The tenth hour says less than the first.
                let interest = (1. + seconds / 600.).ln() + (1. + chapters / 5.).ln();
                let opinion = rating.map_or(1., |r| r / 60.) * if state == ReadingState::Dropped { 0.1 } else { 1. };
                liked.push((id, (interest * opinion) as f32));
            }
            liked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            liked.truncate(60);

            // A trait nearly every title has says nothing.
            let mut spread: HashMap<&str, f32> = HashMap::new();
            for key in traits.values().flat_map(|t| t.keys()) {
                *spread.entry(key).or_default() += 1.;
            }
            let total = traits.len() as f32;
            let weigh = |key: &str| (1. + total / spread.get(key).copied().unwrap_or(1.)).ln() * if key.starts_with('@') { 1.5 } else { 1. };
            let mut taste: HashMap<&str, f32> = HashMap::new();
            for (id, weight) in &liked {
                for key in traits.get(id).into_iter().flat_map(|t| t.keys()) {
                    *taste.entry(key).or_default() += weight * weigh(key);
                }
            }
            let length = |values: &mut dyn Iterator<Item = f32>| values.map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
            let taste_length = length(&mut taste.values().copied());
            let mut scored: Vec<(MangaId, f32)> = fresh
                .into_iter()
                .filter_map(|id| {
                    let own = traits.get(&id)?;
                    let dot: f32 = own.keys().filter_map(|k| Some(taste.get(k.as_ref())? * weigh(k))).sum();
                    let score = dot / (taste_length * length(&mut own.keys().map(|k| weigh(k))));
                    (score > 0.05).then_some((id, score.min(1.)))
                })
                .collect();
            scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            scored.truncate(limit);
            let ids: Vec<MangaId> = scored.iter().map(|(id, _)| *id).collect();
            let summaries = titles::summaries_of(db, &ids)?;
            Ok(summaries
                .into_iter()
                .zip(scored)
                .map(|(title, (id, score))| {
                    let own = &traits[&id];
                    let mut reasons: Vec<(MangaId, f32, HashSet<&str>)> = liked
                        .iter()
                        .filter_map(|(other, weight)| {
                            let common: HashSet<&str> =
                                traits.get(other)?.keys().filter(|k| own.contains_key(*k)).map(AsRef::as_ref).collect();
                            let strength = common.iter().map(|k| weigh(k)).sum::<f32>() * weight;
                            (!common.is_empty()).then_some((*other, strength, common))
                        })
                        .collect();
                    reasons.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
                    reasons.truncate(3);
                    let mut shared: Vec<&str> = reasons.iter().flat_map(|r| r.2.iter().copied()).collect();
                    shared.sort_unstable();
                    shared.dedup();
                    shared.sort_by(|a, b| weigh(b).total_cmp(&weigh(a)));
                    Suggestion {
                        title,
                        score,
                        because: reasons.iter().map(|r| r.0).collect(),
                        shared: shared.into_iter().take(5).map(|k| own[k].to_string()).collect(),
                    }
                })
                .collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FieldEdit, Mark, testing::*};

    #[test]
    fn like_what_was_read() {
        let t = Fixture::new();
        let title = |name: &str, genres: &[&str], author: &str| {
            let id = t.title_at(&format!("/{name}"), name, &["2", "1"]);
            let genres = genres.iter().map(|g| (*g).to_owned()).collect();
            t.lib
                .edit(
                    id,
                    vec![
                        FieldEdit::Genres(genres),
                        FieldEdit::Author(Some(author.into())),
                    ],
                )
                .unwrap();
            id
        };
        assert!(t.lib.suggestions(5).unwrap().is_empty());
        let read = title("Read", &["Samurai", "Drama", "Manga"], "Anna");
        let near = title("Near", &["samurai", "Manga"], "Bo");
        let author = title("Same author", &["Sport", "Manga"], "Anna");
        let far = title("Far", &["Cooking", "Manga"], "Carl");
        let dropped = title("Dropped", &["Samurai", "Drama", "Manga"], "Anna");
        // A person and a genre of the same name are not a shared interest.
        let unrelated = title("Other", &["Anna"], "Drama");
        t.lib.set_state(&[dropped], ReadingState::Dropped).unwrap();
        let c = t.lib.chapters(read).unwrap();
        t.lib.mark(&[c[0].id, c[1].id], Mark::Read).unwrap();
        let list = t.lib.suggestions(5).unwrap();
        let ids: Vec<_> = list.iter().map(|s| s.title.id).collect();
        assert!(!ids.contains(&unrelated));
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[2], far);
        assert!(ids[..2].contains(&near) && ids[..2].contains(&author));
        assert!(list.windows(2).all(|w| w[0].score >= w[1].score));
        assert_eq!(list[0].because, [read]);
        assert!(
            list.iter()
                .find(|s| s.title.id == near)
                .unwrap()
                .shared
                .contains(&"samurai".to_owned())
        );
    }
}
