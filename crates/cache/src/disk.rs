//! Files that can be made again, accounted for in the database.
use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind as Io, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, PoisonError, RwLock, RwLockReadGuard,
        atomic::{AtomicU64, Ordering},
    },
};
use sumiya_core::{Context, ErrorKind, Result, Timestamp, ensure};
use sumiya_database::{Connection, Database, params};
use sumiya_diagnostics::Counter;

const BATCH: usize = 64;
/// Whole-file reads are for covers and text. Large results and graphs use `get`.
const MAX_READ: u64 = 256 << 20;

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(meta.is_file().then_some(meta)),
        Err(e) if e.kind() == Io::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Usage {
    pub files: u64,
    pub bytes: u64,
    pub limit: u64,
}

/// One kind of file in one folder. `kind` names it in the database.
#[derive(Clone)]
pub struct DiskCache {
    db: Database,
    kind: &'static str,
    dir: Arc<RwLock<PathBuf>>,
    extension: &'static str,
    recognize: fn(&str) -> bool,
    limit: Arc<AtomicU64>,
}

impl DiskCache {
    pub fn new(
        db: Database,
        kind: &'static str,
        dir: PathBuf,
        extension: &'static str,
        limit: u64,
    ) -> Self {
        Self {
            db,
            kind,
            dir: Arc::new(RwLock::new(dir)),
            extension,
            recognize: valid_key,
            limit: Arc::new(AtomicU64::new(limit)),
        }
    }
    /// In a shared folder adopt only files whose names this cache makes.
    pub fn recognize(mut self, owns: fn(&str) -> bool) -> Self {
        self.recognize = owns;
        self
    }
    pub fn dir(&self) -> RwLockReadGuard<'_, PathBuf> {
        self.dir.read().unwrap_or_else(PoisonError::into_inner)
    }
    /// Finish writes already in flight and switch all users to a new folder.
    pub fn relocate(&self, next: PathBuf) -> Result<()> {
        let mut dir = self.dir.write().unwrap_or_else(PoisonError::into_inner);
        if *dir != next {
            self.reconcile_dir(&dir)?;
            self.shrink(&dir, None)?;
            ensure!(self.usage()?.files == 0, Busy, "cache files still in use");
            *dir = next;
        }
        Ok(())
    }
    pub fn set_limit(&self, bytes: u64) {
        self.limit.store(bytes, Ordering::Relaxed);
    }
    fn path(&self, dir: &Path, key: &str) -> Result<PathBuf> {
        ensure!(valid_key(key), Invalid, "cache key {key:?}");
        Ok(dir.join(format!("{key}.{}", self.extension)))
    }

    /// The file for `key`, if there is one. Marks it as used.
    pub fn get(&self, key: &str) -> Result<Option<PathBuf>> {
        self.lookup(key, 0)
    }
    fn lookup(&self, key: &str, age: i64) -> Result<Option<PathBuf>> {
        let dir = self.dir();
        let path = self.path(&dir, key)?;
        let Some(meta) = metadata(&path)? else {
            Counter::DiskMiss.add(1);
            return Ok(None);
        };
        let now = Timestamp::now().0;
        let current: bool = self.db.read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM cache_entry WHERE kind=? AND key=? AND bytes=? AND used BETWEEN ? AND ?)",
                )?
                .query_row(params![self.kind, key, i64::try_from(meta.len())?, now-age, now], |r| r.get(0))?)
        })?;
        if !current
            && !self.db.write(|tx| {
                // A trim or replacement may have won the race to the writer.
                let Some(meta) = metadata(&path)? else {
                    return Ok(false);
                };
                self.note(tx, key, meta.len())?;
                Ok(true)
            })?
        {
            Counter::DiskMiss.add(1);
            return Ok(None);
        }
        Counter::DiskHit.add(1);
        Ok(Some(path))
    }
    /// Read a small file into memory. For files over 256 MiB, use `get` instead.
    pub fn read(&self, key: &str) -> Result<Option<Vec<u8>>> {
        // No path escapes to the caller, so we need no grace period against trim.
        let Some(path) = self.lookup(key, 3600)? else {
            return Ok(None);
        };
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == Io::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let len = file.metadata()?.len();
        if len > MAX_READ {
            return Ok(None);
        }
        let mut data = Vec::with_capacity(len as usize);
        file.take(MAX_READ + 1).read_to_end(&mut data)?;
        Ok((data.len() as u64 <= MAX_READ).then_some(data))
    }
    pub fn database(&self) -> &Database {
        &self.db
    }
    /// Store a file. It appears complete or not at all.
    pub fn put(&self, key: &str, bytes: &[u8]) -> Result<PathBuf> {
        self.put_with(key, |file| Ok(file.write_all(bytes)?))
    }
    /// Store a file too large to have in memory in one piece.
    pub fn put_with(
        &self,
        key: &str,
        write: impl FnOnce(&mut fs::File) -> Result<()>,
    ) -> Result<PathBuf> {
        let folder = self.dir();
        let path = self.path(&folder, key)?;
        fs::create_dir_all(&*folder)?;
        // Long paths need the same verbatim form for both names of the rename.
        let dir = folder.canonicalize()?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        write(temp.as_file_mut())?;
        let bytes = temp.as_file().metadata()?.len();
        let name = path
            .file_name()
            .or_kind(ErrorKind::Internal, "cache name")?;
        // Only publication needs the writer. Across windows and processes it orders
        // replacements and removals the same way on disk and in the accounts.
        self.db.write(|tx| {
            self.note(tx, key, bytes)?;
            temp.persist(dir.join(name)).map_err(|e| e.error)?;
            Ok(())
        })?;
        Ok(path)
    }
    fn note(&self, db: &Connection, key: &str, bytes: u64) -> Result<()> {
        db.prepare_cached(
            "INSERT INTO cache_entry(kind,key,bytes,used) VALUES(?,?,?,?)
             ON CONFLICT(kind,key) DO UPDATE SET bytes=excluded.bytes,used=excluded.used",
        )?
        .execute(params![
            self.kind,
            key,
            i64::try_from(bytes)?,
            Timestamp::now().0
        ])?;
        Ok(())
    }

    pub fn usage(&self) -> Result<Usage> {
        self.db.read(|db| self.totals(db))
    }
    fn totals(&self, db: &Connection) -> Result<Usage> {
        Ok(db
            .prepare_cached("SELECT count(*),coalesce(sum(bytes),0) FROM cache_entry WHERE kind=?")?
            .query_row([self.kind], |r| {
                Ok(Usage {
                    files: r.get::<_, i64>(0)? as u64,
                    bytes: r.get::<_, i64>(1)? as u64,
                    limit: self.limit.load(Ordering::Relaxed),
                })
            })?)
    }

    /// Remove the least recently used files until the rest fits, never one used in the
    /// last minute. Returns the bytes given back.
    pub fn trim(&self) -> Result<u64> {
        let usage = self.usage()?;
        if usage.bytes <= usage.limit {
            return Ok(0);
        }
        self.shrink(&self.dir(), Some(Timestamp::now().0 - 61))
    }
    pub fn clear(&self) -> Result<u64> {
        self.shrink(&self.dir(), None)
    }
    fn shrink(&self, dir: &Path, through: Option<i64>) -> Result<u64> {
        let mut after = (i64::MIN, String::new());
        let mut freed = 0;
        // Yield the writer between batches. Select and unlink under the very same
        // transaction so that a newly used or replaced file cannot be a stale victim.
        loop {
            let more = self.db.write(|tx| {
                let mut excess = if through.is_some() {
                    let usage = self.totals(tx)?;
                    usage.bytes.saturating_sub(usage.limit)
                } else {
                    // Clear includes empty files, even when the total is already zero.
                    u64::MAX
                };
                if excess == 0 {
                    return Ok(false);
                }
                let old: Vec<(String, u64, i64)> = tx
                    .prepare_cached(
                        "SELECT key,bytes,used FROM cache_entry
                         WHERE kind=? AND (used,key)>(?,?) AND used<=? ORDER BY used,key LIMIT ?",
                    )?
                    .query_map(
                        params![
                            self.kind,
                            after.0,
                            after.1,
                            through.unwrap_or(i64::MAX),
                            BATCH as i64
                        ],
                        |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64, r.get(2)?)),
                    )?
                    .collect::<Result<_, _>>()?;
                let full = old.len() == BATCH;
                let mut remove =
                    tx.prepare_cached("DELETE FROM cache_entry WHERE kind=? AND key=?")?;
                for (key, bytes, used) in old {
                    // Advance past busy files too, even a whole batch of them.
                    after = (used, key);
                    let key = &after.1;
                    match fs::remove_file(self.path(dir, key)?) {
                        Ok(()) => freed += bytes,
                        Err(e) if e.kind() == Io::NotFound => {}
                        Err(e) => {
                            tracing::debug!(kind = self.kind, key, "still in use: {e}");
                            continue;
                        }
                    }
                    remove.execute(params![self.kind, key])?;
                    excess = excess.saturating_sub(bytes);
                    if excess == 0 {
                        return Ok(false);
                    }
                }
                Ok(full)
            })?;
            if !more {
                return Ok(freed);
            }
        }
    }

    /// Bring the accounts in line with the folder: files left by version 0.2 or by a
    /// crash are adopted, entries without a file forgotten.
    pub fn reconcile(&self) -> Result<()> {
        self.reconcile_dir(&self.dir())
    }
    fn reconcile_dir(&self, dir: &Path) -> Result<()> {
        let mut known: HashMap<String, u64> = self.db.read(|db| {
            Ok(db
                .prepare("SELECT key,bytes FROM cache_entry WHERE kind=?")?
                .query_map([self.kind], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?
                .collect::<Result<_, _>>()?)
        })?;
        let entries = match fs::read_dir(dir) {
            Ok(entries) => Some(entries),
            Err(e) if e.kind() == Io::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let mut changed = Vec::new();
        for entry in entries.into_iter().flatten() {
            let entry = entry?;
            let path = entry.path();
            let Some(key) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.extension().and_then(|s| s.to_str()) != Some(self.extension) || !valid_key(key)
            {
                continue;
            }
            if let Some(&size) = known.get(key) {
                if metadata(&path)?.is_some_and(|meta| meta.len() == size) {
                    known.remove(key);
                }
            } else if (self.recognize)(key) && entry.file_type()?.is_file() {
                changed.push(key.to_owned());
            }
        }
        changed.extend(known.into_keys());
        // The scan need not block other windows. Recheck only discrepancies with
        // the writer held, preserving a more recent use than the modification date.
        for batch in changed.chunks(BATCH) {
            self.db.write(|tx| {
                let mut forget = tx.prepare_cached("DELETE FROM cache_entry WHERE kind=? AND key=?")?;
                let mut adopt = tx.prepare_cached(
                    "INSERT INTO cache_entry(kind,key,bytes,used) VALUES(?,?,?,?)
                     ON CONFLICT(kind,key) DO UPDATE SET bytes=excluded.bytes,used=max(used,excluded.used)",
                )?;
                for key in batch {
                    let Some(meta) = metadata(&self.path(dir, key)?)? else {
                        forget.execute(params![self.kind, key])?;
                        continue;
                    };
                    let used = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_secs() as i64);
                    adopt.execute(params![self.kind, key, i64::try_from(meta.len())?, used])?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(dir: &tempfile::TempDir, limit: u64) -> DiskCache {
        DiskCache::new(
            Database::open(&dir.path().join("reader.sqlite")).unwrap(),
            "upscaled",
            dir.path().join("upscaled"),
            "png",
            limit,
        )
    }

    #[test]
    fn a_hit_protects_the_page_from_an_immediate_trim() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(&dir, 4);
        cache.put("visible", b"page").unwrap();
        cache.put("next", b"next").unwrap();
        cache
            .database()
            .write(|tx| {
                tx.execute(
                    "UPDATE cache_entry SET used=? + (key='next')",
                    [Timestamp::now().0 - 120],
                )?;
                Ok(())
            })
            .unwrap();
        let other = self::cache(&dir, 4);
        let path = cache.get("visible").unwrap().unwrap();
        assert_eq!(other.trim().unwrap(), 4);
        assert_eq!(fs::read(path).unwrap(), b"page");
        assert!(other.get("next").unwrap().is_none());
    }

    #[test]
    fn reading_recent_bytes_needs_no_write() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(&dir, 10);
        cache.put("cover", b"picture").unwrap();
        cache
            .database()
            .write(|tx| {
                tx.execute_batch(
                    "UPDATE cache_entry SET used=unixepoch()-120;
                 CREATE TRIGGER reject_update BEFORE UPDATE ON cache_entry
                 BEGIN SELECT RAISE(ABORT,'writer unavailable'); END;",
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(cache.read("cover").unwrap().unwrap(), b"picture");
    }

    #[test]
    fn running_workers_write_to_the_new_cache_folder() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(&dir, 10);
        let worker = cache.clone();
        let old = worker.put("page", b"old").unwrap();
        let next = dir.path().join("elsewhere");
        cache.relocate(next.clone()).unwrap();
        let page = worker.put("page", b"new").unwrap();
        assert!(!old.exists());
        assert_eq!(page, next.join("page.png"));
        assert_eq!(cache.read("page").unwrap().unwrap(), b"new");
    }

    #[test]
    fn failed_accounting_does_not_publish_a_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(&dir, 10);
        let file = cache.put("page", b"old").unwrap();
        cache
            .database()
            .write(|tx| {
                tx.execute_batch(
                    "CREATE TRIGGER reject_update BEFORE UPDATE ON cache_entry
                 BEGIN SELECT RAISE(ABORT,'no room'); END;",
                )?;
                Ok(())
            })
            .unwrap();
        assert!(cache.put("page", b"replacement").is_err());
        assert_eq!(fs::read(file).unwrap(), b"old");
        assert_eq!(cache.usage().unwrap().bytes, 3);
    }

    #[test]
    fn a_batch_of_busy_files_does_not_hide_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(&dir, BATCH as u64);
        let path = cache.put("last", b"last").unwrap();
        cache
            .database()
            .write(|tx| {
                tx.execute("UPDATE cache_entry SET used=2", [])?;
                let mut add =
                    tx.prepare("INSERT INTO cache_entry(kind,key,bytes,used) VALUES(?,?,1,1)")?;
                for i in 0..BATCH {
                    let key = i.to_string();
                    // A directory cannot be unlinked as a file, even as root.
                    fs::create_dir(cache.path(&cache.dir(), &key)?)?;
                    add.execute(params![cache.kind, key])?;
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(cache.trim().unwrap(), 4);
        assert!(!path.exists());
        assert_eq!(cache.usage().unwrap().bytes, BATCH as u64);
    }

    #[test]
    fn reconcile_repairs_sizes_and_clear_includes_empty_files() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(&dir, 10);
        let file = cache.put("page", b"first").unwrap();
        fs::write(&file, b"smaller?").unwrap();
        let folder = cache.dir().join("folder.png");
        fs::create_dir(&folder).unwrap();
        cache.reconcile().unwrap();
        assert_eq!(cache.usage().unwrap().bytes, 8);
        assert_eq!(cache.usage().unwrap().files, 1);
        assert!(cache.get("folder").unwrap().is_none());
        assert_eq!(cache.clear().unwrap(), 8);
        let empty = cache.put("empty", b"").unwrap();
        assert_eq!(cache.clear().unwrap(), 0);
        assert!(!empty.exists());
        assert_eq!(cache.usage().unwrap().files, 0);
        assert!(folder.is_dir());
    }

    #[test]
    fn files_are_counted_trimmed_and_adopted() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(&dir, 250);
        let db = cache.database();
        for key in ["a", "b", "c"] {
            cache.put(key, &[7; 100]).unwrap();
        }
        assert_eq!(
            cache.usage().unwrap(),
            Usage {
                files: 3,
                bytes: 300,
                limit: 250
            }
        );
        // Everything is fresh, so nothing leaves yet.
        assert_eq!(cache.trim().unwrap(), 0);
        db.write(|tx| {
            tx.execute(
                "UPDATE cache_entry SET used=CASE key WHEN 'b' THEN 1 ELSE 2 END",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(cache.trim().unwrap(), 100);
        assert!(cache.get("b").unwrap().is_none());
        assert_eq!(cache.read("a").unwrap().unwrap(), [7; 100]);
        assert!(cache.put("../x", b"").is_err());
        fs::write(cache.dir().join("old.png"), [1; 10]).unwrap();
        fs::write(cache.dir().join("note.txt"), "mine").unwrap();
        fs::remove_file(cache.dir().join("c.png")).unwrap();
        cache.reconcile().unwrap();
        assert_eq!(cache.usage().unwrap().bytes, 110);
        assert_eq!(cache.clear().unwrap(), 110);
        assert!(cache.dir().join("note.txt").exists());
    }
}
