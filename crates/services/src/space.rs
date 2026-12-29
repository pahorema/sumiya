//! Room on the disk: saved chapters, what is kept only to be quick, the database itself.
use crate::{App, TaskKind};
use std::time::Duration;
use sumiya_core::{ChapterId, Ctl, MangaId, Priority, Result};
use sumiya_database::Health;
use sumiya_downloads::{ChapterHealth, Export, ExportReport, MoveReport, Target};

/// Files and answers that can always be made or asked for again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CacheKind {
    Covers,
    /// Pages read online and not saved.
    Online,
    /// Pages made better on the graphics card.
    Results,
    /// What is inside the archives of the reader.
    Archives,
    /// Answers of sites, asked again only when they changed.
    Answers,
}
impl CacheKind {
    pub const ALL: [Self; 5] = [
        Self::Covers,
        Self::Online,
        Self::Results,
        Self::Archives,
        Self::Answers,
    ];
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheUse {
    pub kind: CacheKind,
    pub files: u64,
    pub bytes: u64,
    /// What it may grow to, where there is a limit.
    pub limit: Option<u64>,
}

/// A saved chapter that lacks something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Damaged {
    pub chapter: ChapterId,
    pub manga: MangaId,
    pub title: String,
    pub chapter_title: String,
    pub health: ChapterHealth,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedCheck {
    pub checked: u32,
    pub damaged: Vec<Damaged>,
}
/// What came of writing saved chapters again in a smaller format.
#[derive(Clone, Debug, Default)]
pub struct Compressed {
    /// Those with at least a page made smaller.
    pub chapters: u32,
    pub freed: u64,
    pub failed: Vec<(ChapterId, sumiya_core::Error)>,
}
/// Saved chapters that were read to the end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Finished {
    pub chapters: Vec<ChapterId>,
    pub bytes: u64,
    /// Left out: bookmarked, or with a marked page.
    pub kept: u32,
}

