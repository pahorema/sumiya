//! What was recognised and translated, kept in the profile.
//!
//! The rows in the database are what the reader sees, searches and corrects. Everything
//! that can be made again, such as the place of each letter, is in files named after the
//! content of the page and the version of the networks, so the same page is never read
//! twice and a better network reads it anew.
use crate::{
    geometry::Rect,
    language::Language,
    panels::{self, Layout},
    read::{self, PageText, Region},
};
use serde::{Serialize, de::DeserializeOwned};
use std::path::Path;
use sumiya_cache::DiskCache;
use sumiya_core::{ChapterId, ContentHash, Error, ErrorKind, PageId, Result, Timestamp};
use sumiya_database::{Connection, Database, OptionalExtension, params};

/// Room for the files that can be made again.
const LIMIT: u64 = 256 << 20;

/// What the reader changed by hand, as bits of `ocr_region.edited`.
pub const TEXT_EDITED: i64 = 1;
pub const TRANSLATION_EDITED: i64 = 2;

#[derive(Clone)]
pub struct Store {
    db: Database,
    files: DiskCache,
}

/// Name of the version of a page a row belongs to.
fn version(engine: &str, content: &ContentHash) -> String {
    format!("{engine} {}", &content.to_string()[..16])
}
fn key(parts: &[&str], content: &ContentHash) -> String {
    let parts = parts
        .iter()
        .map(|p| p.as_bytes())
        .chain([content.bytes().as_slice()]);
    ContentHash::of_parts(parts).to_string()
}
fn whole(r: &Rect) -> [i64; 4] {
    [r.x, r.y, r.w, r.h].map(|v| v.round() as i64)
}

