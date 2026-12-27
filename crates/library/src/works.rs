//! One work, many editions: grouping them, moving from one to another, and noticing
//! that the library holds the same thing twice.
use crate::{
    Library, chapters,
    row::{self, people},
    titles,
};
use std::collections::{HashMap, HashSet};
use sumiya_core::{
    Chapter, ChapterId, Event, MangaId, MangaSummary, Result, SourceId, WorkId, ensure, text,
};
use sumiya_database::{Connection, OptionalExtension, Transaction, params};

/// What moving to another source does, or did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Migration {
    /// Chapters found on both sides.
    pub matched: u32,
    /// Chapters read or marked on the old side that have no sure counterpart.
    pub left_behind: Vec<ChapterId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DuplicateReason {
    SameTitle,
    /// The title of one is another name of the other.
    SameAlias,
    /// Nearly the same title by the same person.
    SimilarTitle,
}
#[derive(Clone, Debug, PartialEq)]
pub struct DuplicateGroup {
    pub titles: Vec<MangaId>,
    /// The weakest reason that holds the group together.
    pub reason: DuplicateReason,
    /// From 0 to 1.
    pub confidence: f32,
}

pub(crate) fn editions(db: &Connection, work: WorkId) -> Result<Vec<MangaSummary>> {
    let ids: Vec<MangaId> = row::collect(
        db,
        "SELECT m.id FROM manga m JOIN manga_stat t ON t.manga=m.id JOIN work w ON w.id=m.work
         WHERE m.work=? ORDER BY m.id IS NOT w.preferred,m.favorite DESC,t.total DESC,m.id",
        [work.0],
        |r| r.get(0).map(MangaId),
    )?;
    titles::summaries_of(db, &ids)
}

/// Chapters of two editions that are surely the same: by number when numbers name one
/// chapter each, else by volume or by title when that names one. Several releases of
/// one chapter by different groups count as one.
struct Pairing {
    pairs: HashMap<ChapterId, Vec<ChapterId>>,
}
#[derive(PartialEq, Eq, Hash)]
enum Key {
    Number(u64, Option<u64>),
    Volume(u64),
    Title(String),
}
impl Pairing {
    fn new(from: &[Chapter], to: &[Chapter]) -> Self {
        // With numbering that starts again at every volume, a number alone says little.
        let restarts = |list: &[Chapter]| {
            let mut volumes: HashMap<u64, u64> = HashMap::new();
            list.iter().any(|c| match (c.number, c.volume) {
                (Some(n), Some(v)) => {
                    *volumes.entry(n.to_bits()).or_insert(v.to_bits()) != v.to_bits()
                }
                _ => false,
            })
        };
        let by_volume = restarts(from) || restarts(to);
        let numbers = |c: &Chapter| match (c.number, c.volume) {
            (Some(_), None) if by_volume => None,
            (Some(n), v) => Some(Key::Number(
                n.to_bits(),
                v.filter(|_| by_volume).map(f64::to_bits),
            )),
            (None, Some(v)) => Some(Key::Volume(v.to_bits())),
            (None, None) => None,
        };
        let names = |c: &Chapter| {
            Some(text::title_key(&c.title))
                .filter(|t| !t.is_empty())
                .map(Key::Title)
        };
        let mut pairs: HashMap<ChapterId, Vec<ChapterId>> = HashMap::new();
        for key in [&numbers as &dyn Fn(&Chapter) -> Option<Key>, &names] {
            let targets = group(to, key);
            for (k, olds) in group(from, key) {
                let Some(news) = targets.get(&k) else {
                    continue;
                };
                let sure = |list: &[&Chapter]| {
                    let groups: HashSet<_> = list
                        .iter()
                        .map(|c| c.scanlator.as_deref().map(text::fold))
                        .collect();
                    groups.len() == list.len()
                };
                if sure(&olds) && sure(news) {
                    for old in olds {
                        pairs
                            .entry(old.id)
                            .or_insert_with(|| news.iter().map(|c| c.id).collect());
                    }
                }
            }
        }
        Self { pairs }
    }
}
fn group<'a>(
    list: &'a [Chapter],
    key: &dyn Fn(&Chapter) -> Option<Key>,
) -> HashMap<Key, Vec<&'a Chapter>> {
    let mut map: HashMap<Key, Vec<&Chapter>> = HashMap::new();
    for c in list {
        if let Some(k) = key(c) {
            map.entry(k).or_default().push(c);
        }
    }
    map
}

