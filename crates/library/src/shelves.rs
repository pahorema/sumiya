//! Categories, tags and collections.
use crate::{
    Library,
    row::{self, bury, clip, unbury},
    rules,
};
use std::collections::HashSet;
use sumiya_core::{
    Category, Collection, CollectionId, Error, ErrorKind, Event, MangaId, Result, Rule, RuleField,
    RuleOp, Tag, TagId, Timestamp,
};
use sumiya_database::{Connection, OptionalExtension, params};

const NAME: usize = 100;

fn name(raw: &str) -> Result<String> {
    clip(raw, NAME)
        .ok_or_else(|| Error::new(ErrorKind::Invalid, "a name is needed").key("error-name-empty"))
}
fn taken(name: &str) -> impl Fn(Error) -> Error {
    let name = name.to_owned();
    move |e| match e.kind() {
        ErrorKind::Conflict => e.key("error-name-taken").arg("name", &name),
        _ => e,
    }
}

impl Library {
    pub fn categories(&self) -> Result<Vec<Category>> {
        self.0.db.read(|db| {
            row::collect(
                db,
                "SELECT c.name,c.position,count(m.id) FROM category c LEFT JOIN membership b ON b.name=c.name
                 LEFT JOIN manga m ON m.id=b.manga AND m.favorite GROUP BY c.name ORDER BY c.position,c.name",
                [],
                |r| Ok(Category { name: r.get(0)?, position: r.get(1)?, count: r.get(2)? }),
            )
        })
    }
    pub fn create_category(&self, raw: &str) -> Result<String> {
        let name = name(raw)?;
        self.write(|tx| {
            row::execute(
                tx,
                "INSERT INTO category(name,position) SELECT ?,coalesce(max(position)+1,0) FROM category",
                &[&name],
            )
            .map_err(taken(&name))?;
            unbury(tx, "category", &name)
        })?;
        self.emit(Event::Categories);
        Ok(name)
    }
    pub fn rename_category(&self, from: &str, to: &str) -> Result<()> {
        let to = name(to)?;
        let collections = self.write(|tx| {
            // The two updates only agree with each other once both are done.
            tx.execute_batch("PRAGMA defer_foreign_keys=ON")?;
            let done = row::execute(
                tx,
                "UPDATE category SET name=?2 WHERE name=?1",
                &[&from, &to],
            )
            .map_err(taken(&to))?;
            sumiya_core::ensure!(done == 1, NotFound, "category {from}");
            row::execute(
                tx,
                "UPDATE membership SET name=?2 WHERE name=?1",
                &[&from, &to],
            )?;
            if !from.eq_ignore_ascii_case(&to) {
                bury(tx, "category", from)?;
            }
            unbury(tx, "category", &to)?;
            row::execute(
                tx,
                "UPDATE manga SET modified=CAST(unixepoch('subsec')*1000 AS INTEGER)
                 WHERE id IN (SELECT manga FROM membership WHERE name=?)",
                &[&to],
            )?;
            rename_in_rules(tx, RuleField::Category, from, &to)
        })?;
        self.emit(Event::Categories);
        if collections {
            self.emit(Event::Collections);
        }
        self.emit(Event::Library);
        Ok(())
    }
    pub fn delete_category(&self, name: &str) -> Result<()> {
        let done = self.write(|tx| {
            let done = row::execute(tx, "DELETE FROM category WHERE name=?", &[&name])?;
            if done > 0 {
                bury(tx, "category", name)?;
            }
            Ok(done)
        })?;
        if done > 0 {
            self.emit(Event::Categories);
            self.emit(Event::Library);
        }
        Ok(())
    }
    /// Names in their new order. Categories left out follow in the order they had.
    pub fn reorder_categories(&self, names: &[String]) -> Result<()> {
        self.write(|tx| {
            let mut rest: Vec<String> = row::collect(
                tx,
                "SELECT name FROM category ORDER BY position,name",
                [],
                |r| r.get(0),
            )?;
            rest.retain(|n| !names.iter().any(|m| m.eq_ignore_ascii_case(n)));
            for (position, name) in names.iter().chain(&rest).enumerate() {
                row::execute(
                    tx,
                    "UPDATE category SET position=? WHERE name=?",
                    &[&(position as i64), name],
                )?;
            }
            Ok(())
        })?;
        self.emit(Event::Categories);
        Ok(())
    }
    /// Put titles into a category, creating it when needed, or take them out.
    pub fn set_category(&self, ids: &[MangaId], category: &str, member: bool) -> Result<()> {
        let name = name(category)?;
        let mut created = false;
        self.write(|tx| {
            let ids = row::manga_ids(ids);
            if member {
                created = row::execute(
                    tx,
                    "INSERT OR IGNORE INTO category(name,position) SELECT ?,coalesce(max(position)+1,0) FROM category",
                    &[&name],
                )? > 0;
                if created {
                    unbury(tx, "category", &name)?;
                }
                row::execute(
                    tx,
                    "INSERT OR IGNORE INTO membership(manga,name) SELECT value,(SELECT name FROM category WHERE name=?1)
                     FROM json_each(?2)",
                    &[&name, &ids],
                )?;
            } else {
                row::execute(
                    tx,
                    "DELETE FROM membership WHERE name=? AND manga IN (SELECT value FROM json_each(?))",
                    &[&name, &ids],
                )?;
            }
            touch(tx, &ids)
        })?;
        self.emit(Event::Categories);
        self.changed(ids.to_vec());
        Ok(())
    }
    /// Give one title exactly these categories.
    pub fn set_categories(&self, id: MangaId, names: &[String]) -> Result<()> {
        self.write(|tx| {
            row::execute(tx, "DELETE FROM membership WHERE manga=?", &[&id.0])?;
            for raw in names {
                let name = name(raw)?;
                if row::execute(
                    tx,
                    "INSERT OR IGNORE INTO category(name,position) SELECT ?,coalesce(max(position)+1,0) FROM category",
                    &[&name],
                )? > 0
                {
                    unbury(tx, "category", &name)?;
                }
                row::execute(
                    tx,
                    "INSERT OR IGNORE INTO membership(manga,name) SELECT ?,name FROM category WHERE name=?",
                    &[&id.0, &name],
                )?;
            }
            touch(tx, &row::manga_ids(&[id]))
        })?;
        self.emit(Event::Categories);
        self.changed(vec![id]);
        Ok(())
    }