impl Store {
    pub fn new(db: Database, folder: &Path) -> Self {
        let files = DiskCache::new(db.clone(), "text", folder.join("text"), "json", LIMIT);
        Self { db, files }
    }
    fn load<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        // A damaged file is as good as none.
        Ok(self
            .files
            .read(key)?
            .and_then(|raw| serde_json::from_slice(&raw).ok()))
    }
    fn save<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.files.put(key, &serde_json::to_vec(value)?)?;
        Ok(())
    }
    pub fn trim(&self) -> Result<u64> {
        self.files.trim()
    }

    /// A page as the networks read it, without what the reader changed.
    pub fn page(
        &self,
        content: &ContentHash,
        hint: Option<Language>,
        rtl: bool,
    ) -> Result<Option<PageText>> {
        self.load(&page_key(content, hint, rtl))
    }
    pub fn save_page(
        &self,
        content: &ContentHash,
        hint: Option<Language>,
        rtl: bool,
        page: &PageText,
    ) -> Result<()> {
        self.save(&page_key(content, hint, rtl), page)
    }
    pub fn layout(&self, content: &ContentHash, rtl: bool) -> Result<Option<Layout>> {
        self.load(&key(
            &[panels::ENGINE, if rtl { "rtl" } else { "ltr" }],
            content,
        ))
    }
    pub fn save_layout(
        &self,
        page: PageId,
        content: &ContentHash,
        rtl: bool,
        layout: &Layout,
    ) -> Result<()> {
        self.save(
            &key(&[panels::ENGINE, if rtl { "rtl" } else { "ltr" }], content),
            layout,
        )?;
        let list: Vec<[i64; 4]> = layout.panels.iter().map(whole).collect();
        let list = serde_json::to_string(&list)?;
        known(self.db.write(|tx| {
            tx.execute(
                "INSERT INTO panel_page(chapter,page,engine,panels) VALUES(?,?,?,?)
                 ON CONFLICT(chapter,page) DO UPDATE SET engine=excluded.engine,panels=excluded.panels",
                params![page.chapter.0, page.index, version(panels::ENGINE, content), list],
            )?;
            Ok(())
        }))
    }
    /// Translations by one network, for the same lines in the same order.
    pub fn lines(
        &self,
        voice: &str,
        from: Language,
        to: Language,
        lines: &[String],
    ) -> Result<Option<Vec<String>>> {
        let found: Option<Vec<String>> = self.load(&line_key(voice, from, to, lines))?;
        Ok(found.filter(|f| f.len() == lines.len()))
    }
    pub fn save_lines(
        &self,
        voice: &str,
        from: Language,
        to: Language,
        lines: &[String],
        done: &[String],
    ) -> Result<()> {
        self.save(&line_key(voice, from, to, lines), &done)
    }

    /// Bring together what the networks read and what the profile has: corrections stay,
    /// whatever version of the networks found the text around them.
    pub fn adopt(
        &self,
        page: PageId,
        content: &ContentHash,
        mut read: PageText,
    ) -> Result<PageText> {
        let version = version(read::ENGINE, content);
        let merged = self.db.write(|tx| {
            let (same, old) = rows(tx, page)?;
            if same.as_deref() == Some(version.as_str()) && old.len() == read.regions.len() {
                for (region, row) in read.regions.iter_mut().zip(old) {
                    row.apply(region);
                }
                return Ok(read.regions.clone());
            }
            tx.execute(
                "INSERT INTO ocr_page(chapter,page,engine,language,done) VALUES(?,?,?,?,?)
                 ON CONFLICT(chapter,page) DO UPDATE SET engine=excluded.engine,language=excluded.language,done=excluded.done",
                params![page.chapter.0, page.index, version, read.language.map_or("", Language::code), Timestamp::now().0],
            )?;
            let mut mine: Vec<Row> = old.into_iter().filter(|r| r.edited != 0).collect();
            for region in &mut read.regions {
                let best = (0..mine.len()).max_by(|a, b| {
                    mine[*a].area.likeness(&region.area).total_cmp(&mine[*b].area.likeness(&region.area))
                });
                if let Some(i) = best.filter(|i| mine[*i].area.likeness(&region.area) > 0.3) {
                    mine.swap_remove(i).apply(region);
                }
            }
            // A corrected balloon the new version no longer finds is still the reader's work.
            read.regions.extend(mine.into_iter().map(Row::alone));
            tx.execute("DELETE FROM ocr_region WHERE chapter=? AND page=?", params![page.chapter.0, page.index])?;
            let mut add = tx.prepare_cached(
                "INSERT INTO ocr_region(chapter,page,position,x,y,w,h,vertical,text,translation,target,edited)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
            )?;
            for (i, r) in read.regions.iter_mut().enumerate() {
                let [x, y, w, h] = whole(&r.area);
                add.execute(params![
                    page.chapter.0, page.index, i as i64, x, y, w, h, r.vertical, r.text, r.translation,
                    r.target.map(Language::code), r.edited,
                ])?;
                r.id = tx.last_insert_rowid();
            }
            Ok(read.regions.clone())
        });
        match merged {
            Ok(regions) => read.regions = regions,
            Err(e) if is_stranger(&e) => {}
            Err(e) => return Err(e),
        }
        Ok(read)
    }

    /// Keep machine translations, except where the reader wrote one.
    pub fn save_translation(&self, regions: &[Region]) -> Result<()> {
        self.db.write(|tx| {
            let mut set = tx.prepare_cached(
                "UPDATE ocr_region SET translation=?2,target=?3 WHERE id=?1 AND edited&2=0
                 AND (translation IS NOT ?2 OR target IS NOT ?3)",
            )?;
            for r in regions.iter().filter(|r| r.id != 0) {
                set.execute(params![r.id, r.translation, r.target.map(Language::code)])?;
            }
            Ok(())
        })
    }
    /// A correction of the text. A translation made by a network was of the old text.
    pub fn correct_text(&self, region: i64, text: &str) -> Result<()> {
        self.change(
            "UPDATE ocr_region SET text=?2,edited=edited|1,
             translation=CASE WHEN edited&2 THEN translation END,target=CASE WHEN edited&2 THEN target END WHERE id=?1",
            params![region, text],
        )
    }
    pub fn correct_translation(&self, region: i64, text: &str, target: Language) -> Result<()> {
        self.change(
            "UPDATE ocr_region SET translation=?2,target=?3,edited=edited|2 WHERE id=?1",
            params![region, text, target.code()],
        )
    }
    /// Forget the corrections of a region. The next reading brings the original back.
    pub fn revert(&self, region: i64) -> Result<()> {
        self.db.write(|tx| {
            let changed = tx.execute("UPDATE ocr_region SET translation=NULL,target=NULL,edited=0 WHERE id=?", [region])?;
            sumiya_core::ensure!(changed == 1, NotFound, "text {region}");
            tx.execute(
                "UPDATE ocr_page SET engine='' WHERE (chapter,page)=(SELECT chapter,page FROM ocr_region WHERE id=?)",
                [region],
            )?;
            Ok(())
        })
    }
    fn change(&self, sql: &str, values: impl sumiya_database::rusqlite::Params) -> Result<()> {
        self.db.write(|tx| {
            sumiya_core::ensure!(
                tx.execute(sql, values)? == 1,
                NotFound,
                "the text is no longer there"
            );
            Ok(())
        })
    }

    /// Pages recognised so far, in the whole profile.
    pub fn count(&self) -> Result<u32> {
        self.db.read(|db| {
            Ok(
                db.query_row("SELECT count(*) FROM ocr_page WHERE engine<>''", [], |r| {
                    r.get(0)
                })?,
            )
        })
    }
    /// Saved chapters with pages this version of the networks has not read, the ones
    /// opened last first.
    pub fn unread(&self, limit: usize) -> Result<Vec<ChapterId>> {
        self.db.read(|db| {
            let mut query = db.prepare_cached(
                "SELECT c.id FROM chapter c WHERE c.offline AND c.pages>0
                 AND (SELECT count(*) FROM ocr_page o WHERE o.chapter=c.id AND substr(o.engine,1,length(?1))=?1)<c.pages
                 ORDER BY c.visited DESC NULLS LAST,c.id LIMIT ?2",
            )?;
            let list = query.query_map(params![read::ENGINE, limit as i64], |r| r.get(0).map(ChapterId))?;
            Ok(list.collect::<std::result::Result<_, _>>()?)
        })
    }
    /// Pages of a chapter this version has read.
    pub fn done(&self, chapter: ChapterId) -> Result<Vec<u32>> {
        self.db.read(|db| {
            let mut query = db.prepare_cached(
                "SELECT page FROM ocr_page WHERE chapter=?1 AND substr(engine,1,length(?2))=?2",
            )?;
            let list = query.query_map(params![chapter.0, read::ENGINE], |r| r.get(0))?;
            Ok(list.collect::<std::result::Result<_, _>>()?)
        })
    }
}
fn page_key(content: &ContentHash, hint: Option<Language>, rtl: bool) -> String {
    key(
        &[
            read::ENGINE,
            hint.map_or("", Language::code),
            if rtl { "rtl" } else { "ltr" },
        ],
        content,
    )
}
fn line_key(voice: &str, from: Language, to: Language, lines: &[String]) -> String {
    let content = ContentHash::of_parts(lines.iter().map(String::as_bytes));
    key(&[voice, from.code(), to.code()], &content)
}
/// A page of a chapter the profile does not know cannot have rows, and needs none.
fn is_stranger(e: &Error) -> bool {
    e.kind() == ErrorKind::Conflict
}
fn known(result: Result<()>) -> Result<()> {
    match result {
        Err(e) if is_stranger(&e) => Ok(()),
        other => other,
    }
}

