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
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
};
use sumiya_cache::DiskCache;
use sumiya_core::{
    ChapterId, ContentHash, Error, ErrorKind, PageId, Result, Timestamp, text::edit_distance,
};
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
    /// SQLite can reuse a deleted id while a dialog in another window still
    /// refers to it. Only this running application has such dialogs.
    last_id: Arc<AtomicI64>,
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
        Self {
            db,
            files,
            last_id: Arc::default(),
        }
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
    pub fn page(&self, key: &ContentHash) -> Result<Option<PageText>> {
        self.load(&key.to_string())
    }
    pub fn save_page(&self, key: &ContentHash, page: &PageText) -> Result<()> {
        self.save(&key.to_string(), page)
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
        Ok(found.filter(|f| f.len() == lines.len() && f.iter().all(|l| !l.trim().is_empty())))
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

    /// Earlier versions appended unmatched corrections in the coordinates
    /// of the crop in which they were made, not necessarily the last one read.
    pub fn restore_origin(
        &self,
        page: PageId,
        crop: impl FnOnce() -> Result<Option<(ContentHash, u32, u32)>>,
    ) -> Result<()> {
        let old: Option<String> = self.db.read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT engine FROM ocr_page WHERE chapter=?1 AND page=?2
                 AND length(engine)=length(?3)+17 AND EXISTS (SELECT 1 FROM ocr_region
                    WHERE chapter=?1 AND page=?2 AND edited<>0)",
                )?
                .query_row(params![page.chapter.0, page.index, read::ENGINE], |r| {
                    r.get(0)
                })
                .optional()?)
        })?;
        let Some(old) = old else { return Ok(()) };
        let Some((hash, left, top)) = crop()? else {
            return Ok(());
        };
        let cropped = version(read::ENGINE, &hash) == old;
        self.db.write(|tx| {
            let (current, saved) = rows(tx, page)?;
            if current.as_deref() != Some(&old) {
                return Ok(());
            }
            let mut shift = tx.prepare_cached("UPDATE ocr_region SET x=x+?,y=y+? WHERE id=?")?;
            let direction = if cropped { -1. } else { 1. };
            let (dx, dy) = (left as f32 * direction, top as f32 * direction);
            let mut moved = false;
            for (i, row) in saved.iter().enumerate() {
                if cropped != from_other_crop(&saved, i, dx, dy) {
                    shift.execute(params![left, top, row.id])?;
                    moved = true;
                }
            }
            if moved {
                tx.execute(
                    "UPDATE ocr_page SET engine=engine||' original' WHERE chapter=? AND page=?",
                    params![page.chapter.0, page.index],
                )?;
            }
            Ok(())
        })
    }

    /// Bring together what the networks read and what the profile has: corrections stay,
    /// whatever version of the networks found the text around them.
    pub fn adopt(&self, page: PageId, key: &ContentHash, mut read: PageText) -> Result<PageText> {
        let version = format!("{} {key}", read::ENGINE);
        known(self.db.write(|tx| {
            let (previous, old) = rows(tx, page)?;
            let n = read.regions.len();
            let language = read.language.map_or("", Language::code);
            let same = previous.as_deref() == Some(version.as_str());
            let legacy = previous.as_deref().is_some_and(|s| {
                s.starts_with(read::ENGINE) && s.len() == read::ENGINE.len() + 17
            });
            // A detector can find fewer balloons under the same key. An edited
            // tail alone is not evidence that the first rows are still aligned.
            if (same || legacy && old.len() == n && tx.query_row(
                "SELECT language=? FROM ocr_page WHERE chapter=? AND page=?",
                params![language, page.chapter.0, page.index], |r| r.get::<_, bool>(0),
            )?) && old.get(n..).is_some_and(|tail| tail.iter().all(|r| r.edited != 0))
                && old.iter().zip(&read.regions).all(|(row, r)| {
                    whole(&row.area) == whole(&r.area)
                        && (row.edited & TEXT_EDITED != 0 || row.text == r.text)
                })
            {
                if legacy {
                    tx.execute("UPDATE ocr_page SET engine=? WHERE chapter=? AND page=?",
                        params![version, page.chapter.0, page.index])?;
                }
                let mut rows = old.into_iter();
                for (region, mut row) in read.regions.iter_mut().zip(&mut rows) {
                    // Older answers to long lines could stop at the token limit.
                    if legacy && row.edited & TRANSLATION_EDITED == 0
                        && row.translation.is_some() && row.text.chars().nth(50).is_some()
                    {
                        tx.execute("UPDATE ocr_region SET translation=NULL,target=NULL WHERE id=?", [row.id])?;
                        row.translation = None;
                        row.target = None;
                    }
                    row.apply(region);
                }
                read.regions.extend(rows.map(Row::alone));
                return Ok(());
            }
            tx.execute(
                "INSERT INTO ocr_page(chapter,page,engine,language,done) VALUES(?,?,?,?,?)
                 ON CONFLICT(chapter,page) DO UPDATE SET engine=excluded.engine,language=excluded.language,done=excluded.done",
                params![page.chapter.0, page.index, version, language, Timestamp::now().0],
            )?;
            let mut unchanged = HashMap::new();
            let mut mine = Vec::new();
            for row in old {
                if row.edited == 0 {
                    unchanged.insert(whole(&row.area), row);
                } else {
                    mine.push(row);
                }
            }
            for region in &mut read.regions {
                region.id = unchanged.remove(&whole(&region.area))
                    .filter(|row| row.text == region.text)
                    .map_or(0, |row| row.id);
                let best = (0..mine.len()).max_by(|a, b| {
                    mine[*a].area.likeness(&region.area).total_cmp(&mine[*b].area.likeness(&region.area))
                });
                if let Some(i) = best.filter(|i| mine[*i].area.likeness(&region.area) > 0.3) {
                    let row = mine.swap_remove(i);
                    row.apply(region);
                    // The surrounding dialogue or the source language changed.
                    if region.edited & TRANSLATION_EDITED == 0 {
                        region.translation = None;
                        region.target = None;
                    }
                }
            }
            // A corrected balloon the new version no longer finds is still the reader's work.
            read.regions.extend(mine.into_iter().map(Row::alone));
            // Keep ids with the same balloons across changes of direction.
            // New balloons get ids above every one issued in this session.
            let highest: i64 = tx.prepare_cached("SELECT coalesce(max(id),0) FROM ocr_region")?
                .query_row([], |r| r.get(0))?;
            let mut last = highest.max(self.last_id.load(Ordering::Relaxed));
            tx.execute("DELETE FROM ocr_region WHERE chapter=? AND page=?", params![page.chapter.0, page.index])?;
            let mut add = tx.prepare_cached(
                "INSERT INTO ocr_region(id,chapter,page,position,x,y,w,h,vertical,text,translation,target,edited)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
            )?;
            for (i, r) in read.regions.iter_mut().enumerate() {
                if r.id == 0 {
                    last += 1;
                    r.id = last;
                }
                let [x, y, w, h] = whole(&r.area);
                add.execute(params![
                    r.id, page.chapter.0, page.index, i as i64, x, y, w, h, r.vertical, r.text, r.translation,
                    r.target.map(Language::code), r.edited,
                ])?;
            }
            self.last_id.store(last, Ordering::Relaxed);
            Ok(())
        }))?;
        Ok(read)
    }

    /// Keep machine translations, except where the reader wrote one.
    pub fn save_translation(&self, regions: &[Region]) -> Result<()> {
        self.db.write(|tx| {
            let mut set = tx.prepare_cached(
                "UPDATE ocr_region SET translation=?2,target=?3 WHERE id=?1 AND edited&2=0 AND text=?4
                 AND (translation IS NOT ?2 OR target IS NOT ?3)",
            )?;
            for r in regions.iter().filter(|r| r.id != 0) {
                set.execute(params![r.id, r.translation, r.target.map(Language::code), r.text])?;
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
/// The file and the rows must agree about what determines reading order.
pub fn page_key(
    content: &ContentHash,
    hint: Option<Language>,
    rtl: bool,
    panels: bool,
) -> ContentHash {
    let parts = [
        read::ENGINE.as_bytes(),
        hint.map_or("", Language::code).as_bytes(),
        if rtl { b"rtl" } else { b"ltr" },
    ];
    // Keep the existing file key for readings without a panel detector.
    ContentHash::of_parts(
        parts
            .into_iter()
            .chain(panels.then_some(panels::ENGINE.as_bytes()))
            .chain([content.bytes().as_slice()]),
    )
}
fn line_key(voice: &str, from: Language, to: Language, lines: &[String]) -> String {
    let content = ContentHash::of_parts(lines.iter().map(String::as_bytes));
    // Older answers may have stopped at the token limit without a stop token.
    key(&[voice, from.code(), to.code(), "complete"], &content)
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
/// Only appended corrections can have come from the other crop. The two readings of a
/// balloon are a few pixels apart; the caption beside it says something else.
fn from_other_crop(rows: &[Row], index: usize, dx: f32, dy: f32) -> bool {
    let Row { area, text, .. } = &rows[index];
    let there = area.moved(dx, dy);
    let near = |a: &Rect| {
        let right = a.x + a.w - there.x - there.w;
        let bottom = a.y + a.h - there.y - there.h;
        [a.x - there.x, a.y - there.y, right, bottom]
            .iter()
            .all(|d| d.abs() <= 8.)
    };
    let alike = |other: &str| {
        let longest = text.chars().count().max(other.chars().count());
        2 * edit_distance(text, other) <= longest
    };
    rows[index..].iter().all(|r| r.edited != 0)
        && rows[..index]
            .iter()
            .any(|r| r.edited == 0 && near(&r.area) && alike(&r.text))
        && !rows[..index]
            .iter()
            .any(|r| r.edited == 0 && r.area.likeness(area) > 0.3)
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
        let mut saved = other.clone();
        saved.regions[1].translation = Some("Eh?".into());
        saved.regions[1].target = Some(Language::Italian);
        store.save_translation(&saved.regions).unwrap();
        let again = store
            .adopt(id, &new, page(&[("ひみっ", 104.), ("え？", 300.)]))
            .unwrap();
        assert_eq!(again, saved);
        assert_eq!(store.count().unwrap(), 1);
    }
    #[test]
    fn a_new_reading_keeps_corrections_on_their_balloons() {
        let (_folder, store, id) = profile();
        let content = ContentHash::of(b"page");
        let old = page(&[("a", 100.), ("b", 300.), ("c", 500.)]);
        let key = |rtl| page_key(&content, None, rtl, false);
        let mut read = store.adopt(id, &key(false), old.clone()).unwrap();
        store.correct_text(read.regions[0].id, "mine").unwrap();
        store
            .correct_translation(read.regions[1].id, "io", Language::Italian)
            .unwrap();
        read.regions[2].translation = Some("old".into());
        read.regions[2].target = Some(Language::Italian);
        store.save_translation(&read.regions).unwrap();
        assert_eq!(store.done(id.chapter).unwrap(), [0]);
        let mut reversed = old;
        reversed.regions.reverse();
        let again = store.adopt(id, &key(true), reversed).unwrap();
        assert_eq!(again.regions[2].text, "mine");
        assert_eq!(again.regions[1].translation.as_deref(), Some("io"));
        assert_eq!(again.regions[0].translation, None);
        let mut translated = again;
        translated.regions[0].translation = Some("old".into());
        translated.regions[0].target = Some(Language::Italian);
        store.save_translation(&translated.regions).unwrap();
        let korean = page_key(&content, Some(Language::Korean), true, false);
        let mut fresh = page(&[("안녕", 500.), ("b", 300.), ("a", 100.)]);
        fresh.language = Some(Language::Korean);
        let again = store.adopt(id, &korean, fresh).unwrap();
        assert_eq!(again.regions[0].translation, None);
        assert_eq!(again.regions[1].translation.as_deref(), Some("io"));
        assert_eq!(again.regions[2].text, "mine");
        let (_, rows) = store.db.read(|db| rows(db, id)).unwrap();
        assert_eq!(rows[0].text, "안녕");
    }

    #[test]
    fn a_correction_on_a_legacy_crop_moves_to_the_full_page_once() {
        let (_folder, store, id) = profile();
        let crop = ContentHash::of(b"cropped");
        let page_key = page_key(&ContentHash::of(b"full"), None, false, false);
        let old = store.adopt(id, &crop, page(&[("a", 100.)])).unwrap();
        store.correct_text(old.regions[0].id, "mine").unwrap();
        store
            .correct_translation(old.regions[0].id, "io", Language::Italian)
            .unwrap();
        store
            .db
            .write(|tx| {
                tx.execute(
                    "UPDATE ocr_page SET engine=?",
                    [version(read::ENGINE, &crop)],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(store.done(id.chapter).unwrap(), [0]);
        store
            .restore_origin(id, || Ok(Some((page_key, 10, 5))))
            .unwrap();
        for _ in 0..2 {
            store
                .restore_origin(id, || Ok(Some((crop, 60, 80))))
                .unwrap();
        }
        let mut full = page(&[("a", 180.)]);
        full.regions[0].area.x += 60.;
        let adopted = store.adopt(id, &page_key, full).unwrap();
        assert_eq!(adopted.regions.len(), 1);
        assert_eq!(adopted.regions[0].text, "mine");
        assert_eq!(adopted.regions[0].translation.as_deref(), Some("io"));
        assert_eq!(store.done(id.chapter).unwrap(), [0]);
    }

    #[test]
    fn corrections_follow_the_balloon_across_crops_directions_and_changed_detections() {
        let (_folder, store, mut id) = profile();
        let full = ContentHash::of(b"full");
        let crop = ContentHash::of(b"crop");
        let raw = |cropped: bool| {
            let mut raw = page(&[
                ("first line", 100.),
                ("second line", 400.),
                ("third line", 750.),
            ]);
            for r in &mut raw.regions {
                r.area.x = 300.;
                if cropped {
                    // The two pictures are not reduced by the same amount.
                    r.area = r.area.moved(-58., -83.);
                    r.area.w += 2.;
                }
            }
            raw
        };
        for corrected in [false, true] {
            for last in [false, true] {
                for count in [2, 3, 4] {
                    id.index += 1;
                    // Reproduce the old rows, including corrections appended
                    // in the coordinates of the other crop.
                    let hash = |cropped| if cropped { crop } else { full };
                    let first = store.adopt(id, &hash(corrected), raw(corrected)).unwrap();
                    store
                        .correct_text(first.regions[1].id, "second line!")
                        .unwrap();
                    store
                        .correct_translation(first.regions[2].id, "C MINE", Language::Italian)
                        .unwrap();
                    store.adopt(id, &hash(last), raw(last)).unwrap();
                    store
                        .db
                        .write(|tx| {
                            tx.execute(
                                "UPDATE ocr_page SET engine=? WHERE chapter=? AND page=?",
                                params![version(read::ENGINE, &hash(last)), id.chapter.0, id.index],
                            )?;
                            Ok(())
                        })
                        .unwrap();
                    store
                        .restore_origin(id, || Ok(Some((crop, 60, 80))))
                        .unwrap();
                    let key = |rtl| page_key(&full, None, rtl, true);
                    let shown = store.adopt(id, &key(false), raw(false)).unwrap();
                    assert_eq!(shown.regions.len(), 3);
                    let a = shown.regions[0].id;
                    let mut next = raw(false);
                    if count == 2 {
                        next.regions.remove(0);
                    } else if count == 4 {
                        next.regions.push(region(Rect::new(500., 50., 80., 40.)));
                    }
                    // A fresh run under the same key can lose the first balloon.
                    let again = store.adopt(id, &key(false), next.clone()).unwrap();
                    assert_eq!(again.regions.len(), count);
                    next.regions.reverse();
                    store.adopt(id, &key(true), next.clone()).unwrap();
                    // A dialog in another window still holds the old id.
                    assert_eq!(store.correct_text(a, "A MINE").is_ok(), count != 2);
                    let after = store.adopt(id, &key(true), next).unwrap();
                    assert_eq!(after.regions.len(), count);
                    let at = |y| after.regions.iter().find(|r| r.area.y == y).unwrap();
                    assert_eq!(at(400.).text, "second line!");
                    assert_eq!(at(750.).translation.as_deref(), Some("C MINE"));
                    assert_eq!(at(750.).text, "third line");
                    if count != 2 {
                        assert_eq!(at(100.).text, "A MINE");
                    } else {
                        store.adopt(id, &key(false), raw(false)).unwrap();
                        assert!(store.revert(a).is_err());
                    }
                }
            }
        }
    }

    #[test]
    fn neighbouring_captions_and_columns_do_not_take_each_others_corrections() {
        let row = |area, edited, text| Row {
            area,
            edited,
            id: 0,
            text,
            vertical: false,
            translation: None,
            target: None,
        };
        let check = |areas: &[Rect], mine: usize, left: f32, top: f32| {
            let rows: Vec<_> = areas
                .iter()
                .enumerate()
                .map(|(i, &area)| row(area, i64::from(i == mine), i.to_string().repeat(4)))
                .collect();
            for direction in [-1., 1.] {
                assert!(
                    !from_other_crop(&rows, mine, left * direction, top * direction),
                    "balloon {mine} of {areas:?}, margins {left}, {top}"
                );
            }
        };
        for mine in 0..2 {
            let captions = [400., 472., 900.].map(|y| Rect::new(300., y, 200., 60.));
            check(&captions, mine, 60., 80.);
            check(&captions, mine, 0., 70.);
            let columns = [
                Rect::new(500., 300., 60., 200.),
                Rect::new(572., 310., 60., 200.),
            ];
            check(&columns, mine, 70., 40.);
        }
        let mut seed = 7u64;
        let mut next = |n: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for _ in 0..4000 {
            let mut areas = Vec::with_capacity(8);
            while areas.len() < 8 {
                let (w, h) = (60. + next(140) as f32, 50. + next(150) as f32);
                let r = Rect::new(130. + next(800) as f32, 130. + next(1200) as f32, w, h);
                if areas.iter().all(|a| r.grown(4.).shared(a) == 0.) {
                    areas.push(r);
                }
            }
            check(
                &areas,
                next(8) as usize,
                20. + next(100) as f32,
                20. + next(100) as f32,
            );
        }
    }

    #[test]
    fn only_long_machine_answers_are_retried_on_upgrade() {
        let (_folder, store, id) = profile();
        let long = "物語".repeat(40);
        let raw = page(&[(&long, 100.), (&long, 300.), ("small", 500.)]);
        let key = ContentHash::of(b"page");
        let mut old = store.adopt(id, &key, raw.clone()).unwrap();
        for r in &mut old.regions {
            r.translation = Some("old".into());
            r.target = Some(Language::English);
        }
        store.save_translation(&old.regions).unwrap();
        store
            .correct_translation(old.regions[1].id, "mine", Language::English)
            .unwrap();
        store
            .db
            .write(|tx| {
                tx.execute(
                    "UPDATE ocr_page SET engine=?",
                    [version(read::ENGINE, &key)],
                )?;
                Ok(())
            })
            .unwrap();
        for _ in 0..2 {
            let now = store.adopt(id, &key, raw.clone()).unwrap();
            assert_eq!(now.regions[0].translation, None);
            assert_eq!(now.regions[1].translation.as_deref(), Some("mine"));
            assert_eq!(now.regions[2].translation.as_deref(), Some("old"));
        }
    }

    #[test]
    fn a_saved_layout_adopts_legacy_text_and_translations_without_a_card() {
        use sumiya_core::{Ctl, Paths, Picture, Priority, Settings};
        use sumiya_exec::{Exec, ExecConfig};
        let (folder, initial, id) = profile();
        let paths = Paths::single(folder.path());
        let store = Store::new(initial.db.clone(), &paths.cache());
        let exec = Exec::new(ExecConfig::default()).unwrap();
        let root = folder.path().to_owned();
        let ai = crate::Ai::new(
            exec.clone(),
            initial.db,
            &paths,
            None,
            Arc::new(|| Arc::new(Settings::default())),
            Arc::new(move |_| Some(root.clone())),
        );
        let picture = Picture::solid(800, 1200, [255; 4]).unwrap();
        let size = [800u32.to_le_bytes(), 1200u32.to_le_bytes()];
        let content = ContentHash::of_parts([size.as_flattened(), picture.pixels()]);
        let plain = page_key(&content, None, true, false);
        let raw = page(&[("a", 100.), ("b", 400.)]);
        store.save_page(&plain, &raw).unwrap();
        store
            .save_layout(
                id,
                &content,
                true,
                &Layout {
                    panels: raw.regions.iter().map(|r| r.area).collect(),
                    ..Layout::default()
                },
            )
            .unwrap();
        let mut saved = store.adopt(id, &plain, raw.clone()).unwrap();
        saved.regions[0].translation = Some("old answer".into());
        saved.regions[0].target = Some(Language::English);
        store.save_translation(&saved.regions).unwrap();
        store
            .db
            .write(|tx| {
                tx.execute(
                    "UPDATE ocr_page SET engine=?",
                    [version(read::ENGINE, &content)],
                )?;
                Ok(())
            })
            .unwrap();
        let adopted = exec
            .block_on(ai.text(id, &picture, None, true, &Ctl::new(Priority::Visible)))
            .unwrap();
        assert_eq!(adopted, saved);
        assert_eq!(
            store.page(&page_key(&content, None, true, true)).unwrap(),
            Some(raw)
        );
        store
            .correct_translation(saved.regions[1].id, "mine", Language::English)
            .unwrap();
        let translated = exec
            .block_on(ai.translated(
                id,
                &picture,
                None,
                true,
                Language::English,
                &Ctl::new(Priority::Visible),
            ))
            .unwrap();
        assert_eq!(
            translated.regions[0].translation.as_deref(),
            Some("old answer")
        );
        assert_eq!(translated.regions[1].translation.as_deref(), Some("mine"));
        exec.shutdown(std::time::Duration::from_secs(5));
    }

    #[test]
    fn a_reading_without_panels_is_not_used_after_the_detector_is_installed() {
        let (_folder, store, _) = profile();
        let content = ContentHash::of(b"page");
        let plain = page_key(&content, None, true, false);
        let with_panels = page_key(&content, None, true, true);
        let text = page(&[("a", 20.), ("b", 60.)]);
        store.save_page(&plain, &text).unwrap();
        assert_eq!(store.page(&with_panels).unwrap(), None);
        assert_eq!(store.page(&plain).unwrap(), Some(text));
    }

    #[test]
    fn a_translation_in_flight_cannot_undo_a_correction() {
        let (_folder, store, id) = profile();
        let key = ContentHash::of(b"reading");
        let raw = page(&[("a", 100.)]);
        let mut stale = store.adopt(id, &key, raw.clone()).unwrap();
        store.correct_text(stale.regions[0].id, "new").unwrap();
        stale.regions[0].translation = Some("old".into());
        stale.regions[0].target = Some(Language::Italian);
        store.save_translation(&stale.regions).unwrap();
        let now = store.adopt(id, &key, raw).unwrap();
        assert_eq!(now.regions[0].text, "new");
        assert_eq!(now.regions[0].translation, None);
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
        let key = page_key(&content, None, true, false);
        store.save_page(&key, &stranger).unwrap();
        assert_eq!(store.page(&key).unwrap(), Some(stranger));
        assert_eq!(
            store
                .page(&page_key(&content, Some(Language::Korean), true, false))
                .unwrap(),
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
