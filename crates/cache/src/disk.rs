//! Files that can be made again, accounted for in the database.
use std::{
    fs,
    io::{ErrorKind as Io, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use sumiya_core::{Context, ErrorKind, Result, Timestamp, ensure};
use sumiya_database::{Database, OptionalExtension, params};
use sumiya_diagnostics::Counter;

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
    dir: PathBuf,
    extension: &'static str,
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
            dir,
            extension,
            limit: Arc::new(AtomicU64::new(limit)),
        }
    }
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub fn set_limit(&self, bytes: u64) {
        self.limit.store(bytes, Ordering::Relaxed);
    }
    fn path(&self, key: &str) -> Result<PathBuf> {
        ensure!(
            !key.is_empty()
                && key.len() <= 128
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            Invalid,
            "cache key {key:?}"
        );
        Ok(self.dir.join(format!("{key}.{}", self.extension)))
    }

    /// The file for `key`, if there is one. Marks it as used.
    pub fn get(&self, key: &str) -> Result<Option<PathBuf>> {
        let path = self.path(key)?;
        let Ok(meta) = path.metadata() else {
            Counter::DiskMiss.add(1);
            return Ok(None);
        };
        Counter::DiskHit.add(1);
        // An exact time is not worth a write for every page turn.
        let now = Timestamp::now().0;
        let used: Option<i64> = self.db.read(|db| {
            Ok(db
                .prepare_cached("SELECT used FROM cache_entry WHERE kind=? AND key=?")?
                .query_row(params![self.kind, key], |r| r.get(0))
                .optional()?)
        })?;
        if used.is_none_or(|t| now - t > 600) {
            self.note(key, meta.len(), now)?;
        }
        Ok(Some(path))
    }
    pub fn read(&self, key: &str) -> Result<Option<Vec<u8>>> {
        match self.get(key)? {
            Some(path) => Ok(Some(fs::read(path)?)),
            None => Ok(None),
        }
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
        let path = self.path(key)?;
        fs::create_dir_all(&self.dir)?;
        // Long paths need the same verbatim form for both names of the rename.
        let dir = self.dir.canonicalize()?;
        let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
        write(temp.as_file_mut())?;
        let bytes = temp.as_file().metadata()?.len();
        let name = path
            .file_name()
            .or_kind(ErrorKind::Internal, "cache name")?;
        temp.persist(dir.join(name)).map_err(|e| e.error)?;
        self.note(key, bytes, Timestamp::now().0)?;
        Ok(path)
    }
    fn note(&self, key: &str, bytes: u64, now: i64) -> Result<()> {
        self.db.write(|tx| {
            tx.prepare_cached(
                "INSERT INTO cache_entry(kind,key,bytes,used) VALUES(?,?,?,?)
                 ON CONFLICT(kind,key) DO UPDATE SET bytes=excluded.bytes,used=excluded.used",
            )?
            .execute(params![self.kind, key, bytes as i64, now])?;
            Ok(())
        })
    }

    pub fn usage(&self) -> Result<Usage> {
        let (files, bytes): (i64, i64) = self.db.read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT count(*),coalesce(sum(bytes),0) FROM cache_entry WHERE kind=?",
                )?
                .query_row([self.kind], |r| Ok((r.get(0)?, r.get(1)?)))?)
        })?;
        Ok(Usage {
            files: files as u64,
            bytes: bytes as u64,
            limit: self.limit.load(Ordering::Relaxed),
        })
    }

    /// Remove the least recently used files until the rest fits, never one used in the
    /// last minute. Returns the bytes given back.
    pub fn trim(&self) -> Result<u64> {
        self.shrink(self.limit.load(Ordering::Relaxed), Timestamp::now().0 - 60)
    }
    pub fn clear(&self) -> Result<u64> {
        self.shrink(0, i64::MAX)
    }
    fn shrink(&self, limit: u64, before: i64) -> Result<u64> {
        let mut total = self.usage()?.bytes;
        let mut freed = 0;
        while total > limit {
            let old: Vec<(String, i64)> = self.db.read(|db| {
                Ok(db
                    .prepare_cached(
                        "SELECT key,bytes FROM cache_entry WHERE kind=? AND used<? ORDER BY used LIMIT 64",
                    )?
                    .query_map(params![self.kind, before], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?)
            })?;
            let mut removed = Vec::new();
            for (key, bytes) in old {
                if total <= limit {
                    break;
                }
                match fs::remove_file(self.path(&key)?) {
                    Ok(()) => {}
                    Err(e) if e.kind() == Io::NotFound => {}
                    Err(e) => {
                        // Open in another window. It will go next time.
                        tracing::debug!(kind = self.kind, key, "still in use: {e}");
                        continue;
                    }
                }
                total = total.saturating_sub(bytes as u64);
                freed += bytes as u64;
                removed.push(key);
            }
            if removed.is_empty() {
                break;
            }
            self.db.write(|tx| {
                let mut stmt =
                    tx.prepare_cached("DELETE FROM cache_entry WHERE kind=? AND key=?")?;
                for key in &removed {
                    stmt.execute(params![self.kind, key])?;
                }
                Ok(())
            })?;
        }
        Ok(freed)
    }

    /// Bring the accounts in line with the folder: files left by version 0.2 or by a
    /// crash are adopted, entries without a file forgotten.
    pub fn reconcile(&self) -> Result<()> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let (Some(stem), Some(ext)) = (
                path.file_stem().and_then(|s| s.to_str()),
                path.extension().and_then(|s| s.to_str()),
            ) else {
                continue;
            };
            if ext != self.extension || self.path(stem).is_err() {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let used = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            found.push((stem.to_owned(), meta.len() as i64, used));
        }
        self.db.write(|tx| {
            let known: Vec<String> = tx
                .prepare("SELECT key FROM cache_entry WHERE kind=?")?
                .query_map([self.kind], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            let present: std::collections::HashSet<&str> =
                found.iter().map(|f| f.0.as_str()).collect();
            for key in known.iter().filter(|k| !present.contains(k.as_str())) {
                tx.execute(
                    "DELETE FROM cache_entry WHERE kind=? AND key=?",
                    params![self.kind, key],
                )?;
            }
            for (key, bytes, used) in &found {
                tx.prepare_cached(
                    "INSERT OR IGNORE INTO cache_entry(kind,key,bytes,used) VALUES(?,?,?,?)",
                )?
                .execute(params![self.kind, key, bytes, used])?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_counted_trimmed_and_adopted() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let cache = DiskCache::new(
            db.clone(),
            "upscaled",
            dir.path().join("upscaled"),
            "png",
            250,
        );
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
