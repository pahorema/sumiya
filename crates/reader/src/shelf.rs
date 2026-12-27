//! Books opened lately, and the memory of every book ever opened.
use crate::{
    book::{Book, BookFormat, BookIndex, INDEX_VERSION},
    naming::path_key,
    source::{Stamp, lock},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use sumiya_core::{Ctl, Error, ErrorKind, Result, Timestamp};
use sumiya_database::{Database, OptionalExtension, params};

/// A book is looked at again on disk only this often.
const TRUST: Duration = Duration::from_secs(3);
/// Checking a folder means listing every page, often through another program.
const TRUST_FOLDER: Duration = Duration::from_secs(60);
/// Saved indexes kept: far more books than anybody opens, still a small table.
pub const KEEP_INDEXES: u32 = 20_000;

struct Slot {
    path: PathBuf,
    /// Held while the book is being opened: whoever wants the same one waits here
    /// instead of opening it twice.
    book: Mutex<Option<(Arc<Book>, Instant)>>,
}

/// Safe to share between threads. Without a database it only remembers what is open.
pub struct Shelf {
    db: Option<Database>,
    capacity: usize,
    /// The most recent last.
    slots: Mutex<Vec<(String, Arc<Slot>)>>,
    stores: AtomicU32,
}
impl Shelf {
    pub fn new(db: Option<Database>, capacity: usize) -> Self {
        Self {
            db,
            capacity: capacity.max(1),
            slots: Mutex::default(),
            stores: AtomicU32::new(0),
        }
    }

    /// The book at `path`, open and ready. A second call costs almost nothing; the first
    /// one after a restart finds the index in the database.
    pub fn open(&self, path: &Path, ctl: &Ctl) -> Result<Arc<Book>> {
        let slot = self.slot(path);
        let mut held = lock(&slot.book);
        ctl.check()?;
        if let Some((book, checked)) = &mut *held {
            let trust = if book.format() == BookFormat::Folder {
                TRUST_FOLDER
            } else {
                TRUST
            };
            if !book.stale() {
                if checked.elapsed() < trust {
                    return Ok(book.clone());
                }
                if current(path, ctl)? == book.stamp() && book.volumes_current() {
                    *checked = Instant::now();
                    return Ok(book.clone());
                }
            }
            *held = None;
        }
        let saved = self.load(path);
        let (known, stale_use) = match &saved {
            Some((index, used)) => (
                Some((index.stamp, index.format)),
                Timestamp::now().since(*used) > 86_400,
            ),
            None => (None, false),
        };
        let book = match saved {
            Some((index, _)) => Book::with_index(path, index, ctl)?,
            None => Book::open_with(path, ctl)?,
        };
        let book = Arc::new(book);
        if known != Some((book.stamp(), book.format())) || book.take_learned() {
            self.save(&book);
        } else if stale_use {
            self.touch(path);
        }
        *held = Some((book.clone(), Instant::now()));
        Ok(book)
    }

    fn slot(&self, path: &Path) -> Arc<Slot> {
        let key = path_key(path);
        let mut left = Vec::new();
        let slot = {
            let mut slots = lock(&self.slots);
            let slot = match slots.iter().position(|(k, _)| k.as_str() == key.as_ref()) {
                Some(at) => slots.remove(at).1,
                None => Arc::new(Slot {
                    path: path.to_path_buf(),
                    book: Mutex::default(),
                }),
            };
            slots.push((key.into_owned(), slot.clone()));
            while slots.len() > self.capacity {
                left.push(slots.remove(0).1);
            }
            slot
        };
        for slot in left {
            self.settle(&slot);
        }
        slot
    }
    /// Write down what was learned about a book that leaves.
    fn settle(&self, slot: &Slot) {
        // A book being opened right now has nothing to tell yet.
        if let Ok(held) = slot.book.try_lock()
            && let Some((book, _)) = &*held
            && book.take_learned()
        {
            self.save(book);
        }
    }

    /// Remember a book's index. A failure is only logged: reading goes on without it.
    pub fn save(&self, book: &Book) {
        let Some(db) = &self.db else { return };
        if book.stamp() == Stamp::default() {
            return;
        }
        book.take_learned();
        let index = book.index();
        let stored = serde_json::to_string(&index)
            .map_err(Error::from)
            .and_then(|data| {
                db.write(|tx| {
                    tx.prepare_cached(
                        "INSERT INTO archive_index(path,size,modified,version,data,used) VALUES(?,?,?,?,?,?)
                         ON CONFLICT(path) DO UPDATE SET size=excluded.size,modified=excluded.modified,
                            version=excluded.version,data=excluded.data,used=excluded.used",
                    )?
                    .execute(params![
                        path_key(book.path()),
                        i64::try_from(index.stamp.size)?,
                        index.stamp.modified,
                        INDEX_VERSION,
                        data,
                        Timestamp::now().get(),
                    ])?;
                    Ok(())
                })
            });
        if let Err(e) = stored {
            tracing::warn!(error = %e, "index of a book not saved");
        }
        if self.stores.fetch_add(1, Ordering::Relaxed) % 500 == 499
            && let Err(e) = self.prune(KEEP_INDEXES)
        {
            tracing::warn!(error = %e, "old indexes not removed");
        }
    }
    fn load(&self, path: &Path) -> Option<(BookIndex, Timestamp)> {
        let found = self.db.as_ref()?.read(|db| {
            Ok(db
                .prepare_cached("SELECT data,used FROM archive_index WHERE path=? AND version=?")?
                .query_row(params![path_key(path), INDEX_VERSION], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })
                .optional()?)
        });
        match found {
            Ok(Some((data, used))) => serde_json::from_str(&data)
                .inspect_err(|e| tracing::warn!(error = %e, "saved index not readable"))
                .ok()
                .map(|index| (index, Timestamp(used))),
            Ok(None) => None,
            Err(e) => {
                tracing::warn!(error = %e, "saved indexes not readable");
                None
            }
        }
    }
    fn touch(&self, path: &Path) {
        let Some(db) = &self.db else { return };
        let done = db.write(|tx| {
            Ok(tx.execute(
                "UPDATE archive_index SET used=? WHERE path=?",
                params![Timestamp::now().get(), path_key(path)],
            )?)
        });
        if let Err(e) = done {
            tracing::warn!(error = %e, "use of a book not recorded");
        }
    }

    /// Forget an open book, so that its file is free to be moved or deleted.
    pub fn close(&self, path: &Path) {
        let key = path_key(path);
        let gone = {
            let mut slots = lock(&self.slots);
            slots
                .iter()
                .position(|(k, _)| k.as_str() == key.as_ref())
                .map(|at| slots.remove(at).1)
        };
        if let Some(slot) = gone {
            self.settle(&slot);
        }
    }
    /// Close everything, for the end of the application or when memory is short.
    pub fn clear(&self) {
        let slots = std::mem::take(&mut *lock(&self.slots));
        for (_, slot) in slots {
            self.settle(&slot);
        }
    }
    /// Paths of the books kept open, the most recent last.
    pub fn opened(&self) -> Vec<PathBuf> {
        lock(&self.slots)
            .iter()
            .map(|(_, slot)| slot.path.clone())
            .collect()
    }

    /// Remove indexes of another version and all but the `keep` used last. Returns how
    /// many left.
    pub fn prune(&self, keep: u32) -> Result<usize> {
        let Some(db) = &self.db else { return Ok(0) };
        db.write(|tx| {
            let old = tx.execute(
                "DELETE FROM archive_index WHERE version!=?",
                [INDEX_VERSION],
            )?;
            let many = tx.execute(
                "DELETE FROM archive_index WHERE path IN
                    (SELECT path FROM archive_index ORDER BY used DESC,path LIMIT -1 OFFSET ?)",
                [keep],
            )?;
            Ok(old + many)
        })
    }
}
impl Drop for Shelf {
    fn drop(&mut self) {
        self.clear();
    }
}

