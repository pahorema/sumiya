//! Looking after the file: checks, copies, compaction, sizes.
use crate::{Database, destination, lock, reopen};
use rusqlite::{Connection, backup::Backup};
use serde::Serialize;
use std::{path::Path, time::Duration};
use sumiya_core::{Error, ErrorKind, Result, ensure};

#[derive(Clone, Debug, Serialize)]
pub struct Health {
    pub ok: bool,
    /// What the integrity check found, empty when all is well.
    pub problems: Vec<String>,
    pub schema: u32,
    pub sqlite: &'static str,
    pub bytes: u64,
    pub wal_bytes: u64,
    /// Space inside the file that compaction would give back.
    pub free_bytes: u64,
    pub tables: Vec<TableSize>,
}
#[derive(Clone, Debug, Serialize)]
pub struct TableSize {
    pub name: String,
    pub rows: u64,
}

impl Database {
    /// Read every page and compare every index with its table.
    pub fn check(&self) -> Result<Health> {
        self.examine(true)
    }
    /// Sizes and counts only, fast enough for the diagnostics panel.
    pub fn sizes(&self) -> Result<Health> {
        self.examine(false)
    }
    fn examine(&self, thorough: bool) -> Result<Health> {
        let path = self.path();
        self.read(|db| {
            let mut problems = Vec::new();
            if thorough {
                let mut stmt = db.prepare("PRAGMA integrity_check(50)")?;
                for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                    let line = row?;
                    if line != "ok" {
                        problems.push(line);
                    }
                }
                let mut stmt = db.prepare("PRAGMA foreign_key_check")?;
                for row in stmt.query_map([], |r| {
                    Ok(format!(
                        "{} → {}",
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(2)?
                    ))
                })? {
                    problems.push(row?);
                    if problems.len() >= 100 {
                        break;
                    }
                }
            }
            let number = |name: &str| -> Result<u64> {
                Ok(db.pragma_query_value(None, name, |r| r.get::<_, i64>(0))? as u64)
            };
            let page = number("page_size")?;
            let mut tables = Vec::new();
            for name in [
                "manga",
                "chapter",
                "download",
                "session",
                "page_mark",
                "release",
                "ocr_region",
                "archive_index",
                "cache_entry",
                "http_cache",
            ] {
                let rows: i64 =
                    db.query_row(&format!("SELECT count(*) FROM {name}"), [], |r| r.get(0))?;
                tables.push(TableSize {
                    name: name.to_owned(),
                    rows: rows as u64,
                });
            }
            let size = |p: &Path| p.metadata().map_or(0, |m| m.len());
            let mut wal = path.as_os_str().to_owned();
            wal.push("-wal");
            Ok(Health {
                ok: problems.is_empty(),
                problems,
                schema: number("user_version")? as u32,
                sqlite: rusqlite::version(),
                bytes: size(path),
                wal_bytes: size(Path::new(&wal)),
                free_bytes: number("freelist_count")? * page,
                tables,
            })
        })
    }

    /// Write a complete, consistent copy while the application keeps running.
    pub fn copy_to(&self, target: &Path) -> Result<()> {
        self.read(|source| {
            // Pin a WAL snapshot, or each concurrent commit can restart the backup.
            source.query_row("PRAGMA schema_version", [], |_| Ok(()))?;
            copy(source, target)
        })
    }

    /// Keep statistics for the query planner fresh and the log file short.
    pub fn tidy(&self) -> Result<()> {
        let writer = lock(&self.0.writer);
        writer.execute_batch(
            "PRAGMA optimize; INSERT INTO manga_fts(manga_fts,rank) VALUES('merge',200);
             PRAGMA wal_checkpoint(PASSIVE);",
        )?;
        Ok(())
    }
    /// Give free space back to the disk. Takes the file for itself for a while.
    pub fn compact(&self) -> Result<()> {
        let writer = lock(&self.0.writer);
        writer.execute_batch("VACUUM; ANALYZE; PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }
}

pub(crate) fn copy(source: &Connection, target: &Path) -> Result<()> {
    let (folder, name) = destination(target)?;
    let target = folder.join(name);
    let exists = || {
        Error::new(
            ErrorKind::Conflict,
            format!("{} already exists", target.display()),
        )
    };
    if target.try_exists()? {
        return Err(exists());
    }
    let part = tempfile::NamedTempFile::new_in(folder)?.into_temp_path();
    {
        let mut out = reopen(&part)?;
        Backup::new(source, &mut out)?.run_to_completion(512, Duration::from_millis(2), None)?;
        // A copy that travels alone must not depend on a side file.
        out.pragma_update(None, "journal_mode", "DELETE")?;
        let state: String = out.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        ensure!(state == "ok", Corrupt, "the copy is damaged: {state}");
    }
    part.persist_noclobber(&target).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            exists()
        } else {
            e.error.into()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_copy_keeps_unrelated_files_and_only_committed_data() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let unrelated = dir.path().join("snapshot.part");
        std::fs::write(&unrelated, b"unrelated").unwrap();
        let target = dir.path().join("snapshot.sqlite");
        db.set("value", &1).unwrap();
        db.write(|tx| {
            crate::settings::set(tx, "value", &2)?;
            db.copy_to(&target)
        })
        .unwrap();
        assert_eq!(std::fs::read(unrelated).unwrap(), b"unrelated");
        assert_eq!(
            Database::open(&target)
                .unwrap()
                .get::<i32>("value")
                .unwrap(),
            Some(1)
        );
        assert_eq!(db.get::<i32>("value").unwrap(), Some(2));
    }

    #[test]
    fn a_failed_check_leaves_no_copy_behind() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        db.write(|tx| {
            tx.execute_batch(
                "PRAGMA ignore_check_constraints=ON;
                 INSERT INTO setting VALUES('broken','not-json');
                 PRAGMA ignore_check_constraints=OFF;",
            )?;
            Ok(())
        })
        .unwrap();
        let folder = dir.path().join("copies");
        let err = db.copy_to(&folder.join("bad.sqlite")).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Corrupt);
        assert!(folder.read_dir().unwrap().next().is_none());
    }

    #[test]
    fn sizes_include_the_log_for_any_database_name() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("profile.db")).unwrap();
        db.set("value", &1).unwrap();
        let expected = dir.path().join("profile.db-wal").metadata().unwrap().len();
        assert!(expected > 0);
        assert_eq!(db.sizes().unwrap().wal_bytes, expected);
    }

    #[test]
    fn copies_are_complete_and_checked() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        db.write(|tx| Ok(tx.execute("INSERT INTO category(name) VALUES('Weekend')", [])?))
            .unwrap();
        let target = dir.path().join("copies/one.sqlite");
        db.copy_to(&target).unwrap();
        assert_eq!(db.copy_to(&target).unwrap_err().kind(), ErrorKind::Conflict);
        let other = Database::open(&target).unwrap();
        let names: i64 = other
            .read(|c| Ok(c.query_row("SELECT count(*) FROM category", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(names, 1);
        db.tidy().unwrap();
        db.compact().unwrap();
        let health = db.check().unwrap();
        assert!(
            health.ok && health.schema == crate::LATEST && health.bytes > 0,
            "{health:?}"
        );
    }
}
