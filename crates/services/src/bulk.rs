//! Changes to many titles or chapters at once, each with the way back. An [`Undo`] holds
//! what was there before, not the opposite action: progress inside a chapter, the date a
//! title was added and the place in a collection come back as they were.
use crate::App;
use std::{collections::BTreeMap, sync::Arc};
use sumiya_core::{
    ChapterId, CollectionId, Event, MangaId, MarkId, PageMark, ReadingState, Result, TagId,
};
use sumiya_database::params;
use sumiya_library::{Library, Mark};

type Back = dyn Fn(&Library) -> Result<()> + Send + Sync;

/// Puts back what a change replaced.
#[derive(Clone)]
pub struct Undo(Arc<Back>);
impl Undo {
    pub fn new(back: impl Fn(&Library) -> Result<()> + Send + Sync + 'static) -> Self {
        Self(Arc::new(back))
    }
}
impl std::fmt::Debug for Undo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Undo")
    }
}

/// What can be done to a selection of titles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    State(ReadingState),
    Rating(Option<u8>),
    Pinned(bool),
    /// In the library or out of it.
    Kept(bool),
    Category(String, bool),
    Tag(TagId, bool),
    /// Only for collections filled by hand.
    Collection(CollectionId, bool),
    /// Every chapter.
    Read(bool),
}

/// Titles by the value they had.
fn by_value<T: Ord>(pairs: impl IntoIterator<Item = (MangaId, T)>) -> Vec<(T, Vec<MangaId>)> {
    let mut groups: BTreeMap<T, Vec<MangaId>> = BTreeMap::new();
    for (id, value) in pairs {
        groups.entry(value).or_default().push(id);
    }
    groups.into_iter().collect()
}