struct Row {
    id: i64,
    area: Rect,
    vertical: bool,
    text: String,
    translation: Option<String>,
    target: Option<Language>,
    edited: i64,
}
impl Row {
    fn apply(self, region: &mut Region) {
        region.id = self.id;
        region.edited = self.edited;
        if self.edited & TEXT_EDITED != 0 {
            region.text = self.text;
        }
        region.translation = self.translation;
        region.target = self.target;
    }
    fn alone(self) -> Region {
        let mut region = Region {
            id: 0,
            area: self.area,
            balloon: None,
            free: false,
            vertical: self.vertical,
            text: self.text.clone(),
            sure: 1.,
            lines: Vec::new(),
            ruby: Vec::new(),
            translation: None,
            target: None,
            edited: 0,
        };
        self.apply(&mut region);
        region
    }
}
/// The version of the page that is saved, and its text in reading order.
fn rows(db: &Connection, page: PageId) -> Result<(Option<String>, Vec<Row>)> {
    let version = db
        .prepare_cached("SELECT engine FROM ocr_page WHERE chapter=? AND page=?")?
        .query_row(params![page.chapter.0, page.index], |r| r.get(0))
        .optional()?;
    let mut query = db.prepare_cached(
        "SELECT id,x,y,w,h,vertical,text,translation,target,edited FROM ocr_region WHERE chapter=? AND page=? ORDER BY position",
    )?;
    let list = query.query_map(params![page.chapter.0, page.index], |r| {
        let side = |i: usize| r.get::<_, i64>(i).map(|v| v as f32);
        Ok(Row {
            id: r.get(0)?,
            area: Rect::new(side(1)?, side(2)?, side(3)?, side(4)?),
            vertical: r.get(5)?,
            text: r.get(6)?,
            translation: r.get(7)?,
            target: r.get::<_, Option<String>>(8)?.and_then(|t| t.parse().ok()),
            edited: r.get(9)?,
        })
    })?;
    Ok((version, list.collect::<std::result::Result<_, _>>()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clean::tests::region;

    fn profile() -> (tempfile::TempDir, Store, PageId) {
        let folder = tempfile::tempdir().unwrap();
        let db = Database::open(&folder.path().join("reader.sqlite")).unwrap();
        db.write(|tx| {
            tx.execute_batch(
                "INSERT INTO manga(id,package,source,url,title) VALUES(1,'local',0,'/a','A');
                 INSERT INTO chapter(id,manga,url,title,position,offline,pages) VALUES(5,1,'/a/1','1',0,1,2);",
            )?;
            Ok(())
        })
        .unwrap();
        let store = Store::new(db, folder.path());
        (folder, store, PageId::new(ChapterId(5), 0))
    }
    fn page(texts: &[(&str, f32)]) -> PageText {
        let regions = texts
            .iter()
            .map(|(text, y)| Region {
                text: (*text).to_owned(),
                ..region(Rect::new(10., *y, 80., 40.))
            })
            .collect();
        PageText {
            regions,
            language: Some(Language::Japanese),
            width: 800,
            height: 1200,
        }
    }

    #[test]
    fn corrections_outlive_a_new_reading() {
        let (_folder, store, id) = profile();
        let (old, new) = (ContentHash::of(b"old"), ContentHash::of(b"new"));
        let first = store
            .adopt(
                id,
                &old,
                page(&[("ひみつ", 100.), ("え", 300.), ("ドン", 600.)]),
            )
            .unwrap();
        assert!(first.regions.iter().all(|r| r.id > 0 && r.edited == 0));
        store.correct_text(first.regions[0].id, "秘密").unwrap();
        store
            .correct_translation(first.regions[2].id, "BUM", Language::Italian)
            .unwrap();
        // The same version again.
        let again = store
            .adopt(
                id,
                &old,
                page(&[("ひみつ", 100.), ("え", 300.), ("ドン", 600.)]),
            )
            .unwrap();
        assert_eq!(
            (again.regions[0].text.as_str(), again.regions[0].edited),
            ("秘密", TEXT_EDITED)
        );
        assert_eq!(again.regions[2].translation.as_deref(), Some("BUM"));
        // Another version finds the first balloon a little lower and misses the last.
        let other = store
            .adopt(id, &new, page(&[("ひみっ", 104.), ("え？", 300.)]))
            .unwrap();
        assert_eq!(
            other
                .regions
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            ["秘密", "え？", "ドン"]
        );
        assert_eq!(other.regions[2].edited, TRANSLATION_EDITED);
        assert_eq!(store.count().unwrap(), 1);
    }
    #[test]
    fn machines_do_not_overwrite_people() {
        let (_folder, store, id) = profile();
        let content = ContentHash::of(b"page");
        let mut now = store
            .adopt(id, &content, page(&[("a", 100.), ("b", 300.)]))
            .unwrap();
        store
            .correct_translation(now.regions[0].id, "mine", Language::Italian)
            .unwrap();
        for r in &mut now.regions {
            r.translation = Some("machine".to_owned());
            r.target = Some(Language::English);
        }
        store.save_translation(&now.regions).unwrap();
        let seen = store
            .adopt(id, &content, page(&[("a", 100.), ("b", 300.)]))
            .unwrap();
        assert_eq!(seen.regions[0].translation.as_deref(), Some("mine"));
        assert_eq!(seen.regions[1].translation.as_deref(), Some("machine"));
        // A corrected text needs a new translation, unless that was written by hand too.
        store.correct_text(seen.regions[0].id, "A").unwrap();
        store.correct_text(seen.regions[1].id, "B").unwrap();
        let seen = store
            .adopt(id, &content, page(&[("a", 100.), ("b", 300.)]))
            .unwrap();
        assert_eq!(seen.regions[0].translation.as_deref(), Some("mine"));
        assert_eq!(seen.regions[1].translation, None);
        store.revert(seen.regions[1].id).unwrap();
        let seen = store
            .adopt(id, &content, page(&[("a", 100.), ("b", 300.)]))
            .unwrap();
        assert_eq!(
            (seen.regions[1].text.as_str(), seen.regions[0].text.as_str()),
            ("b", "A")
        );
        assert!(store.correct_text(999, "x").is_err());
    }
    #[test]
    fn what_is_left_to_read() {
        let (_folder, store, id) = profile();
        let content = ContentHash::of(b"page");
        assert_eq!(store.unread(9).unwrap(), [ChapterId(5)]);
        store.adopt(id, &content, page(&[])).unwrap();
        assert_eq!(store.done(ChapterId(5)).unwrap(), [0]);
        store
            .adopt(PageId::new(ChapterId(5), 1), &content, page(&[]))
            .unwrap();
        assert!(store.unread(9).unwrap().is_empty());
        // A chapter that is not in the profile is read all the same.
        let stranger = store
            .adopt(PageId::new(ChapterId(77), 0), &content, page(&[("a", 1.)]))
            .unwrap();
        assert_eq!((stranger.regions.len(), stranger.regions[0].id), (1, 0));
        store.save_page(&content, None, true, &stranger).unwrap();
        assert_eq!(store.page(&content, None, true).unwrap(), Some(stranger));
        assert_eq!(
            store.page(&content, Some(Language::Korean), true).unwrap(),
            None
        );
        let layout = Layout {
            panels: vec![Rect::new(1., 2., 3., 4.)],
            ..Layout::default()
        };
        store.save_layout(id, &content, true, &layout).unwrap();
        assert_eq!(store.layout(&content, true).unwrap(), Some(layout));
        assert_eq!(store.layout(&content, false).unwrap(), None);
    }
}