/// Move library membership, tracking and reading history to another title.
/// Field edits, other names, hidden groups and a custom cover stay with the old title.
pub(crate) fn hand_over(tx: &Transaction<'_>, from: MangaId, to: MangaId) -> Result<()> {
    for sql in [
        "UPDATE OR IGNORE membership SET manga=?2 WHERE manga=?1",
        "UPDATE OR IGNORE manga_tag SET manga=?2 WHERE manga=?1",
        "UPDATE OR IGNORE collection_item SET manga=?2 WHERE manga=?1",
        "UPDATE OR IGNORE tracking SET manga=?2 WHERE manga=?1",
        "UPDATE OR IGNORE track_queue SET manga=?2 WHERE manga=?1",
        "UPDATE session SET manga=?2 WHERE manga=?1",
        // What the target already has of these stays as it was.
        "INSERT OR IGNORE INTO setting(key,value) SELECT 'book/'||?2,value FROM setting WHERE key='book/'||?1",
        "UPDATE manga AS n SET state=iif(n.state=0,o.state,n.state),rating=coalesce(n.rating,o.rating),
           notes=iif(n.notes='',o.notes,n.notes),pinned=max(n.pinned,o.pinned),work=coalesce(n.work,o.work),
           added=coalesce(min(o.added,n.added),o.added,n.added),favorite=max(n.favorite,o.favorite)
         FROM manga o WHERE o.id=?1 AND n.id=?2",
        "UPDATE work SET preferred=?2 WHERE preferred=?1",
    ] {
        row::execute(tx, sql, &[&from.0, &to.0])?;
    }
    for table in [
        "membership",
        "manga_tag",
        "collection_item",
        "tracking",
        "track_queue",
    ] {
        row::execute(
            tx,
            &format!("DELETE FROM {table} WHERE manga=?"),
            &[&from.0],
        )?;
    }
    Ok(())
}