#[derive(Clone, Copy)]
struct Before {
    chapter: ChapterId,
    manga: MangaId,
    finished: bool,
    progress: u32,
    offset: f64,
    bookmark: bool,
}
fn ids_json(ids: impl Iterator<Item = i64>) -> String {
    let list: Vec<String> = ids.map(|id| id.to_string()).collect();
    format!("[{}]", list.join(","))
}
/// The chapters of these titles, or these chapters, as they are now.
fn chapters_now(library: &Library, column: &str, ids: String) -> Result<Vec<Before>> {
    library.flush_progress()?;
    library.database().read(|db| {
        let mut stmt = db.prepare_cached(&format!(
            "SELECT id,manga,finished,progress,offset,bookmark FROM chapter WHERE {column} IN (SELECT value FROM json_each(?))"
        ))?;
        let rows = stmt.query_map([ids], |r| {
            Ok(Before {
                chapter: ChapterId(r.get(0)?),
                manga: MangaId(r.get(1)?),
                finished: r.get(2)?,
                progress: r.get(3)?,
                offset: r.get(4)?,
                bookmark: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    })
}
fn put_chapters_back(library: &Library, list: &[Before]) -> Result<()> {
    library.flush_progress()?;
    library.database().write(|tx| {
        let mut stmt = tx.prepare_cached(
            "UPDATE chapter SET finished=?,progress=?,offset=?,bookmark=? WHERE id=?",
        )?;
        for c in list {
            stmt.execute(params![
                c.finished,
                c.progress,
                c.offset,
                c.bookmark,
                c.chapter.0
            ])?;
        }
        Ok(())
    })?;
    let mut titles: BTreeMap<MangaId, Vec<ChapterId>> = BTreeMap::new();
    for c in list {
        titles.entry(c.manga).or_default().push(c.chapter);
    }
    let ids = titles.keys().copied().collect();
    for (manga, chapters) in titles {
        library.exec().emit(Event::Chapters(manga, chapters));
    }
    library.exec().emit(Event::Manga(ids));
    Ok(())
}
fn states(library: &Library, ids: &[MangaId]) -> Result<Vec<(ReadingState, Vec<MangaId>)>> {
    Ok(by_value(
        library
            .summaries_of(ids)?
            .into_iter()
            .map(|m| (m.id, m.state)),
    ))
}

fn change(library: &Library, ids: Vec<MangaId>, change: Change) -> Result<Undo> {
    Ok(match change {
        Change::State(state) => {
            let old = states(library, &ids)?;
            library.set_state(&ids, state)?;
            Undo::new(move |l| {
                old.iter()
                    .try_for_each(|(state, ids)| l.set_state(ids, *state))
            })
        }
        Change::Rating(rating) => {
            let old = by_value(
                library
                    .summaries_of(&ids)?
                    .into_iter()
                    .map(|m| (m.id, m.rating)),
            );
            library.set_rating(&ids, rating)?;
            Undo::new(move |l| {
                old.iter()
                    .try_for_each(|(rating, ids)| l.set_rating(ids, *rating))
            })
        }
        Change::Pinned(pinned) => {
            let old: Vec<MangaId> = library
                .summaries_of(&ids)?
                .into_iter()
                .filter(|m| m.pinned != pinned)
                .map(|m| m.id)
                .collect();
            library.set_pinned(&ids, pinned)?;
            Undo::new(move |l| l.set_pinned(&old, !pinned))
        }
        Change::Kept(kept) => {
            let old: Vec<_> = library
                .summaries_of(&ids)?
                .into_iter()
                .filter(|m| m.favorite != kept)
                .collect();
            library.set_favorite(&ids, kept)?;
            let changed: Vec<MangaId> = old.iter().map(|m| m.id).collect();
            let added: Vec<_> = old.iter().filter_map(|m| Some((m.id, m.added?))).collect();
            Undo::new(move |l| {
                l.set_favorite(&changed, !kept)?;
                // Coming back is not the same as being new.
                l.database().write(|tx| {
                    let mut stmt = tx.prepare_cached("UPDATE manga SET added=? WHERE id=?")?;
                    for (id, at) in &added {
                        stmt.execute([at.0, id.0])?;
                    }
                    Ok(())
                })?;
                l.exec().emit(Event::Library);
                Ok(())
            })
        }
        Change::Category(name, member) => {
            let changed: Vec<MangaId> = library
                .summaries_of(&ids)?
                .into_iter()
                .filter(|m| m.categories.iter().any(|c| c.eq_ignore_ascii_case(&name)) != member)
                .map(|m| m.id)
                .collect();
            library.set_category(&changed, &name, member)?;
            Undo::new(move |l| l.set_category(&changed, &name, !member))
        }
        Change::Tag(tag, on) => {
            let name = library
                .tags()?
                .into_iter()
                .find(|t| t.id == tag)
                .map(|t| t.name)
                .unwrap_or_default();
            let changed: Vec<MangaId> = library
                .summaries_of(&ids)?
                .into_iter()
                .filter(|m| m.tags.iter().any(|t| t.eq_ignore_ascii_case(&name)) != on)
                .map(|m| m.id)
                .collect();
            library.set_tag(&changed, tag, on)?;
            Undo::new(move |l| l.set_tag(&changed, tag, !on))
        }
        Change::Collection(id, member) => {
            let old = members(library, id)?;
            let changed: Vec<MangaId> = ids
                .into_iter()
                .filter(|m| old.contains(m) != member)
                .collect();
            if member {
                library.add_to_collection(id, &changed)?;
            } else {
                library.remove_from_collection(id, &changed)?;
            }
            Undo::new(move |l| {
                if member {
                    l.remove_from_collection(id, &changed)
                } else {
                    l.add_to_collection(id, &changed)?;
                    l.reorder_collection(id, &old)
                }
            })
        }
        Change::Read(read) => {
            let old: Vec<Before> =
                chapters_now(library, "manga", ids_json(ids.iter().map(|id| id.0)))?
                    .into_iter()
                    .filter(|c| {
                        if read {
                            !c.finished
                        } else {
                            c.finished || c.progress > 0
                        }
                    })
                    .collect();
            let states = states(library, &ids)?;
            library.mark_titles(&ids, read)?;
            Undo::new(move |l| {
                put_chapters_back(l, &old)?;
                states
                    .iter()
                    .try_for_each(|(state, ids)| l.set_state(ids, *state))
            })
        }
    })
}

/// The titles of a collection filled by hand, in their order.
fn members(library: &Library, id: CollectionId) -> Result<Vec<MangaId>> {
    library.database().read(|db| {
        let mut stmt = db.prepare_cached(
            "SELECT manga FROM collection_item WHERE collection=? ORDER BY position,manga",
        )?;
        let rows = stmt.query_map([id.0], |r| r.get(0).map(MangaId))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    })
}

impl App {
    pub async fn change_titles(&self, ids: Vec<MangaId>, what: Change) -> Result<Undo> {
        self.query(move |library| change(library, ids, what)).await
    }
    /// How many chapters changed, and the way back.
    pub async fn mark_chapters(&self, ids: Vec<ChapterId>, mark: Mark) -> Result<(u32, Undo)> {
        self.query(move |library| {
            let mut titles: Vec<MangaId> =
                chapters_now(library, "id", ids_json(ids.iter().map(|id| id.0)))?
                    .iter()
                    .map(|c| c.manga)
                    .collect();
            titles.sort_unstable();
            titles.dedup();
            let mut old = chapters_now(library, "manga", ids_json(titles.iter().map(|id| id.0)))?;
            let states = states(library, &titles)?;
            let changed: std::collections::HashSet<ChapterId> =
                library.mark(&ids, mark)?.into_iter().collect();
            old.retain(|c| changed.contains(&c.chapter));
            let undo = Undo::new(move |l| {
                put_chapters_back(l, &old)?;
                states
                    .iter()
                    .try_for_each(|(state, ids)| l.set_state(ids, *state))
            });
            Ok((changed.len() as u32, undo))
        })
        .await
    }
    pub async fn undo(&self, undo: Undo) -> Result<()> {
        self.query(move |library| (undo.0)(library)).await
    }

    pub async fn delete_category(&self, name: String) -> Result<Undo> {
        self.query(move |library| {
            let order: Vec<String> = library.categories()?.into_iter().map(|c| c.name).collect();
            let titles = library.database().read(|db| {
                let mut stmt =
                    db.prepare_cached("SELECT manga FROM membership WHERE name=? COLLATE NOCASE")?;
                let rows = stmt.query_map([&name], |r| r.get(0).map(MangaId))?;
                Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
            })?;
            library.delete_category(&name)?;
            Ok(Undo::new(move |l| {
                l.create_category(&name)?;
                l.set_category(&titles, &name, true)?;
                l.reorder_categories(&order)
            }))
        })
        .await
    }
    pub async fn delete_tag(&self, id: TagId) -> Result<Undo> {
        self.query(move |library| {
            let tag = library.tags()?.into_iter().find(|t| t.id == id);
            let titles = library.database().read(|db| {
                let mut stmt = db.prepare_cached("SELECT manga FROM manga_tag WHERE tag=?")?;
                let rows = stmt.query_map([id.0], |r| r.get(0).map(MangaId))?;
                Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
            })?;
            library.delete_tag(id)?;
            Ok(Undo::new(move |l| {
                let Some(tag) = &tag else { return Ok(()) };
                let id = l.create_tag(&tag.name, tag.color)?;
                l.set_tag(&titles, id, true)
            }))
        })
        .await
    }
    pub async fn delete_collection(&self, id: CollectionId) -> Result<Undo> {
        self.query(move |library| {
            let all = library.collections()?;
            let order: Vec<CollectionId> = all.iter().map(|c| c.id).collect();
            let old = all.into_iter().find(|c| c.id == id);
            let titles = members(library, id)?;
            library.delete_collection(id)?;
            Ok(Undo::new(move |l| {
                let Some(old) = &old else { return Ok(()) };
                let new = l.create_collection(&old.name, &old.description, old.rule.clone())?;
                // The same one, not another with its name: pages open on it go on working.
                l.database().write(|tx| {
                    tx.execute("UPDATE collection SET id=? WHERE id=?", [id.0, new.0])?;
                    Ok(())
                })?;
                if old.rule.is_none() {
                    l.add_to_collection(id, &titles)?;
                }
                l.reorder_collections(&order)
            }))
        })
        .await
    }
    pub async fn remove_marks(&self, marks: Vec<PageMark>) -> Result<Undo> {
        self.query(move |library| {
            for mark in &marks {
                library.remove_page_mark(mark.id)?;
            }
            Ok(Undo::new(move |l| {
                for mark in &marks {
                    let id: MarkId =
                        l.add_page_mark(mark.chapter, mark.page, mark.kind, &mark.note)?;
                    l.database().write(|tx| {
                        tx.execute(
                            "UPDATE page_mark SET created=? WHERE id=?",
                            [mark.created.0, id.0],
                        )?;
                        Ok(())
                    })?;
                }
                Ok(())
            }))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;
    use sumiya_core::{MarkKind, Rule, RuleField, RuleOp};
    use sumiya_library::Progress;

    type Look = (
        Vec<sumiya_core::MangaSummary>,
        Vec<Vec<sumiya_core::Chapter>>,
    );
    fn look(b: &Bench) -> Look {
        let library = b.app.library();
        let mut titles = library.summaries_of(&b.titles).unwrap();
        titles.iter_mut().for_each(|m| m.categories.sort());
        (
            titles,
            b.titles
                .iter()
                .map(|id| library.chapters(*id).unwrap())
                .collect(),
        )
    }

    #[test]
    fn every_change_can_be_taken_back() {
        let b = Bench::new(6);
        let library = b.app.library();
        let ids = b.titles.clone();
        // Not all alike to begin with.
        library.set_state(&ids[..2], ReadingState::Paused).unwrap();
        library.set_rating(&ids[1..3], Some(70)).unwrap();
        library.set_pinned(&ids[..1], true).unwrap();
        library.set_category(&ids[2..4], "Weekend", true).unwrap();
        let tag = library.create_tag("Gift", Some(0xff0000)).unwrap();
        library.set_tag(&ids[..3], tag, true).unwrap();
        let hand = library.create_collection("Hand", "", None).unwrap();
        library
            .add_to_collection(hand, &[ids[3], ids[1], ids[2]])
            .unwrap();
        library.set_favorite(&ids[5..], false).unwrap();
        let chapters = library.chapters(ids[0]).unwrap();
        library.mark(&[chapters[3].id], Mark::Read).unwrap();
        library.progress(Progress {
            chapter: chapters[2].id,
            page: 3,
            offset: 0.25,
            pages: 20,
        });
        library.flush_progress().unwrap();

        let before = look(&b);
        let place = members(library, hand).unwrap();
        for what in [
            Change::State(ReadingState::Dropped),
            Change::Rating(None),
            Change::Rating(Some(100)),
            Change::Pinned(true),
            Change::Pinned(false),
            Change::Kept(false),
            Change::Kept(true),
            Change::Category("Weekend".into(), true),
            Change::Category("weekend".into(), false),
            Change::Category("Brand new".into(), true),
            Change::Tag(tag, true),
            Change::Tag(tag, false),
            Change::Collection(hand, true),
            Change::Collection(hand, false),
            Change::Read(true),
            Change::Read(false),
        ] {
            let undo = b
                .run(b.app.change_titles(ids.clone(), what.clone()))
                .unwrap();
            let changed = (look(&b), members(library, hand).unwrap());
            assert_ne!(
                changed,
                (before.clone(), place.clone()),
                "{what:?} did nothing"
            );
            b.run(b.app.undo(undo)).unwrap();
            assert_eq!(look(&b), before, "{what:?}");
            assert_eq!(members(library, hand).unwrap(), place, "{what:?}");
        }
        for (list, mark) in [
            (vec![chapters[1].id], Mark::Previous),
            (chapters.iter().map(|c| c.id).collect(), Mark::Unread),
            (vec![chapters[0].id], Mark::Bookmark),
        ] {
            let (count, undo) = b.run(b.app.mark_chapters(list, mark)).unwrap();
            assert!(count > 0, "{mark:?}");
            b.run(b.app.undo(undo)).unwrap();
            assert_eq!(look(&b), before, "{mark:?}");
        }
    }

    #[test]
    fn deleted_groups_come_back_with_their_titles() {
        let b = Bench::new(4);
        let library = b.app.library();
        for name in ["One", "Two", "Three"] {
            library.create_category(name).unwrap();
        }
        library.set_category(&b.titles[1..3], "Two", true).unwrap();
        let tag = library.create_tag("Gift", Some(0x112233)).unwrap();
        library.set_tag(&b.titles[..2], tag, true).unwrap();
        let first = library.create_collection("First", "Words", None).unwrap();
        library
            .add_to_collection(first, &[b.titles[2], b.titles[0]])
            .unwrap();
        let smart = library
            .create_collection(
                "Smart",
                "",
                Some(Rule::is(RuleField::Unread, RuleOp::AtLeast, 1)),
            )
            .unwrap();
        let page = library.chapters(b.titles[0]).unwrap()[0].id;
        library
            .add_page_mark(page, 2, MarkKind::Favourite, "Look")
            .unwrap();
        let all = || {
            let shown = |mut c: sumiya_core::Collection| {
                c.id = CollectionId(0);
                (c.position, c.rule.is_some(), c.name, c.description, c.count)
            };
            let marks = library.page_marks(None, None).unwrap();
            (
                library.categories().unwrap(),
                library
                    .tags()
                    .unwrap()
                    .into_iter()
                    .map(|t| (t.name, t.color, t.count))
                    .collect::<Vec<_>>(),
                library
                    .collections()
                    .unwrap()
                    .into_iter()
                    .map(shown)
                    .collect::<Vec<_>>(),
                marks
                    .into_iter()
                    .map(|m| (m.chapter, m.page, m.kind, m.note, m.created))
                    .collect::<Vec<_>>(),
                look(&b),
            )
        };
        let before = all();
        let marks = library.page_marks(None, None).unwrap();
        let undos = [
            b.run(b.app.delete_category("Two".into())),
            b.run(b.app.delete_tag(tag)),
            b.run(b.app.delete_collection(first)),
            b.run(b.app.delete_collection(smart)),
            b.run(b.app.remove_marks(marks)),
        ];
        // The last thing done is the first to be taken back.
        for undo in undos.into_iter().rev() {
            assert_ne!(all(), before);
            b.run(b.app.undo(undo.unwrap())).unwrap();
        }
        assert_eq!(all(), before);
    }
}
