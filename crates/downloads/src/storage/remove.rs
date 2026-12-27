//! A chapter moves aside in one rename. Only after the database commits may any
//! page be unlinked. The receipt lives in the profile, even for removable disks.
use super::{
    Downloads, Inner, OLD, Placed, Spot, forget_cache, gone, placed, profile_number,
    remove_outside, remove_pages, tidy_parents,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use sumiya_core::{ChapterId, Context, Error, ErrorKind, Event, MangaId, Result, ensure};
use sumiya_database::{params, rusqlite};

#[derive(Serialize, Deserialize)]
struct Removal {
    chapter: ChapterId,
    location: Option<PathBuf>,
    pages: u32,
    directory: String,
    committed: bool,
}

fn lock(i: &Inner, name: &str) -> Result<fs::File> {
    let tmp = i.paths.temp();
    fs::create_dir_all(&tmp)?;
    Ok(fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(tmp.join(name))?)
}

fn key(chapter: ChapterId) -> String {
    format!("downloads/removing/{chapter}")
}

/// A page request can recreate the chapter folder after the rename. Keep pages
/// that arrived meanwhile and bring the missing files back without overwriting.
fn restore_folder(book: &Path, original: &Path, profile: bool) -> Result<()> {
    for entry in fs::read_dir(book)? {
        let entry = entry?;
        let name = entry.file_name();
        let target = original.join(&name);
        if !target.try_exists()? && !target.is_symlink() {
            fs::rename(entry.path(), target)?;
        } else if profile
            && name.to_str().and_then(profile_number).is_some()
            && entry.file_type()?.is_file()
            && target.symlink_metadata()?.is_file()
        {
            fs::remove_file(entry.path())?;
        }
    }
    // A name collision involving the reader's own files keeps the receipt.
    gone(fs::remove_dir(book))
}

impl Removal {
    fn original(&self, i: &Inner) -> PathBuf {
        self.location
            .clone()
            .unwrap_or_else(|| i.paths.chapter(self.chapter))
    }

    fn stage(
        i: &Inner,
        chapter: ChapterId,
        row: &Placed,
        before: Option<i64>,
    ) -> Result<Option<Self>> {
        let path = match &row.spot {
            Spot::Archive(p) | Spot::Folder(p) | Spot::Profile(p) => p,
        };
        let parent = path
            .parent()
            .or_kind(ErrorKind::Invalid, "chapter has no parent")?;
        let present = match path.symlink_metadata() {
            Ok(meta) => {
                ensure!(
                    if matches!(row.spot, Spot::Archive(_)) {
                        meta.is_file()
                    } else {
                        meta.is_dir()
                    },
                    Conflict,
                    "chapter changed type"
                );
                // A recent save wins over an older visit, even after clearing the queue.
                if let Some(limit) = before
                    && meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .is_none_or(|age| age.as_secs() as i64 > limit)
                {
                    return Ok(None);
                }
                true
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if before.is_some() {
                    return Ok(None);
                }
                false
            }
            Err(e) => return Err(e.into()),
        };
        if let Some(path) = row.spot.location() {
            i.shelf.close(path);
        }
        // Missing files need no rename, but the row may still need forgetting.
        let stage = present
            .then(|| {
                tempfile::Builder::new()
                    .prefix(".sumiya-")
                    .suffix(".deleting")
                    .tempdir_in(parent.canonicalize()?)
            })
            .transpose()?;
        let pending = Self {
            chapter,
            location: row.spot.location().map(Path::to_owned),
            pages: row.pages.unwrap_or(0),
            directory: stage
                .as_ref()
                .map(|d| d.path().file_name().unwrap().to_string_lossy().into_owned())
                .unwrap_or_default(),
            committed: false,
        };
        let receipt = serde_json::to_string(&pending)?;
        i.db.write(|tx| {
            let saved = tx.execute(
                "INSERT OR IGNORE INTO setting(key,value) SELECT ?1,?2 FROM chapter
                 WHERE id=?3 AND offline=?4 AND location IS ?5 AND pages IS ?6",
                params![
                    key(chapter),
                    receipt,
                    chapter.0,
                    row.offline,
                    row.spot.location().and_then(Path::to_str),
                    row.pages
                ],
            )?;
            ensure!(
                saved == 1,
                Conflict,
                "chapter {chapter} changed before deletion"
            );
            Ok(())
        })?;
        if let Some(stage) = stage {
            let dir = stage.keep();
            let original = dir.with_file_name(path.file_name().unwrap());
            if let Err(e) = fs::rename(original, dir.join("book")) {
                let _ = fs::remove_dir(dir);
                i.db.forget(&key(chapter))?;
                return Err(e.into());
            }
        }
        Ok(Some(pending))
    }

    fn commit(
        &mut self,
        i: &Inner,
        row: &Placed,
        eligible: Option<(&str, i64)>,
    ) -> Result<Option<u64>> {
        let id = self.chapter.0;
        if self.location.is_some() {
            // A stale working copy must not become the pages of the online chapter.
            remove_pages(&i.paths.chapter(self.chapter))?;
        }
        let bytes = i.db.write(|tx| {
            if let Some((sql, before)) = eligible && !tx.prepare_cached(sql)?
                .query_row(params![before, id], |r| r.get::<_, bool>(0))? {
                return Ok(None);
            }
            let bytes: i64 = tx.query_row("SELECT bytes FROM chapter WHERE id=?", [id], |r| r.get(0))?;
            let changed = tx.execute(
                "UPDATE chapter SET offline=0,bytes=0,location=NULL WHERE id=? AND offline=? AND location IS ? AND pages IS ?",
                params![id, row.offline, self.location.as_deref().and_then(Path::to_str), row.pages],
            )?;
            ensure!(changed == 1, Conflict, "chapter {id} changed during deletion");
            tx.execute("DELETE FROM download WHERE chapter=?", [id])?;
            forget_cache(tx, self.chapter)?;
            tx.execute("UPDATE setting SET value=json_set(value,'$.committed',json('true')) WHERE key=?", [key(self.chapter)])?;
            Ok(Some(bytes as u64))
        })?;
        self.committed = bytes.is_some();
        Ok(bytes)
    }

    /// Put back either the entire book or just the reader's additions. Leave the
    /// receipt for the next start if the disk disappeared or a page is still busy.
    fn finish(&self, i: &Inner, root: Option<&Path>) -> Result<()> {
        if !self.directory.is_empty() {
            let original = self.original(i);
            let parent = original
                .parent()
                .or_kind(ErrorKind::Invalid, "missing parent")?
                .canonicalize()?;
            let original = parent.join(
                original
                    .file_name()
                    .or_kind(ErrorKind::Invalid, "missing chapter name")?,
            );
            ensure!(
                self.directory.starts_with(".sumiya-")
                    && self.directory.ends_with(".deleting")
                    && !self.directory.contains(['/', '\\']),
                Invalid,
                "invalid staging directory"
            );
            let dir = parent.join(&self.directory);
            let book = dir.join("book");
            ensure!(
                !dir.is_symlink() && !book.is_symlink(),
                Conflict,
                "staged chapter is a link"
            );
            if self.committed {
                let staged = match &self.location {
                    None => Spot::Profile(book.clone()),
                    Some(path)
                        if path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("cbz")) =>
                    {
                        Spot::Archive(book.clone())
                    }
                    Some(_) => Spot::Folder(book.clone()),
                };
                remove_outside(&staged, None, self.pages)?;
            }
            if book.try_exists()? {
                ensure!(!original.is_symlink(), Conflict, "chapter is a link");
                if !original.try_exists()? {
                    fs::rename(&book, &original)?;
                } else if !self.committed && book.is_dir() && original.is_dir() {
                    restore_folder(&book, &original, self.location.is_none())?;
                } else {
                    return Err(Error::new(ErrorKind::Conflict, "chapter name in use"));
                }
            } else if !self.committed {
                // An unmounted disk can leave its mount point in place.
                ensure!(
                    original.try_exists()? && !original.is_symlink(),
                    Storage,
                    "chapter disk unavailable"
                );
            }
            gone(fs::remove_dir(dir))?;
        }
        i.db.forget(&key(self.chapter))?;
        if self.committed
            && let Some(path) = &self.location
        {
            tidy_parents(path, root);
        }
        Ok(())
    }
}