    pub fn tags(&self) -> Result<Vec<Tag>> {
        self.0.db.read(|db| {
            row::collect(
                db,
                "SELECT t.id,t.name,t.color,count(m.id) FROM tag t LEFT JOIN manga_tag b ON b.tag=t.id
                 LEFT JOIN manga m ON m.id=b.manga AND m.favorite GROUP BY t.id ORDER BY t.name",
                [],
                |r| Ok(Tag { id: TagId(r.get(0)?), name: r.get(1)?, color: r.get(2)?, count: r.get(3)? }),
            )
        })
    }
    /// Create a tag, or find the one that has this name already.
    pub fn create_tag(&self, raw: &str, color: Option<u32>) -> Result<TagId> {
        let name = name(raw)?;
        let id = self.write(|tx| {
            row::execute(
                tx,
                "INSERT OR IGNORE INTO tag(name,color) VALUES(?,?)",
                &[&name, &color],
            )?;
            unbury(tx, "tag", &name)?;
            Ok(tx
                .prepare_cached("SELECT id FROM tag WHERE name=?")?
                .query_row([&name], |r| r.get(0).map(TagId))?)
        })?;
        self.emit(Event::Categories);
        Ok(id)
    }
    pub fn edit_tag(&self, id: TagId, raw: &str, color: Option<u32>) -> Result<()> {
        let name = name(raw)?;
        let (titles, collections) = self.write(|tx| {
            let old: String = tx
                .prepare_cached("SELECT name FROM tag WHERE id=?")?
                .query_row([id.0], |r| r.get(0))?;
            row::execute(
                tx,
                "UPDATE tag SET name=?,color=? WHERE id=?",
                &[&name, &color, &id.0],
            )
            .map_err(taken(&name))?;
            if !old.eq_ignore_ascii_case(&name) {
                bury(tx, "tag", &old)?;
            }
            unbury(tx, "tag", &name)?;
            let titles = tagged(tx, id)?;
            if old == name {
                return Ok((titles, false));
            }
            touch(tx, &row::manga_ids(&titles))?;
            Ok((titles, rename_in_rules(tx, RuleField::Tag, &old, &name)?))
        })?;
        self.emit(Event::Categories);
        if collections {
            self.emit(Event::Collections);
        }
        self.changed(titles);
        Ok(())
    }
    pub fn delete_tag(&self, id: TagId) -> Result<()> {
        let titles = self.write(|tx| {
            let titles = tagged(tx, id)?;
            let name: Option<String> = tx
                .prepare_cached("DELETE FROM tag WHERE id=? RETURNING name")?
                .query_map([id.0], |r| r.get(0))?
                .next()
                .transpose()?;
            if let Some(name) = name {
                bury(tx, "tag", &name)?;
            }
            Ok(titles)
        })?;
        self.emit(Event::Categories);
        self.changed(titles);
        Ok(())
    }
    pub fn set_tag(&self, ids: &[MangaId], tag: TagId, on: bool) -> Result<()> {
        self.write(|tx| {
            let list = row::manga_ids(ids);
            row::execute(
                tx,
                if on {
                    "INSERT OR IGNORE INTO manga_tag(manga,tag) SELECT value,?1 FROM json_each(?2)"
                } else {
                    "DELETE FROM manga_tag WHERE tag=?1 AND manga IN (SELECT value FROM json_each(?2))"
                },
                &[&tag.0, &list],
            )?;
            touch(tx, &list)
        })?;
        self.emit(Event::Categories);
        self.changed(ids.to_vec());
        Ok(())
    }