fn clean_works(db: &Connection) -> Result<()> {
    row::execute(
        db,
        "DELETE FROM work WHERE anilist IS NULL AND myanimelist IS NULL
        AND (SELECT count(*) FROM (SELECT 1 FROM manga WHERE manga.work=work.id LIMIT 2))<iif(fixed,1,2)",
        &[],
    )?;
    Ok(())
}
fn ensure_work(tx: &Transaction<'_>, id: MangaId) -> Result<WorkId> {
    let (title, work): (String, Option<i64>) = tx
        .prepare_cached("SELECT title,work FROM manga WHERE id=?")?
        .query_row([id.0], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if let Some(work) = work {
        return Ok(WorkId(work));
    }
    let work: i64 = tx
        .prepare_cached("INSERT INTO work(title) VALUES(?) RETURNING id")?
        .query_row([title], |r| r.get(0))?;
    row::execute(tx, "UPDATE manga SET work=? WHERE id=?", &[&work, &id.0])?;
    Ok(WorkId(work))
}

impl Library {
    /// The editions of a work already known here, the preferred one first.
    pub fn editions(&self, work: WorkId) -> Result<Vec<MangaSummary>> {
        self.read(|db| editions(db, work))
    }
    /// Say that these titles are editions of one work, together with whatever each was
    /// already grouped with. `by_hand` marks a decision of the reader, which automatic
    /// matching never overturns: without it, titles the reader has sorted are left out.
    pub fn group_editions(&self, ids: &[MangaId], by_hand: bool) -> Result<Option<WorkId>> {
        let work = self.write(|tx| {
            let mut ids = ids.to_vec();
            if !by_hand {
                let sorted: HashSet<MangaId> = row::collect(
                    tx,
                    "SELECT m.id FROM manga m JOIN work w ON w.id=m.work
                     WHERE w.fixed AND m.id IN (SELECT value FROM json_each(?))",
                    [row::manga_ids(&ids)],
                    |r| r.get(0).map(MangaId),
                )?
                .into_iter()
                .collect();
                ids.retain(|id| !sorted.contains(id));
            }
            if ids.len() < 2 {
                return Ok(None);
            }
            let list = row::manga_ids(&ids);
            let known: Option<i64> = tx
                .prepare_cached(
                    "SELECT w.id FROM manga m JOIN work w ON w.id=m.work WHERE m.id IN (SELECT value FROM json_each(?))
                     ORDER BY w.fixed DESC,w.anilist IS NULL,w.id LIMIT 1",
                )?
                .query_row([&list], |r| r.get(0))
                .optional()?;
            let work = match known {
                Some(work) => WorkId(work),
                None => ensure_work(tx, ids[0])?,
            };
            row::execute(
                tx,
                "UPDATE manga SET work=?1 WHERE id IN (SELECT value FROM json_each(?2))
                 OR work IN (SELECT work FROM manga WHERE id IN (SELECT value FROM json_each(?2)))",
                &[&work.0, &list],
            )?;
            if by_hand {
                row::execute(tx, "UPDATE work SET fixed=1 WHERE id=?", &[&work.0])?;
            }
            clean_works(tx)?;
            Ok(Some(work))
        })?;
        if work.is_some() {
            self.changed(ids.to_vec());
        }
        Ok(work)
    }
    /// Take a title out of its work. The reader's decision, so matching will not put it
    /// back: it gets a work of its own.
    pub fn separate_edition(&self, id: MangaId) -> Result<()> {
        self.write(|tx| {
            row::execute(
                tx,
                "UPDATE work SET preferred=NULL WHERE preferred=?",
                &[&id.0],
            )?;
            row::execute(tx, "UPDATE manga SET work=NULL WHERE id=?", &[&id.0])?;
            clean_works(tx)?;
            let work = ensure_work(tx, id)?;
            row::execute(tx, "UPDATE work SET fixed=1 WHERE id=?", &[&work.0])
        })?;
        self.changed(vec![id]);
        Ok(())
    }
    /// The edition to open when only the work is asked for.
    pub fn prefer_edition(&self, id: MangaId) -> Result<()> {
        self.write(|tx| {
            row::execute(
                tx,
                "UPDATE work SET preferred=?1 WHERE id=(SELECT work FROM manga WHERE id=?1)",
                &[&id.0],
            )
        })?;
        self.changed(vec![id]);
        Ok(())
    }
    /// Note which entry of the public catalogues a title is.
    pub fn link_work(
        &self,
        id: MangaId,
        anilist: Option<i64>,
        myanimelist: Option<i64>,
    ) -> Result<WorkId> {
        let work = self.write(|tx| {
            let work = ensure_work(tx, id)?;
            row::execute(
                tx,
                "UPDATE work SET anilist=?,myanimelist=? WHERE id=?",
                &[&anilist, &myanimelist, &work.0],
            )?;
            Ok(work)
        })?;
        self.changed(vec![id]);
        Ok(work)
    }
    /// The AniList and MyAnimeList entries of a title.
    pub fn work_links(&self, id: MangaId) -> Result<(Option<i64>, Option<i64>)> {
        self.read(|db| {
            Ok(db
                .prepare_cached("SELECT w.anilist,w.myanimelist FROM manga m JOIN work w ON w.id=m.work WHERE m.id=?")?
                .query_row([id.0], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?
                .unwrap_or_default())
        })
    }

    /// The same chapter in another edition, when there is no doubt about which it is.
    pub fn counterpart(&self, chapter: ChapterId, other: MangaId) -> Result<Option<ChapterId>> {
        self.fresh(|db| {
            let here = chapters::load_chapter(db, chapter)?;
            let from = row::load_chapters(db, here.manga)?;
            let to = row::load_chapters(db, other)?;
            let pairing = Pairing::new(&from, &to);
            let Some(found) = pairing.pairs.get(&chapter) else {
                return Ok(None);
            };
            let same = |c: &&Chapter| c.scanlator.is_some() && c.scanlator == here.scanlator;
            let mut found = to.iter().filter(|c| found.contains(&c.id));
            Ok(found
                .clone()
                .find(same)
                .or_else(|| found.clone().find(|c| c.offline))
                .or_else(|| found.next())
                .map(|c| c.id))
        })
    }

    /// What `migrate` would do.
    pub fn preview_migration(&self, from: MangaId, to: MangaId) -> Result<Migration> {
        self.fresh(|db| {
            let old = row::load_chapters(db, from)?;
            let pairing = Pairing::new(&old, &row::load_chapters(db, to)?);
            Ok(report(&old, &pairing))
        })
    }
    /// Go on with another edition: what was read, marked, sorted and tracked goes over,
    /// the new title takes the place of the old one in the library. Newer reading on the
    /// new side wins, and so do its own reading preferences.
    pub fn migrate(&self, from: MangaId, to: MangaId) -> Result<Migration> {
        ensure!(from != to, Invalid, "a title cannot replace itself");
        self.flush_progress()?;
        let done = self.write(|tx| {
            let old = row::load_manga(tx, from)?;
            let new = row::load_manga(tx, to)?;
            ensure!(old.favorite, NotFound, "title {from} is not in the library");
            let olds = row::load_chapters(tx, from)?;
            let pairing = Pairing::new(&olds, &row::load_chapters(tx, to)?);
            for c in &olds {
                let Some(targets) = pairing.pairs.get(&c.id) else { continue };
                for target in targets {
                    row::execute(
                        tx,
                        "UPDATE chapter AS d SET finished=max(d.finished,?1),bookmark=max(d.bookmark,?2),
                           progress=iif(?3 IS NOT NULL AND ?3>coalesce(d.visited,0),min(coalesce(d.pages,?4),?4),d.progress),
                           offset=iif(?3 IS NOT NULL AND ?3>coalesce(d.visited,0),?5,d.offset),
                           visited=nullif(max(coalesce(d.visited,0),coalesce(?3,0)),0)
                         WHERE d.id=?6",
                        &[
                            &c.finished,
                            &c.bookmark,
                            &c.visited.map(|t| t.0),
                            &c.progress,
                            &c.offset,
                            &target.0,
                        ],
                    )?;
                }
                let first = targets[0].0;
                for sql in [
                    "UPDATE OR IGNORE page_mark SET chapter=?2 WHERE chapter=?1",
                    "UPDATE session SET chapter=?2 WHERE chapter=?1",
                    "INSERT OR IGNORE INTO setting(key,value) SELECT 'chapter/'||?2,value FROM setting WHERE key='chapter/'||?1",
                ] {
                    row::execute(tx, sql, &[&c.id.0, &first])?;
                }
            }
            hand_over(tx, from, to)?;
            row::execute(tx, "UPDATE manga SET favorite=0,pinned=0,added=NULL,listed=unixepoch() WHERE id=?", &[&from.0])?;
            tracing::info!(from = %old.id, to = %new.id, chapters = pairing.pairs.len(), "title moved to another source");
            Ok(report(&olds, &pairing))
        })?;
        self.emit(Event::Library);
        self.emit(Event::Categories);
        self.emit(Event::Tracking(to));
        self.changed(vec![from, to]);
        Ok(done)
    }

    /// Titles of the library that seem to be the same work, surest first.
    pub fn find_duplicates(&self) -> Result<Vec<DuplicateGroup>> {
        let list = self.read(candidates)?;
        Ok(duplicates(&list))
    }
}
fn report(old: &[Chapter], pairing: &Pairing) -> Migration {
    let touched = |c: &&Chapter| c.finished || c.bookmark || c.visited.is_some();
    Migration {
        matched: pairing.pairs.len() as u32,
        left_behind: old
            .iter()
            .filter(touched)
            .map(|c| c.id)
            .filter(|id| !pairing.pairs.contains_key(id))
            .collect(),
    }
}

struct Suspect {
    id: MangaId,
    source: SourceId,
    title: String,
    aliases: Vec<String>,
    people: HashSet<String>,
    /// The work it belongs to, when the reader decided that.
    sorted: Option<i64>,
}
/// "Uno, Anna", "Anna Uno" and "ANNA UNO" are one person.
fn person_key(name: &str) -> String {
    let key = text::loose_romaji(name);
    let mut words: Vec<&str> = key.split(' ').collect();
    words.sort_unstable();
    words.join(" ")
}
fn candidates(db: &Connection) -> Result<Vec<Suspect>> {
    let mut list = row::collect(
        db,
        "SELECT m.id,m.source,m.title,m.author,m.artist,iif(w.fixed,w.id,NULL) FROM manga m LEFT JOIN work w ON w.id=m.work
         WHERE m.favorite=1 ORDER BY m.id",
        [],
        |r| {
            let names: [Option<String>; 2] = [r.get(3)?, r.get(4)?];
            Ok(Suspect {
                id: MangaId(r.get(0)?),
                source: SourceId(r.get(1)?),
                title: r.get(2)?,
                aliases: Vec::new(),
                people: names.iter().flatten().flat_map(|n| people(n)).map(person_key).filter(|n| !n.is_empty()).collect(),
                sorted: r.get(5)?,
            })
        },
    )?;
    let places: HashMap<i64, usize> = list.iter().enumerate().map(|(i, s)| (s.id.0, i)).collect();
    for (id, alias) in row::collect(
        db,
        "SELECT a.manga,a.title FROM manga_alias a JOIN manga m ON m.id=a.manga WHERE m.favorite=1",
        params![],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
    )? {
        if let Some(i) = places.get(&id) {
            list[*i].aliases.push(alias);
        }
    }
    Ok(list)
}
fn duplicates(list: &[Suspect]) -> Vec<DuplicateGroup> {
    use DuplicateReason::{SameAlias, SameTitle, SimilarTitle};
    // Every name of every title, and which titles carry it as their own.
    let mut names: HashMap<String, Vec<(usize, bool)>> = HashMap::new();
    for (i, s) in list.iter().enumerate() {
        for (name, own) in
            std::iter::once((&s.title, true)).chain(s.aliases.iter().map(|a| (a, false)))
        {
            for form in text::search_forms(name) {
                let long = form.chars().count() >= if form.is_ascii() { 3 } else { 2 };
                let at = names.entry(form).or_default();
                if long && !at.iter().any(|(j, _)| *j == i) {
                    at.push((i, own));
                }
            }
        }
    }
    let mut links: Vec<(usize, usize, DuplicateReason, f32)> = Vec::new();
    let mut link = |a: usize, b: usize, reason: DuplicateReason, base: f32| {
        let (x, y) = (&list[a], &list[b]);
        // The reader said what these two are.
        if x.sorted.is_some() && y.sorted.is_some() {
            return;
        }
        let known = !x.people.is_empty() && !y.people.is_empty();
        let shared = x.people.intersection(&y.people).next().is_some();
        if known && !shared {
            return;
        }
        let trust =
            base + if shared { 0.1 } else { 0. } - if x.source == y.source { 0.05 } else { 0. };
        links.push((a, b, reason, trust.min(1.)));
    };
    for same in names.values().filter(|s| s.len() > 1 && s.len() <= 40) {
        for (n, (a, own_a)) in same.iter().enumerate() {
            for (b, own_b) in &same[n + 1..] {
                if *own_a && *own_b {
                    link(*a, *b, SameTitle, 0.88);
                } else if *own_a || *own_b {
                    link(*a, *b, SameAlias, 0.78);
                }
            }
        }
    }
    let mut by_person: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, s) in list.iter().enumerate() {
        for p in &s.people {
            by_person.entry(p).or_default().push(i);
        }
    }
    let keys: Vec<String> = list.iter().map(|s| text::loose_romaji(&s.title)).collect();
    for same in by_person.values().filter(|s| s.len() > 1 && s.len() <= 100) {
        for (n, a) in same.iter().enumerate() {
            for b in &same[n + 1..] {
                let (x, y) = (&keys[*a], &keys[*b]);
                if x != y && nearly(x, y) {
                    link(*a, *b, SimilarTitle, 0.55);
                }
            }
        }
    }
    // Join what is linked.
    let mut parent: Vec<usize> = (0..list.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for (a, b, ..) in &links {
        let (a, b) = (root(&mut parent, *a), root(&mut parent, *b));
        parent[a.max(b)] = a.min(b);
    }
    let mut groups: HashMap<usize, DuplicateGroup> = HashMap::new();
    for (a, b, reason, trust) in links {
        let g = groups
            .entry(root(&mut parent, a))
            .or_insert(DuplicateGroup {
                titles: Vec::new(),
                reason: SameTitle,
                confidence: 1.,
            });
        for i in [a, b] {
            if !g.titles.contains(&list[i].id) {
                g.titles.push(list[i].id);
            }
        }
        g.reason = g.reason.max(reason);
        g.confidence = g.confidence.min(trust);
    }
    let mut out: Vec<_> = groups.into_values().collect();
    for g in &mut out {
        g.titles.sort_unstable();
    }
    out.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| a.titles.cmp(&b.titles))
    });
    out
}
/// A slip or a different transliteration, never another part of the same series: what
/// differs must not be a number, nor a word of its own.
fn nearly(a: &str, b: &str) -> bool {
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    let extra = short.split(' ').all(|w| long.split(' ').any(|l| l == w))
        && short.replace(' ', "") != long.replace(' ', "");
    short.chars().count() >= 5 && digits(a) == digits(b) && !extra && text::similarity(a, b) >= 0.88
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FieldEdit, Mark, testing::*};
    use sumiya_core::{Alias, MarkKind, ReadingState};

    /// The case version 0.2 was tested with.
    #[test]
    fn migration_preserves_newer_progress_and_ignores_ambiguity() {
        let t = Fixture::new();
        t.lib
            .database()
            .write(|tx| {
                tx.execute_batch(
                    r#"INSERT INTO manga(id,package,source,url,title,favorite) VALUES(1,'one',1,'/a','',1),(2,'two',2,'/b','',0);
                    INSERT INTO chapter(id,manga,url,title,position,pages,progress,visited,bookmark) VALUES
                    (1,1,'a',' Chapter 1 ',0,20,19,10,1),(2,1,'b','Chapter 2',1,20,18,12,1),(3,1,'c','Chapter 3',2,20,16,14,1),
                    (4,2,'a','chapter 1',0,14,0,NULL,0),(5,2,'b','Chapter 2',1,20,3,200,0),
                    (6,2,'c','Chapter 3',2,20,0,NULL,0),(7,2,'d','Chapter 3',3,20,0,NULL,0);
                    INSERT INTO setting VALUES('book/1','42');"#,
                )?;
                Ok(())
            })
            .unwrap();
        let done = t.lib.migrate(MangaId(1), MangaId(2)).unwrap();
        assert_eq!(
            done,
            Migration {
                matched: 2,
                left_behind: vec![ChapterId(3)]
            }
        );
        let c = t.lib.chapters(MangaId(2)).unwrap();
        assert_eq!((c[0].progress, c[1].progress, c[3].progress), (14, 3, 0));
        assert_eq!((c[1].bookmark, c[2].bookmark), (true, false));
        assert_eq!(t.lib.database().get::<i32>("book/2").unwrap(), Some(42));
        assert!(
            t.lib.manga(MangaId(2)).unwrap().favorite && !t.lib.manga(MangaId(1)).unwrap().favorite
        );
    }

    #[test]
    fn migration_moves_everything_attached() {
        let t = Fixture::new();
        let old = t.title_of(7, "/old", "Work", &["3", "2.5", "2", "1"]);
        let new = t.title_of(8, "/new", "Opera", &["4", "3", "2.5", "2", "1"]);
        t.lib.set_favorite(&[new], false).unwrap();
        let (o, n) = (t.lib.chapters(old).unwrap(), t.lib.chapters(new).unwrap());
        t.lib
            .database()
            .write(|tx| {
                // The new source names its chapters in another language, two groups did number 2.
                row::execute(tx, "UPDATE chapter SET title='Capitolo '||number WHERE manga=?", &[&new.0])?;
                row::execute(tx, "UPDATE chapter SET scanlator='A' WHERE id=?", &[&n[3].id.0])?;
                row::execute(
                    tx,
                    "INSERT INTO chapter(manga,url,title,number,scanlator,position) VALUES(?,'/2b','Cap 2',2,'B',9)",
                    &[&new.0],
                )?;
                row::execute(tx, "INSERT INTO tracking(manga,service,remote) VALUES(?,'anilist','30')", &[&old.0])
            })
            .unwrap();
        t.lib
            .mark(&[o[1].id, o[2].id, o[3].id], Mark::Read)
            .unwrap();
        t.lib.set_category(&[old], "Weekend", true).unwrap();
        let tag = t.lib.create_tag("Gift", None).unwrap();
        t.lib.set_tag(&[old, new], tag, true).unwrap();
        let hand = t.lib.create_collection("Hand", "", None).unwrap();
        t.lib.add_to_collection(hand, &[old]).unwrap();
        t.lib.set_rating(&[old], Some(90)).unwrap();
        t.lib.set_state(&[old], ReadingState::Reading).unwrap();
        t.lib.set_notes(old, "mine").unwrap();
        t.lib
            .add_page_mark(o[1].id, 3, MarkKind::Favourite, "here")
            .unwrap();
        t.lib
            .save_session(&crate::SessionRecord {
                manga: old,
                chapter: o[3].id,
                started: sumiya_core::Timestamp(1_700_000_000),
                seconds: 60,
                pages: 3,
                completed: true,
            })
            .unwrap();
        assert_eq!(t.lib.preview_migration(old, new).unwrap().matched, 4);
        assert!(t.lib.migrate(old, new).unwrap().left_behind.is_empty());
        let page = t.lib.get(new).unwrap();
        assert_eq!((page.counts.total, page.counts.unread), (6, 2));
        assert_eq!(
            (
                page.categories.clone(),
                page.tags.clone(),
                page.collections.clone()
            ),
            (vec!["Weekend".into()], vec!["Gift".into()], vec![hand])
        );
        assert_eq!(
            (
                page.manga.rating,
                page.manga.state,
                page.manga.notes.as_str()
            ),
            (Some(90), ReadingState::Reading, "mine")
        );
        assert_eq!(page.seconds, 60);
        let marks = t.lib.page_marks(Some(new), None).unwrap();
        assert_eq!(
            (marks[0].chapter, marks[0].note.as_str()),
            (n[2].id, "here")
        );
        let left = t.lib.get(old).unwrap();
        assert!(!left.manga.favorite && left.categories.is_empty() && left.tags.is_empty());
        let tracked: i64 = t
            .lib
            .database()
            .read(|db| Ok(db.query_row("SELECT manga FROM tracking", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(tracked, new.0);
        assert!(t.lib.migrate(old, new).is_err());
    }

    #[test]
    fn counterparts_only_when_sure() {
        let t = Fixture::new();
        let a = t.title_of(7, "/a", "Work", &["3", "2", "1"]);
        let b = t.title_of(8, "/b", "Work", &["2", "1"]);
        let (ca, cb) = (t.lib.chapters(a).unwrap(), t.lib.chapters(b).unwrap());
        assert_eq!(t.lib.counterpart(ca[1].id, b).unwrap(), Some(cb[0].id));
        assert_eq!(t.lib.counterpart(ca[0].id, b).unwrap(), None);
        // The other side starts counting again with each volume.
        t.lib
            .database()
            .write(|tx| {
                row::execute(tx, "UPDATE chapter SET volume=1 WHERE manga=?", &[&b.0])?;
                row::execute(
                    tx,
                    "INSERT INTO chapter(manga,url,title,number,volume,position) VALUES(?,'/v2','Vol. 2 Ch. 1',1,2,-1)",
                    &[&b.0],
                )
            })
            .unwrap();
        assert_eq!(
            t.lib.counterpart(ca[2].id, b).unwrap(),
            Some(cb[1].id),
            "the title still says which"
        );
        t.lib
            .database()
            .write(|tx| row::execute(tx, "UPDATE chapter SET title='' WHERE manga=?", &[&b.0]))
            .unwrap();
        assert_eq!(t.lib.counterpart(ca[2].id, b).unwrap(), None);
    }

    #[test]
    fn grouping_editions() {
        let t = Fixture::new();
        let ids: Vec<_> = (0..4)
            .map(|n| t.title_of(7 + n % 2, &format!("/{n}"), &format!("T{n}"), &["1"]))
            .collect();
        let auto = t.lib.group_editions(&ids[..2], false).unwrap().unwrap();
        assert_eq!(t.lib.editions(auto).unwrap().len(), 2);
        let hand = t.lib.group_editions(&ids[1..3], true).unwrap().unwrap();
        assert_eq!((hand, t.lib.editions(hand).unwrap().len()), (auto, 3));
        t.lib.prefer_edition(ids[2]).unwrap();
        assert_eq!(t.lib.editions(hand).unwrap()[0].id, ids[2]);
        assert_eq!(t.lib.get(ids[0]).unwrap().editions.len(), 2);
        // Matching may not touch what the reader sorted.
        assert_eq!(
            t.lib.group_editions(&[ids[0], ids[3]], false).unwrap(),
            None
        );
        t.lib.separate_edition(ids[0]).unwrap();
        assert_eq!(
            t.lib.group_editions(&[ids[0], ids[3]], false).unwrap(),
            None
        );
        assert_eq!(t.lib.editions(hand).unwrap().len(), 2);
        t.lib.link_work(ids[3], Some(30), None).unwrap();
        assert_eq!(t.lib.work_links(ids[3]).unwrap(), (Some(30), None));
    }

    #[test]
    fn separated_titles_are_not_suggested_again() {
        let t = Fixture::new();
        let a = t.title_of(7, "/a", "Moonlight", &["1"]);
        let b = t.title_of(8, "/b", "Moonlight", &["1"]);
        assert_eq!(t.lib.find_duplicates().unwrap()[0].titles, [a, b]);
        t.lib.separate_edition(a).unwrap();
        t.lib.separate_edition(b).unwrap();
        assert!(t.lib.find_duplicates().unwrap().is_empty());
        assert_eq!(t.lib.group_editions(&[a, b], false).unwrap(), None);
    }

    #[test]
    fn the_same_thing_twice() {
        let t = Fixture::new();
        let title = |source, name: &str, author: Option<&str>| {
            let id = t.title_of(source, &format!("/{name}"), name, &["1"]);
            t.lib
                .edit(id, vec![FieldEdit::Author(author.map(str::to_owned))])
                .unwrap();
            id
        };
        let a = title(7, "Shoujo Kakumei", Some("Saitou Chiho"));
        let b = title(8, "Shōjo Kakumei", Some("Chiho Saito"));
        let c = title(9, "ナルト", None);
        let d = title(7, "Naruto", Some("Kishimoto"));
        let titan = title(9, "進撃の巨人", None);
        t.lib
            .add_aliases(
                titan,
                &[Alias {
                    title: "Attack on Titan".into(),
                    language: None,
                }],
            )
            .unwrap();
        let attack = title(7, "Attack on Titan", None);
        // Same name, different people; and parts of one series.
        title(7, "Monster", Some("Urasawa"));
        title(8, "Monster", Some("Someone Else"));
        title(7, "Kaiji Part 1", Some("Fukumoto"));
        title(7, "Kaiji Part 2", Some("Fukumoto"));
        title(8, "Kaiji Part 1 Gaiden", Some("Fukumoto"));
        let e = title(7, "Fullmetal Alchemist", Some("Arakawa"));
        let f = title(8, "Fulmetal Alchemist", Some("Arakawa"));
        let mut found: Vec<_> = t
            .lib
            .find_duplicates()
            .unwrap()
            .into_iter()
            .map(|g| (g.titles, g.reason))
            .collect();
        found.sort();
        use DuplicateReason::*;
        let mut expected = vec![
            (vec![a, b], SameTitle),
            (vec![c, d], SameTitle),
            (vec![titan, attack], SameAlias),
            (vec![e, f], SimilarTitle),
        ];
        expected.sort();
        assert_eq!(found, expected);
        t.lib.group_editions(&[a, b], true).unwrap();
        assert_eq!(t.lib.find_duplicates().unwrap().len(), 3);
    }
}