/// The stamp a path has now.
pub(crate) fn current(path: &Path, ctl: &Ctl) -> Result<Stamp> {
    let meta = sumiya_files::meta(path).map_err(|e| crate::source::unreachable(path, e))?;
    if meta.is_dir() {
        crate::book::folder_stamp(path, ctl)
    } else if meta.is_file() {
        Ok(Stamp::of(&meta))
    } else {
        Err(
            Error::new(ErrorKind::Unsupported, "neither a file nor a folder")
                .key("error-book-format")
                .arg("name", path.display()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::Priority;

    #[test]
    fn a_folder_is_trusted_between_turns_but_not_after_a_missing_page() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        std::fs::write(path.join("one.png"), b"one").unwrap();
        let ctl = Ctl::new(Priority::Visible);
        let shelf = Shelf::new(None, 1);
        let book = shelf.open(path, &ctl).unwrap();
        lock(&shelf.slot(path).book).as_mut().unwrap().1 -= Duration::from_secs(10);
        std::fs::rename(path.join("one.png"), path.join("two.png")).unwrap();
        let same = shelf.open(path, &ctl).unwrap();
        assert!(Arc::ptr_eq(&book, &same));
        assert_eq!(same.page(0, &ctl).unwrap_err().kind(), ErrorKind::NotFound);
        let updated = shelf.open(path, &ctl).unwrap();
        assert_eq!(updated.pages()[0].name, "two.png");
        assert_eq!(updated.page(0, &ctl).unwrap(), &b"one"[..]);
    }
}