    /// Every collection with how many titles are in it now.
    pub fn collections(&self) -> Result<Vec<Collection>> {
        self.read(|db| {
            let mut list = row::collect(
                db,
                "SELECT c.id,c.name,c.description,c.rule,c.position,(SELECT count(*) FROM collection_item WHERE collection=c.id)
                 FROM collection c ORDER BY c.position,c.name",
                [],
                |r| {
                    Ok((
                        Collection {
                            id: CollectionId(r.get(0)?),
                            name: r.get(1)?,
                            description: r.get(2)?,
                            rule: None,
                            position: r.get(4)?,
                            count: r.get(5)?,
                        },
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )?;
            for (c, raw) in &mut list {
                let Some(raw) = raw else { continue };
                // A rule written by a later version must not hide the other collections.
                match serde_json::from_str(raw) {
                    Ok(rule) => {
                        c.count = match_count(db, &rule).unwrap_or_default();
                        c.rule = Some(rule);
                    }
                    Err(e) => {
                        tracing::warn!(collection = %c.name, "unreadable rule: {e}");
                        c.rule = Some(Rule::Any(Vec::new()));
                    }
                }
            }
            Ok(list.into_iter().map(|(c, _)| c).collect())
        })
    }
    /// With a rule the collection fills itself; without one it is filled by hand.
    pub fn create_collection(
        &self,
        raw: &str,
        description: &str,
        rule: Option<Rule>,
    ) -> Result<CollectionId> {
        let name = name(raw)?;
        let rule = encode(rule)?;
        let id = self.write(|tx| {
            let id = tx
                .prepare_cached(
                    "INSERT INTO collection(name,description,rule,position)
                     SELECT ?,?,?,coalesce(max(position)+1,0) FROM collection RETURNING id",
                )?
                .query_row(params![name, description.trim(), rule], |r| {
                    r.get(0).map(CollectionId)
                })
                .map_err(Error::from)
                .map_err(taken(&name))?;
            unbury(tx, "collection", &name)?;
            Ok(id)
        })?;
        self.emit(Event::Collections);
        Ok(id)
    }
    /// Titles added by hand go away when the collection gets a rule.
    pub fn edit_collection(
        &self,
        id: CollectionId,
        raw: &str,
        description: &str,
        rule: Option<Rule>,
    ) -> Result<()> {
        let name = name(raw)?;
        let rule = encode(rule)?;
        self.write(|tx| {
            let old: String = tx
                .prepare_cached("SELECT name FROM collection WHERE id=?")?
                .query_row([id.0], |r| r.get(0))?;
            row::execute(
                tx,
                "UPDATE collection SET name=?,description=?,rule=? WHERE id=?",
                &[&name, &description.trim(), &rule, &id.0],
            )
            .map_err(taken(&name))?;
            if rule.is_some() {
                row::execute(
                    tx,
                    "DELETE FROM collection_item WHERE collection=?",
                    &[&id.0],
                )?;
            }
            if !old.eq_ignore_ascii_case(&name) {
                bury(tx, "collection", &old)?;
                // As in the rule compiler, an existing row number wins over a name.
                if !is_collection_id(tx, &old)? {
                    if is_collection_id(tx, &name)? {
                        rename_in_rules(tx, RuleField::Collection, &old, &id.0.to_string())?;
                    } else {
                        rename_in_rules(tx, RuleField::Collection, &old, &name)?;
                    }
                }
            }
            unbury(tx, "collection", &name)
        })?;
        self.emit(Event::Collections);
        Ok(())
    }
    pub fn delete_collection(&self, id: CollectionId) -> Result<()> {
        self.write(|tx| {
            let name: Option<String> = tx
                .prepare_cached("DELETE FROM collection WHERE id=? RETURNING name")?
                .query_map([id.0], |r| r.get(0))?
                .next()
                .transpose()?;
            name.map_or(Ok(()), |name| bury(tx, "collection", &name))
        })?;
        self.emit(Event::Collections);
        Ok(())
    }
    pub fn reorder_collections(&self, ids: &[CollectionId]) -> Result<()> {
        self.write(|tx| {
            let mut all: Vec<CollectionId> = row::collect(
                tx,
                "SELECT id FROM collection ORDER BY position,name",
                [],
                |r| r.get(0).map(CollectionId),
            )?;
            all.retain(|id| !ids.contains(id));
            for (position, id) in ids.iter().chain(&all).enumerate() {
                row::execute(
                    tx,
                    "UPDATE collection SET position=? WHERE id=?",
                    &[&(position as i64), &id.0],
                )?;
            }
            Ok(())
        })?;
        self.emit(Event::Collections);
        Ok(())
    }
    /// Add titles at the end of a collection filled by hand.
    pub fn add_to_collection(&self, id: CollectionId, titles: &[MangaId]) -> Result<()> {
        self.write(|tx| {
            sumiya_core::ensure!(
                rules::collection_rule(tx, id)?.is_none(),
                Invalid,
                "a smart collection fills itself"
            );
            for manga in titles {
                row::execute(
                    tx,
                    "INSERT OR IGNORE INTO collection_item(collection,manga,position)
                     SELECT ?1,?2,coalesce(max(position)+1,0) FROM collection_item WHERE collection=?1",
                    &[&id.0, &manga.0],
                )?;
            }
            Ok(())
        })?;
        self.emit(Event::Collections);
        Ok(())
    }
    pub fn remove_from_collection(&self, id: CollectionId, titles: &[MangaId]) -> Result<()> {
        self.write(|tx| {
            row::execute(
                tx,
                "DELETE FROM collection_item WHERE collection=? AND manga IN (SELECT value FROM json_each(?))",
                &[&id.0, &row::manga_ids(titles)],
            )
        })?;
        self.emit(Event::Collections);
        Ok(())
    }
    /// Titles of a collection in their new order. Those left out follow.
    pub fn reorder_collection(&self, id: CollectionId, titles: &[MangaId]) -> Result<()> {
        let given: HashSet<_> = titles.iter().copied().collect();
        self.write(|tx| {
            let all = collection_order(tx, id)?;
            let rest = all.iter().filter(|m| !given.contains(m));
            write_order(tx, id, titles.iter().chain(rest))
        })?;
        self.emit(Event::Collections);
        Ok(())
    }

    /// Move titles together in their current order. A previous drag may have
    /// committed since the shelf was drawn. Return the actual order for Undo.
    pub fn move_in_collection(
        &self,
        id: CollectionId,
        titles: &[MangaId],
        target: MangaId,
    ) -> Result<Option<Vec<MangaId>>> {
        let moving: HashSet<_> = titles.iter().copied().collect();
        if moving.contains(&target) {
            return Ok(None);
        }
        let previous = self.write(|tx| {
            let all = collection_order(tx, id)?;
            let Some(at) = all.iter().position(|m| *m == target) else {
                return Ok(None);
            };
            let stays = |m: &&MangaId| !moving.contains(m);
            let order = all[..at]
                .iter()
                .filter(stays)
                .chain(all.iter().filter(|m| moving.contains(m)))
                .chain(all[at..].iter().filter(stays));
            if order.clone().eq(&all) {
                return Ok(None);
            }
            write_order(tx, id, order)?;
            Ok(Some(all))
        })?;
        if previous.is_some() {
            self.emit(Event::Collections);
        }
        Ok(previous)
    }
}

fn collection_order(db: &Connection, id: CollectionId) -> Result<Vec<MangaId>> {
    row::collect(
        db,
        "SELECT manga FROM collection_item WHERE collection=? ORDER BY position,manga",
        [id.0],
        |r| r.get(0).map(MangaId),
    )
}

fn write_order<'a>(
    db: &Connection,
    id: CollectionId,
    order: impl Iterator<Item = &'a MangaId>,
) -> Result<()> {
    for (position, manga) in order.enumerate() {
        row::execute(
            db,
            "UPDATE collection_item SET position=? WHERE collection=? AND manga=?",
            &[&(position as i64), &id.0, &manga.0],
        )?;
    }
    Ok(())
}

fn is_collection_id(db: &Connection, name: &str) -> Result<bool> {
    let Ok(id) = name.parse::<i64>() else {
        return Ok(false);
    };
    Ok(db
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM collection WHERE id=?)")?
        .query_row([id], |r| r.get(0))?)
}

/// Only exact comparisons name an item. A substring is a search, not a link.
fn rename_in_rules(db: &Connection, field: RuleField, from: &str, to: &str) -> Result<bool> {
    fn rename(rule: &mut Rule, field: RuleField, from: &str, to: &str) -> bool {
        match rule {
            Rule::All(list) | Rule::Any(list) => {
                let mut changed = false;
                for child in list {
                    changed |= rename(child, field, from, to);
                }
                changed
            }
            Rule::Not(inner) => rename(inner, field, from, to),
            Rule::Is(c)
                if c.field == field
                    && matches!(c.op, RuleOp::Is | RuleOp::IsNot)
                    && rules::words(&c.value).eq_ignore_ascii_case(from) =>
            {
                c.value = to.into();
                true
            }
            Rule::Is(_) => false,
        }
    }

    let rules = row::collect(
        db,
        "SELECT id,rule FROM collection WHERE rule IS NOT NULL",
        [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
    )?;
    let mut changed = false;
    for (id, raw) in rules {
        // Leave rules from newer versions alone.
        let Ok(mut rule) = serde_json::from_str(&raw) else {
            continue;
        };
        if rename(&mut rule, field, from, to) {
            row::execute(
                db,
                "UPDATE collection SET rule=? WHERE id=?",
                &[&serde_json::to_string(&rule)?, &id],
            )?;
            changed = true;
        }
    }
    Ok(changed)
}

fn encode(rule: Option<Rule>) -> Result<Option<String>> {
    rule.map(|rule| {
        sumiya_core::check_rule(&rule)?;
        Ok(serde_json::to_string(&rule)?)
    })
    .transpose()
}
fn match_count(db: &Connection, rule: &Rule) -> Result<u32> {
    let f = rules::compile(db, rule, Timestamp::now())?;
    let n: Option<u32> = db
        .prepare_cached(&format!(
            "SELECT count(*) FROM manga m JOIN manga_stat t ON t.manga=m.id WHERE m.favorite=1 AND {}",
            f.sql
        ))?
        .query_row(sumiya_database::rusqlite::params_from_iter(&f.values), |r| r.get(0))
        .optional()?;
    Ok(n.unwrap_or_default())
}
fn tagged(db: &Connection, id: TagId) -> Result<Vec<MangaId>> {
    row::collect(db, "SELECT manga FROM manga_tag WHERE tag=?", [id.0], |r| {
        r.get(0).map(MangaId)
    })
}
/// Categories and tags belong to the title when two computers are synchronised.
fn touch(db: &Connection, ids: &str) -> Result<()> {
    row::execute(
        db,
        "UPDATE manga SET modified=CAST(unixepoch('subsec')*1000 AS INTEGER) WHERE id IN (SELECT value FROM json_each(?))",
        &[&ids],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use sumiya_core::LibraryQuery;

    #[test]
    fn categories_keep_their_titles_through_a_rename() {
        let t = Fixture::new();
        let (a, b) = (t.title_at("/a", "A", &["1"]), t.title_at("/b", "B", &["1"]));
        t.lib.set_category(&[a, b], "Weekend", true).unwrap();
        t.lib.set_category(&[a], "Daily", true).unwrap();
        t.lib.rename_category("Weekend", "weekEND").unwrap();
        t.lib.rename_category("weekend", "Sundays").unwrap();
        let e = t.lib.rename_category("Sundays", "daily").unwrap_err();
        assert_eq!(
            (e.kind(), e.message_key()),
            (ErrorKind::Conflict, "error-name-taken")
        );
        assert_eq!(
            t.lib.create_category("DAILY").unwrap_err().message_key(),
            "error-name-taken"
        );
        assert_eq!(
            t.lib.create_category("  ").unwrap_err().message_key(),
            "error-name-empty"
        );
        t.lib
            .reorder_categories(&["Daily".into(), "Sundays".into()])
            .unwrap();
        let list = t.lib.categories().unwrap();
        assert_eq!(
            list.iter()
                .map(|c| (c.name.as_str(), c.count))
                .collect::<Vec<_>>(),
            [("Daily", 1), ("Sundays", 2)]
        );
        assert_eq!(t.lib.get(a).unwrap().categories, ["Daily", "Sundays"]);
        t.lib.set_categories(a, &["New".into()]).unwrap();
        assert_eq!(t.lib.get(a).unwrap().categories, ["New"]);
        t.lib.delete_category("Sundays").unwrap();
        assert!(t.lib.get(b).unwrap().categories.is_empty());
        let buried: Vec<String> = t
            .lib
            .database()
            .read(|db| {
                row::collect(
                    db,
                    "SELECT key FROM tombstone WHERE kind='category' ORDER BY key",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
        assert_eq!(buried, ["Sundays", "weekend"]);
    }

    #[test]
    fn tags_have_colours_and_counts() {
        let t = Fixture::new();
        let a = t.title_at("/a", "A", &["1"]);
        let gift = t.lib.create_tag("Gift", Some(0xff_0000)).unwrap();
        assert_eq!(t.lib.create_tag("gift", None).unwrap(), gift);
        t.lib.set_tag(&[a], gift, true).unwrap();
        t.lib.edit_tag(gift, "Present", Some(0x00_ff00)).unwrap();
        let tags = t.lib.tags().unwrap();
        assert_eq!(
            (tags[0].name.as_str(), tags[0].color, tags[0].count),
            ("Present", Some(0x00_ff00), 1)
        );
        assert_eq!(t.lib.summary(a).unwrap().unwrap().tags, ["Present"]);
        t.lib.set_tag(&[a], gift, false).unwrap();
        assert_eq!(t.lib.tags().unwrap()[0].count, 0);
        t.lib.delete_tag(gift).unwrap();
        assert!(t.lib.tags().unwrap().is_empty());
    }

    #[test]
    fn smart_collections_follow_renamed_categories_and_tags() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        t.lib.set_category(&[id], "Gift", true).unwrap();
        let tag = t.lib.create_tag("Gift", None).unwrap();
        t.lib.set_tag(&[id], tag, true).unwrap();
        let rule = |category: &str, tag: &str| {
            Rule::All(vec![
                Rule::is(RuleField::Category, RuleOp::Is, category),
                Rule::Not(Box::new(Rule::is(RuleField::Tag, RuleOp::IsNot, tag))),
                Rule::Any(vec![
                    Rule::is(RuleField::Tag, RuleOp::Is, tag),
                    Rule::is(RuleField::Category, RuleOp::Contains, "Gift"),
                ]),
            ])
        };
        t.lib
            .create_collection("Presents", "", Some(rule("GIFT", "gift")))
            .unwrap();
        t.events();
        t.lib.rename_category("gift", "Birthday").unwrap();
        assert!(t.events().contains(&Event::Collections));
        t.lib.edit_tag(tag, "Surprise", None).unwrap();
        assert!(t.events().contains(&Event::Collections));
        let list = t.lib.collections().unwrap();
        assert_eq!(list[0].rule, Some(rule("Birthday", "Surprise")));
        assert_eq!(list[0].count, 1);
    }

    #[test]
    fn a_collection_referenced_by_name_can_be_renamed() {
        let t = Fixture::new();
        let title = t.title(&["1"]);
        let hand = t.lib.create_collection("Old", "", None).unwrap();
        t.lib.add_to_collection(hand, &[title]).unwrap();
        let rule = Rule::is(RuleField::Collection, RuleOp::Is, "old");
        t.lib.create_collection("Smart", "", Some(rule)).unwrap();
        t.lib.edit_collection(hand, "New", "", None).unwrap();
        assert_eq!(t.lib.collections().unwrap()[1].count, 1);
    }

    #[test]
    fn a_numeric_collection_name_does_not_redirect_a_link_by_number() {
        let t = Fixture::new();
        let title = t.title(&["1"]);
        let target = t.lib.create_collection("Target", "", None).unwrap();
        t.lib.add_to_collection(target, &[title]).unwrap();
        let number = target.0.to_string();
        let named = t.lib.create_collection(&number, "", None).unwrap();
        let rule = Rule::is(RuleField::Collection, RuleOp::Is, number);
        t.lib.create_collection("Smart", "", Some(rule)).unwrap();
        t.lib.edit_collection(named, "Renamed", "", None).unwrap();
        assert_eq!(t.lib.collections().unwrap()[2].count, 1);
        let rule = Rule::is(RuleField::Collection, RuleOp::Is, "Target");
        t.lib.create_collection("Another", "", Some(rule)).unwrap();
        t.lib
            .edit_collection(target, &named.0.to_string(), "", None)
            .unwrap();
        assert_eq!(t.lib.collections().unwrap()[3].count, 1);
    }

    #[test]
    fn collections_by_hand_and_by_rule() {
        let t = Fixture::new();
        let ids: Vec<_> = ["C", "A", "B"]
            .iter()
            .map(|n| t.title_at(&format!("/{n}"), n, &["1"]))
            .collect();
        let hand = t.lib.create_collection("Hand", "by me", None).unwrap();
        t.lib.add_to_collection(hand, &ids).unwrap();
        t.lib.reorder_collection(hand, &[ids[2]]).unwrap();
        t.lib.remove_from_collection(hand, &[ids[1]]).unwrap();
        let query = LibraryQuery {
            collection: Some(hand),
            sort: sumiya_core::SortKey::Manual,
            ..LibraryQuery::default()
        };
        let order = |q: &LibraryQuery| {
            t.lib
                .summaries(q)
                .unwrap()
                .iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(order(&query), [ids[2], ids[0]]);
        let smart = t
            .lib
            .create_collection(
                "Unread",
                "",
                Some(Rule::is(RuleField::Unread, RuleOp::AtLeast, 1)),
            )
            .unwrap();
        assert!(t.lib.add_to_collection(smart, &ids).is_err());
        let list = t.lib.collections().unwrap();
        assert_eq!(
            list.iter().map(|c| (c.id, c.count)).collect::<Vec<_>>(),
            [(hand, 2), (smart, 3)]
        );
        t.lib.reorder_collections(&[smart]).unwrap();
        assert_eq!(t.lib.collections().unwrap()[0].id, smart);
        t.lib.delete_collection(hand).unwrap();
        assert_eq!(t.lib.collections().unwrap().len(), 1);
        assert_eq!(t.lib.get(ids[0]).unwrap().collections, []);
    }
}