pub(super) fn recover(i: &Inner, external: bool) -> Result<()> {
    let recovery = lock(i, "recover-removals")?;
    let guard = lock(i, "removals")?;
    for file in [&recovery, &guard] {
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(()),
            Err(fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    let pending = i.db.read(|db| {
        Ok(db
            .prepare(
                "SELECT value FROM setting WHERE key GLOB 'downloads/removing/*'
                      AND (json_extract(value,'$.location') IS NOT NULL)=?",
            )?
            .query_map([external], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    })?;
    // Only the snapshot requires quiet. Each receipt already excludes a second
    // removal of that chapter while its disk is being reached.
    drop(guard);
    let settings = (i.settings)();
    for value in pending {
        let item: Removal = serde_json::from_str(&value)?;
        if let Err(e) = item.finish(i, settings.downloads.folder.as_deref()) {
            tracing::warn!(
                chapter = item.chapter.0,
                "finishing an interrupted removal: {e:#}"
            );
        }
    }
    Ok(())
}

impl Downloads {
    pub(super) fn remove_chapters(
        &self,
        chapters: Vec<ChapterId>,
        before: Option<i64>,
    ) -> Result<(u64, u32)> {
        if chapters.is_empty() {
            return Ok((0, 0));
        }
        let i = &self.0;
        let guard = lock(i, "removals")?;
        guard
            .try_lock_shared()
            .map_err(|e| Error::new(ErrorKind::Busy, e.to_string()))?;
        let settings = (i.settings)();
        let root = settings.downloads.folder.as_deref();
        let eligible = before
            .map(|_| format!("SELECT EXISTS(SELECT 1 FROM chapter c WHERE c.id=?2 AND {OLD})"));
        let mut freed = 0;
        let mut touched: Vec<(MangaId, ChapterId)> = Vec::new();
        let mut first = None;
        for chapter in chapters {
            if before.is_some() && self.is_open(chapter) {
                continue;
            }
            let _guard = self.guard(chapter);
            let result = (|| -> Result<()> {
                let row = match i.db.read(|db| placed(db, &i.paths, chapter)) {
                    Ok(row) if !row.source.is_local() => row,
                    Ok(_) => return Ok(()),
                    Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
                    Err(e) => return Err(e),
                };
                let Some(mut item) = Removal::stage(i, chapter, &row, before)? else {
                    return Ok(());
                };
                let result = item.commit(i, &row, eligible.as_deref().zip(before));
                let cleanup = item.finish(i, root);
                if let Some(bytes) = result? {
                    freed += bytes;
                    touched.push((row.manga, chapter));
                }
                cleanup
            })();
            if let Err(e) = result {
                first.get_or_insert(e);
            }
        }
        if !touched.is_empty() {
            self.changed(&touched);
            i.exec.emit(Event::Queue);
        }
        first.map_or(Ok((freed, touched.len() as u32)), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_leaves_the_writer_free_and_a_crash_before_commit_restores_the_whole_chapter() {
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        let i = &d.0;
        let id = ChapterId(1);
        i.db.write(|tx| Ok(tx.execute("UPDATE chapter SET offline=1,pages=2", [])?))
            .unwrap();
        fs::copy(i.paths.page(id, 0), i.paths.page(id, 1)).unwrap();
        let row = i.db.read(|db| placed(db, &i.paths, id)).unwrap();
        let staged = Removal::stage(i, id, &row, None).unwrap().unwrap();
        assert!(!i.paths.chapter(id).exists());
        i.db.write(|tx| Ok(tx.execute("UPDATE chapter SET bookmark=1", [])?))
            .unwrap();
        drop(staged);
        recover(i, false).unwrap();
        assert!(i.paths.page(id, 0).is_file() && i.paths.page(id, 1).is_file());
        assert!(i.db.read(|db| placed(db, &i.paths, id)).unwrap().offline);
    }

    #[test]
    fn recovery_restores_missing_pages_to_a_recreated_profile_folder() {
        let profile = crate::TestProfile::new(false);
        let i = &profile.downloads.0;
        let id = ChapterId(1);
        i.db.write(|tx| Ok(tx.execute("UPDATE chapter SET offline=1,pages=2", [])?))
            .unwrap();
        fs::copy(i.paths.page(id, 0), i.paths.page(id, 1)).unwrap();
        let row = i.db.read(|db| placed(db, &i.paths, id)).unwrap();
        let staged = Removal::stage(i, id, &row, None).unwrap().unwrap();
        fs::create_dir(i.paths.chapter(id)).unwrap();
        fs::write(i.paths.page(id, 0), b"new page").unwrap();
        recover(i, false).unwrap();
        assert_eq!(fs::read(i.paths.page(id, 0)).unwrap(), b"new page");
        assert!(i.paths.page(id, 1).is_file());
        assert!(!i.paths.chapters().join(staged.directory).exists());
        assert!(i.db.get::<Removal>(&key(id)).unwrap().is_none());
    }

    #[test]
    fn a_missing_disk_keeps_the_receipt_until_the_book_can_be_restored() {
        let profile = crate::TestProfile::new(false);
        let i = &profile.downloads.0;
        let id = ChapterId(1);
        let mount = profile._dir.path().join("books");
        let away = profile._dir.path().join("away");
        fs::create_dir(&mount).unwrap();
        let book = mount.join("book.cbz");
        fs::write(&book, b"saved").unwrap();
        i.db.write(|tx| {
            Ok(tx.execute(
                "UPDATE chapter SET offline=1,location=?",
                [book.to_str().unwrap()],
            )?)
        })
        .unwrap();
        let row = i.db.read(|db| placed(db, &i.paths, id)).unwrap();
        Removal::stage(i, id, &row, None).unwrap().unwrap();
        fs::rename(&mount, &away).unwrap();
        fs::create_dir(&mount).unwrap();
        recover(i, true).unwrap();
        assert!(i.db.get::<Removal>(&key(id)).unwrap().is_some());
        fs::remove_dir(&mount).unwrap();
        fs::rename(&away, &mount).unwrap();
        recover(i, false).unwrap();
        assert!(!book.exists());
        recover(i, true).unwrap();
        assert_eq!(fs::read(&book).unwrap(), b"saved");
        assert!(i.db.get::<Removal>(&key(id)).unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_books_folder_works_but_a_link_in_place_of_a_book_is_refused() {
        use std::os::unix::fs::symlink;
        let profile = crate::TestProfile::new(false);
        let d = &profile.downloads;
        let i = &d.0;
        let id = ChapterId(1);
        let disk = profile._dir.path().join("disk");
        let link = profile._dir.path().join("books");
        fs::create_dir(&disk).unwrap();
        symlink(&disk, &link).unwrap();
        let book = link.join("book.cbz");
        let other = disk.join("other.cbz");
        fs::write(&other, b"other").unwrap();
        symlink(&other, &book).unwrap();
        i.db.write(|tx| {
            Ok(tx.execute(
                "UPDATE chapter SET offline=1,location=?",
                [book.to_str().unwrap()],
            )?)
        })
        .unwrap();
        assert_eq!(
            i.exec.block_on(d.delete(&[id])).unwrap_err().kind(),
            ErrorKind::Conflict
        );
        fs::remove_file(&book).unwrap();
        fs::write(&book, b"saved").unwrap();
        i.exec.block_on(d.delete(&[id])).unwrap();
        assert!(link.is_symlink() && !book.exists());
        assert_eq!(fs::read(other).unwrap(), b"other");
        assert!(!i.db.read(|db| placed(db, &i.paths, id)).unwrap().offline);
    }

    #[test]
    fn a_crash_after_commit_finishes_a_partial_cleanup_without_losing_a_readers_files() {
        let profile = crate::TestProfile::new(false);
        let i = &profile.downloads.0;
        let id = ChapterId(1);
        let original = profile._dir.path().join("external");
        fs::create_dir(&original).unwrap();
        for name in ["0001.png", "0002.png", "notes"] {
            fs::write(original.join(name), b"content").unwrap();
        }
        i.db.write(|tx| {
            Ok(tx.execute(
                "UPDATE chapter SET offline=1,pages=2,location=?",
                [original.to_str().unwrap()],
            )?)
        })
        .unwrap();
        let row = i.db.read(|db| placed(db, &i.paths, id)).unwrap();
        let mut staged = Removal::stage(i, id, &row, None).unwrap().unwrap();
        staged.commit(i, &row, None).unwrap();
        fs::remove_file(
            original
                .with_file_name(&staged.directory)
                .join("book/0001.png"),
        )
        .unwrap();
        drop(staged);
        recover(i, true).unwrap();
        assert!(!i.db.read(|db| placed(db, &i.paths, id)).unwrap().offline);
        assert!(!original.join("0002.png").exists());
        assert_eq!(fs::read(original.join("notes")).unwrap(), b"content");
    }
}