impl App {
    pub async fn cache_usage(&self) -> Result<Vec<CacheUse>> {
        let budgets = self.budgets();
        let (files, bytes) = self.downloads().online_usage().await?;
        let app = self.clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                let covers = app.cover_cache().usage()?;
                let results = app.results().usage()?;
                let count = |sql: &str| {
                    app.database().read(|db| {
                        Ok(db.query_row(sql, [], |r| {
                            Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64))
                        })?)
                    })
                };
                let archives =
                    count("SELECT count(*),coalesce(sum(length(data)),0) FROM archive_index")?;
                let answers =
                    count("SELECT count(*),coalesce(sum(length(body)),0) FROM http_cache")?;
                let of = |kind, (files, bytes): (u64, u64), limit| CacheUse {
                    kind,
                    files,
                    bytes,
                    limit,
                };
                Ok(vec![
                    of(
                        CacheKind::Covers,
                        (covers.files, covers.bytes),
                        Some(budgets.covers),
                    ),
                    of(CacheKind::Online, (files, bytes), Some(budgets.online)),
                    of(
                        CacheKind::Results,
                        (results.files, results.bytes),
                        Some(budgets.results),
                    ),
                    of(CacheKind::Archives, archives, None),
                    of(CacheKind::Answers, answers, None),
                ])
            })
            .await
    }
    /// Empty one of them. Returns the bytes given back.
    pub async fn clear_cache(&self, kind: CacheKind) -> Result<u64> {
        if kind == CacheKind::Online {
            return self.downloads().trim_online(0).await;
        }
        let app = self.clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                let table = match kind {
                    CacheKind::Covers => return app.cover_cache().clear(),
                    CacheKind::Results => return app.results().clear(),
                    CacheKind::Archives => ("archive_index", "data"),
                    _ => ("http_cache", "body"),
                };
                app.database().write(|tx| {
                    let (name, column) = table;
                    let sql = format!("SELECT coalesce(sum(length({column})),0) FROM {name}");
                    let bytes: i64 = tx.query_row(&sql, [], |r| r.get(0))?;
                    tx.execute(&format!("DELETE FROM {name}"), [])?;
                    Ok(bytes as u64)
                })
            })
            .await
    }
    /// Start writing to the new folder as soon as the old results have been removed.
    pub async fn move_results(&self, folder: Option<std::path::PathBuf>) -> Result<()> {
        let app = self.clone();
        let target = folder.clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                let next = target.map_or_else(|| app.paths().upscaled(), |f| f.join("Sumiya"));
                std::fs::create_dir_all(&next)?;
                tempfile::NamedTempFile::new_in(&next)?;
                app.results().relocate(next)
            })
            .await?;
        self.change_settings(|s| s.cache.folder = folder);
        Ok(())
    }
    /// The last thing before the end, for those who want it.
    pub(crate) fn clear_on_exit(&self) {
        if !self.settings().privacy.clear_cache_on_exit {
            return;
        }
        let work = async {
            tokio::time::timeout(Duration::from_secs(5), self.downloads().trim_online(0)).await
        };
        match self.exec().block_on(work) {
            Ok(Ok(freed)) => tracing::info!(freed, "pages read online removed"),
            Ok(Err(e)) => tracing::warn!("removing pages read online: {e:#}"),
            Err(_) => tracing::warn!("removing pages read online took too long"),
        }
    }

    async fn saved(&self, target: Target) -> Result<Vec<(ChapterId, MangaId, String, String)>> {
        self.query(move |library| {
            library.database().read(|db| {
                let mut stmt = db.prepare(
                    "SELECT c.id,c.manga,m.title,c.title,m.source FROM chapter c JOIN manga m ON m.id=c.manga
                     WHERE c.offline AND m.source!=0 ORDER BY m.sort_key,m.id,c.position DESC",
                )?;
                let rows = stmt.query_map([], |r| {
                    let one = (ChapterId(r.get(0)?), MangaId(r.get(1)?), r.get(2)?, r.get(3)?);
                    Ok((one, sumiya_core::SourceId(r.get(4)?)))
                })?;
                let mut out = Vec::new();
                for row in rows {
                    let (one, source) = row?;
                    let wanted = match &target {
                        Target::All => true,
                        Target::Title(id) => one.1 == *id,
                        Target::Source(id) => source == *id,
                        Target::Chapters(ids) => ids.contains(&one.0),
                    };
                    if wanted {
                        out.push(one);
                    }
                }
                Ok(out)
            })
        })
        .await
    }
    /// Look at every page of the saved chapters.
    pub async fn check_saved(&self, target: Target) -> Result<SavedCheck> {
        let app = self.clone();
        self.run_task(TaskKind::Verify, |ctl, step| async move {
            let list = app.saved(target).await?;
            let mut out = SavedCheck::default();
            let total = list.len() as u32;
            for (n, (chapter, manga, title, chapter_title)) in list.into_iter().enumerate() {
                ctl.check()?;
                match app.downloads().verify(chapter, &ctl).await {
                    Ok(health) => {
                        out.checked += 1;
                        if !health.is_sound() {
                            out.damaged.push(Damaged {
                                chapter,
                                manga,
                                title,
                                chapter_title,
                                health,
                            });
                        }
                    }
                    Err(e) if e.is_cancelled() || e.message_key() == "error-download-place" => {
                        return Err(e);
                    }
                    // Removed while the others were being looked at.
                    Err(e) => tracing::warn!(chapter = chapter.0, "checking: {e:#}"),
                }
                step(n as u32 + 1, total);
            }
            Ok(out)
        })
        .await
    }
    /// Fetch what is missing or damaged. Returns the chapters that are whole again; the
    /// others say why.
    pub async fn repair_saved(
        &self,
        list: Vec<Damaged>,
    ) -> Result<(u32, Vec<(Damaged, sumiya_core::Error)>)> {
        let app = self.clone();
        self.run_task(TaskKind::Repair, |ctl, step| async move {
            let (mut whole, mut failed) = (0, Vec::new());
            let total = list.len() as u32;
            for (n, one) in list.into_iter().enumerate() {
                ctl.check()?;
                match app.downloads().repair(one.chapter, &ctl).await {
                    Ok(_) => whole += 1,
                    Err(e) if e.is_cancelled() => return Err(e),
                    Err(e) => failed.push((one, e)),
                }
                step(n as u32 + 1, total);
            }
            Ok((whole, failed))
        })
        .await
    }
    /// Write the saved pages again in the format of the settings.
    pub async fn compress_saved(&self, target: Target) -> Result<Compressed> {
        let app = self.clone();
        self.run_task(TaskKind::Compress, |ctl, step| async move {
            let list = app.saved(target).await?;
            let mut out = Compressed::default();
            let total = list.len() as u32;
            // The first chapter alone can take seconds, more on a phone.
            step(0, total);
            for (n, (chapter, ..)) in list.into_iter().enumerate() {
                ctl.check()?;
                match app.downloads().compress_saved(chapter, &ctl).await {
                    Ok(0) => {}
                    Ok(freed) => {
                        out.chapters += 1;
                        out.freed += freed;
                        app.forget_prepared(chapter).await?;
                    }
                    Err(e) if e.is_cancelled() || e.message_key() == "error-download-place" => {
                        return Err(e);
                    }
                    Err(e) => {
                        tracing::warn!(chapter = chapter.0, "compressing: {e:#}");
                        out.failed.push((chapter, e));
                    }
                }
                step(n as u32 + 1, total);
            }
            Ok(out)
        })
        .await
    }
    /// Saved chapters nobody needs any more. Bookmarks and marked pages keep theirs.
    pub async fn finished_saved(&self) -> Result<Finished> {
        self.query(|library| {
            library.flush_progress()?;
            library.database().read(|db| {
                let mut stmt = db.prepare(
                    "SELECT c.id,c.bytes,c.bookmark OR EXISTS(SELECT 1 FROM page_mark p WHERE p.chapter=c.id)
                     FROM chapter c JOIN manga m ON m.id=c.manga
                     WHERE c.offline AND c.finished AND m.source!=0 ORDER BY c.id",
                )?;
                let mut rows = stmt.query([])?;
                let mut out = Finished::default();
                while let Some(r) = rows.next()? {
                    if r.get(2)? {
                        out.kept += 1;
                    } else {
                        out.chapters.push(ChapterId(r.get(0)?));
                        out.bytes += r.get::<_, i64>(1)?.max(0) as u64;
                    }
                }
                Ok(out)
            })
        })
        .await
    }
    /// The saved chapters of one title.
    pub async fn saved_of(&self, manga: MangaId) -> Result<Vec<ChapterId>> {
        Ok(self
            .saved(Target::Title(manga))
            .await?
            .into_iter()
            .map(|(id, ..)| id)
            .collect())
    }
    /// Bring every saved chapter to the folder the settings name.
    pub async fn move_saved(&self, previous: Option<std::path::PathBuf>) -> Result<MoveReport> {
        let app = self.clone();
        self.run_task(TaskKind::Move, |ctl, step| async move {
            let moved = app
                .downloads()
                .relocate(&Target::All, previous, &ctl, Some(step))
                .await;
            #[cfg(target_os = "android")]
            if let Err(e) = app.release_unused(None).await {
                tracing::warn!("checking old download folders: {e:#}");
            }
            moved
        })
        .await
    }
    pub async fn export_saved(&self, job: Export) -> Result<ExportReport> {
        let app = self.clone();
        self.run_task(TaskKind::Export, |ctl, step| async move {
            app.downloads().export(job, &ctl, Some(step)).await
        })
        .await
    }

    pub async fn database_sizes(&self) -> Result<Health> {
        let db = self.database().clone();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || db.sizes())
            .await
    }
    /// Read every page of the database and compare every index with its table.
    pub async fn check_database(&self) -> Result<Health> {
        let app = self.clone();
        self.run_task(TaskKind::Database, |ctl, _| async move {
            let db = app.database().clone();
            app.exec().disk(&ctl, move || db.check()).await
        })
        .await
    }
    /// Give the free space inside the database back to the disk. Returns the bytes.
    pub async fn compact_database(&self) -> Result<u64> {
        let app = self.clone();
        self.run_task(TaskKind::Database, |ctl, _| async move {
            let db = app.database().clone();
            app.exec()
                .disk(&ctl, move || {
                    let before = db.sizes()?;
                    db.compact()?;
                    let after = db.sizes()?;
                    Ok((before.bytes + before.wal_bytes)
                        .saturating_sub(after.bytes + after.wal_bytes))
                })
                .await
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;
    use sumiya_core::MarkKind;
    use sumiya_library::Mark;

    /// Save chapters without a source: real pages where the downloads keep them.
    fn save(b: &Bench, chapter: ChapterId, pages: u32) {
        let mut png = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut png);
        image::ImageEncoder::write_image(
            encoder,
            &[90; 8 * 12 * 3],
            8,
            12,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
        let folder = b.app.paths().chapter(chapter);
        std::fs::create_dir_all(&folder).unwrap();
        for n in 0..pages {
            std::fs::write(folder.join(format!("{n}.img")), &png).unwrap();
        }
        let bytes = png.len() as i64 * i64::from(pages);
        b.app
            .database()
            .write(|tx| {
                tx.execute(
                    "UPDATE chapter SET offline=1,pages=?,bytes=? WHERE id=?",
                    [i64::from(pages), bytes, chapter.0],
                )?;
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn saved_books_provide_their_location_page_sizes_and_cover() {
        for as_cbz in [false, true] {
            let b = Bench::new(1);
            let title = b.titles[0];
            let chapter = b.app.library().chapters(title).unwrap()[0].id;
            save(&b, chapter, 2);
            let folder = b.app.paths().root().join("books");
            b.app.change_settings(|s| {
                s.downloads.folder = Some(folder.clone());
                s.downloads.as_cbz = as_cbz;
                s.network.offline = true;
            });
            assert_eq!(b.run(b.app.move_saved(None)).unwrap().moved, 1);
            let place = b.run(b.app.chapter_place(chapter)).unwrap();
            assert!(
                place
                    .canonicalize()
                    .unwrap()
                    .starts_with(folder.canonicalize().unwrap())
            );
            assert_eq!(place.is_file(), as_cbz);
            let ctl = Ctl::new(Priority::Visible);
            let sizes = b.run(b.app.measure_chapter(chapter, 2, &ctl)).unwrap();
            assert_eq!(sizes[1].size, Some((8, 12)));
            assert_eq!(
                b.run(b.app.cover(title, 120, &ctl)).unwrap().size(),
                (8, 12)
            );
        }
    }

    #[test]
    fn pressure_reduces_the_automatic_page_cache_but_not_an_explicit_limit() {
        let b = Bench::new(0);
        b.app.update_ram(8 << 30, 2 << 30);
        assert_eq!(b.app.budgets().ram, 1 << 30);
        b.app.update_ram(8 << 30, 100 << 20);
        assert_eq!(b.app.budgets().ram, 50 << 20);
        b.app.change_settings(|s| s.cache.ram_mib = Some(256));
        b.app.update_ram(8 << 30, 80 << 20);
        assert_eq!(b.app.budgets().ram, 256 << 20);
    }

    #[test]
    fn compressed_chapters_are_prepared_again() {
        const PREPARED: &str = "enhance:prepared";
        let b = Bench::new(1);
        let chapters = b.app.library().chapters(b.titles[0]).unwrap();
        let (large, small) = (chapters[0].id, chapters[1].id);
        save(&b, large, 2);
        save(&b, small, 1);
        let mut seed = 7u32;
        image::GrayImage::from_fn(200, 300, |x, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Luma([(x / 2) as u8 + (seed >> 29) as u8])
        })
        .save_with_format(b.app.paths().page(large, 0), image::ImageFormat::Png)
        .unwrap();
        let before = [large, small].map(|c| (c, "as they were".to_owned()));
        b.app.database().set(PREPARED, &before).unwrap();
        // Nothing is written again until a format is chosen.
        assert_eq!(
            b.run(b.app.compress_saved(Target::All)).unwrap().chapters,
            0
        );
        // JPEG has nothing to give to a page of a few dozen bytes.
        b.app
            .change_settings(|s| s.downloads.format = sumiya_core::PageFormat::Jpeg);
        let done = b.run(b.app.compress_saved(Target::All)).unwrap();
        assert!(done.chapters == 1 && done.freed > 0 && done.failed.is_empty());
        let left: Vec<(ChapterId, String)> = b.app.database().get(PREPARED).unwrap().unwrap();
        assert_eq!(left, before[1..]);
    }

    #[test]
    fn saved_chapters_are_checked_and_read_ones_found() {
        let b = Bench::new(2);
        let library = b.app.library();
        let (first, second) = (
            library.chapters(b.titles[0]).unwrap(),
            library.chapters(b.titles[1]).unwrap(),
        );
        for c in [&first[0], &first[1], &first[2], &second[0]] {
            save(&b, c.id, 3);
        }
        std::fs::remove_file(b.app.paths().page(first[1].id, 1)).unwrap();
        std::fs::write(b.app.paths().page(second[0].id, 0), b"not a picture").unwrap();
        let check = b.run(b.app.check_saved(Target::All)).unwrap();
        assert_eq!(check.checked, 4);
        let found: Vec<_> = check
            .damaged
            .iter()
            .map(|d| (d.chapter, d.health.missing.len(), d.health.damaged.len()))
            .collect();
        assert_eq!(found, [(first[1].id, 1, 0), (second[0].id, 0, 1)]);
        assert_eq!(
            b.run(b.app.check_saved(Target::Title(b.titles[0])))
                .unwrap()
                .checked,
            3
        );
        // Without a source nothing can be fetched again, and that is said.
        let (whole, failed) = b.run(b.app.repair_saved(check.damaged)).unwrap();
        assert_eq!((whole, failed.len()), (0, 2));

        library
            .mark(&[first[0].id, first[1].id, second[0].id], Mark::Read)
            .unwrap();
        library.mark(&[second[0].id], Mark::Bookmark).unwrap();
        library
            .add_page_mark(first[1].id, 0, MarkKind::Favourite, "")
            .unwrap();
        let done = b.run(b.app.finished_saved()).unwrap();
        assert_eq!((done.chapters, done.kept), (vec![first[0].id], 2));
        assert!(done.bytes > 0);
        assert_eq!(b.run(b.app.saved_of(b.titles[0])).unwrap().len(), 3);
    }

    #[test]
    fn new_results_go_to_the_chosen_folder_without_restarting() {
        let b = Bench::new(0);
        let folder = b.app.paths().root().join("new");
        let old = b.app.results().put("one", &[1]).unwrap();
        b.run(b.app.move_results(Some(folder.clone()))).unwrap();
        assert!(!old.exists());
        let new = b.app.results().put("two", &[2]).unwrap();
        assert!(new.starts_with(folder.join("Sumiya")));
        b.run(b.app.move_results(None)).unwrap();
        assert!(!new.exists());
        assert!(
            b.app
                .results()
                .put("three", &[3])
                .unwrap()
                .starts_with(b.app.paths().upscaled())
        );
    }

    #[test]
    fn caches_are_measured_and_emptied() {
        let b = Bench::new(1);
        b.app
            .database()
            .write(|tx| {
                tx.execute(
                    "INSERT INTO archive_index VALUES('C:/a.cbz',1,1,1,'12345',1)",
                    [],
                )?;
                tx.execute(
                    "INSERT INTO http_cache VALUES('https://example.org',NULL,NULL,1,1,x'010203')",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        b.app.cover_cache().put("1-1", &[7; 100]).unwrap();
        let sizes = || {
            b.run(b.app.cache_usage())
                .unwrap()
                .iter()
                .map(|u| (u.files, u.bytes))
                .collect::<Vec<_>>()
        };
        assert_eq!(sizes(), [(1, 100), (0, 0), (0, 0), (1, 5), (1, 3)]);
        for (kind, freed) in CacheKind::ALL.into_iter().zip([100, 0, 0, 5, 3]) {
            assert_eq!(b.run(b.app.clear_cache(kind)).unwrap(), freed, "{kind:?}");
        }
        assert_eq!(sizes(), [(0, 0); 5]);
        assert!(b.run(b.app.check_database()).unwrap().ok);
        b.run(b.app.compact_database()).unwrap();
    }
}
