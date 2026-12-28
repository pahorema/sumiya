//! The profile's SQLite file: one writer, several readers, versioned schema.
//!
//! Readers never wait for the writer (WAL). Writes run one at a time inside an
//! immediate transaction, so two windows of the application, or two processes, take
//! turns instead of failing half way.
#![forbid(unsafe_code)]

mod maintenance;
mod migrate;
mod secrets;
mod settings;

pub use maintenance::{Health, TableSize};
pub(crate) use migrate::LATEST;
pub use rusqlite::{self, Connection, OptionalExtension, Row, Transaction, params, types};
pub use secrets::Secrets;

use rusqlite::{OpenFlags, TransactionBehavior, functions::FunctionFlags};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use sumiya_core::{Context, Error, ErrorKind, Result, ensure, text};
use sumiya_diagnostics::Metric;

const READERS: usize = 6;
/// On Windows, the one that handles long paths and keeps the system's own file locking.
const VFS: &str = if cfg!(windows) {
    "win32-longpath"
} else {
    "unix"
};

struct Readers {
    idle: Vec<Connection>,
    open: usize,
    generation: u64,
}
struct Inner {
    path: PathBuf,
    writer: Mutex<Connection>,
    readers: Mutex<Readers>,
    returned: Condvar,
}
/// Cheap to clone. Every method blocks: call from a worker thread, never from the
/// interface.
#[derive(Clone)]
pub struct Database(Arc<Inner>);

/// Call in the write transaction immediately before inserting the title.
pub fn next_manga_id(db: &Connection) -> Result<i64> {
    Ok(db
        .prepare_cached(
            "SELECT max(manga,coalesce((SELECT max(id) FROM manga),0))+1 FROM removed_id",
        )?
        .query_row([], |r| r.get(0))?)
}

/// Call in the write transaction immediately before inserting the chapter.
pub fn next_chapter_id(db: &Connection) -> Result<i64> {
    Ok(db
        .prepare_cached(
            "SELECT max(chapter,coalesce((SELECT max(id) FROM chapter),0))+1 FROM removed_id",
        )?
        .query_row([], |r| r.get(0))?)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn destination(path: &Path) -> Result<(PathBuf, &OsStr)> {
    let name = path
        .file_name()
        .or_kind(ErrorKind::Invalid, "database without a name")?;
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)?;
    Ok((folder.canonicalize()?, name))
}

pub(crate) fn connect(path: &Path) -> Result<Connection> {
    connect_with(path, OpenFlags::default())
}

// Only opening a profile may create it. A vanished file is not an empty profile.
fn reopen(path: &Path) -> Result<Connection> {
    connect_with(path, OpenFlags::default() - OpenFlags::SQLITE_OPEN_CREATE)
}

fn connect_with(path: &Path, flags: OpenFlags) -> Result<Connection> {
    let db = Connection::open_with_flags_and_vfs(path, flags, VFS)?;
    db.busy_timeout(Duration::from_secs(8))?;
    db.set_prepared_statement_cache_capacity(192);
    db.pragma_update(None, "foreign_keys", true)?;
    db.pragma_update(None, "synchronous", "NORMAL")?;
    db.pragma_update(None, "temp_store", "MEMORY")?;
    db.pragma_update(None, "cache_size", -16_000)?;
    db.pragma_update(None, "mmap_size", 268_435_456_i64)?;
    // The schema itself calls both functions from views and triggers.
    let pure = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    db.create_scalar_function("title_key", 1, pure, |c| {
        Ok(text::title_key(c.get_raw(0).as_str().unwrap_or_default()))
    })?;
    db.create_scalar_function("search_form", 1, pure, |c| {
        Ok(text::search_forms(c.get_raw(0).as_str().unwrap_or_default()).join(" ¦ "))
    })?;
    Ok(db)
}

impl Database {
    /// Open the file, creating or upgrading it. An existing file is copied aside
    /// before its schema changes.
    pub fn open(path: &Path) -> Result<Self> {
        let (folder, name) = destination(path)?;
        let path = folder.join(name);
        let mut writer = connect(&path)?;
        // Changing journal mode writes the file, even if we then refuse its schema.
        let version = migrate::version(&writer)?;
        writer.pragma_update(None, "journal_mode", "WAL")?;
        writer.pragma_update(None, "journal_size_limit", 67_108_864)?;
        if version < LATEST {
            migrate::upgrade(&mut writer, &path)?;
        }
        Ok(Self(Arc::new(Inner {
            path,
            writer: Mutex::new(writer),
            readers: Mutex::new(Readers {
                idle: Vec::new(),
                open: 0,
                generation: 0,
            }),
            returned: Condvar::new(),
        })))
    }
    pub fn path(&self) -> &Path {
        &self.0.path
    }

    /// Run a query. The closure sees one consistent state of the whole database.
    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut lease = self.lease()?;
        let _timer = Metric::DbRead.timer();
        // Deferred: takes its snapshot with the first statement.
        let tx = lease.connection()?.transaction()?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    /// Change something. Everything the closure does is kept, or nothing if it fails.
    pub fn write<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        self.transaction(false, f)
    }

    /// The caller is about to discard the only other copy of a file. Flush this
    /// commit to the WAL before returning, without slowing down ordinary edits.
    pub fn write_durable<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        self.transaction(true, f)
    }

    fn transaction<T>(
        &self,
        durable: bool,
        f: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        struct Writer<'a> {
            db: MutexGuard<'a, Connection>,
            restore: bool,
        }
        impl Drop for Writer<'_> {
            fn drop(&mut self) {
                if self.restore
                    && let Err(e) = self.db.pragma_update(None, "synchronous", "NORMAL")
                {
                    tracing::warn!("restoring database write mode: {e}");
                }
            }
        }
        let wait = Metric::DbWait.timer();
        let mut writer = Writer {
            db: lock(&self.0.writer),
            restore: durable,
        };
        drop(wait);
        let _timer = Metric::DbWrite.timer();
        if durable {
            writer.db.pragma_update(None, "synchronous", "FULL")?;
        }
        let tx = writer
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    /// Release cached statements, pages and file mappings without disturbing a read
    /// in progress. Close its connection too once the snapshot has been returned.
    pub fn release_readers(&self) {
        let mut readers = lock(&self.0.readers);
        readers.generation += 1;
        let idle = std::mem::take(&mut readers.idle);
        readers.open -= idle.len();
        drop(readers);
        drop(idle);
    }

    fn lease(&self) -> Result<Lease<'_>> {
        let mut readers = lock(&self.0.readers);
        loop {
            let generation = readers.generation;
            if let Some(connection) = readers.idle.pop() {
                return Ok(Lease {
                    pool: self,
                    generation,
                    connection: Some(connection),
                });
            }
            if readers.open < READERS {
                readers.open += 1;
                drop(readers);
                let opened = reopen(&self.0.path).and_then(|db| {
                    db.pragma_update(None, "query_only", true)?;
                    Ok(db)
                });
                return match opened {
                    Ok(connection) => Ok(Lease {
                        pool: self,
                        generation,
                        connection: Some(connection),
                    }),
                    Err(e) => {
                        lock(&self.0.readers).open -= 1;
                        self.0.returned.notify_one();
                        Err(e)
                    }
                };
            }
            let wait = Metric::DbWait.timer();
            let (next, timeout) = self
                .0
                .returned
                .wait_timeout(readers, Duration::from_secs(30))
                .unwrap_or_else(PoisonError::into_inner);
            drop(wait);
            ensure!(
                !timeout.timed_out(),
                Busy,
                "all database readers are in use"
            );
            readers = next;
        }
    }
}

struct Lease<'a> {
    pool: &'a Database,
    generation: u64,
    connection: Option<Connection>,
}
impl Lease<'_> {
    fn connection(&mut self) -> Result<&mut Connection> {
        self.connection
            .as_mut()
            .ok_or_else(|| Error::new(ErrorKind::Internal, "reader already returned"))
    }
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            let mut readers = lock(&self.pool.0.readers);
            // A connection stuck inside a transaction would serve stale answers.
            if readers.generation == self.generation && connection.is_autocommit() {
                readers.idle.push(connection);
            } else {
                readers.open -= 1;
            }
            drop(readers);
            self.pool.0.returned.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    fn open(dir: &tempfile::TempDir) -> Database {
        Database::open(&dir.path().join("reader.sqlite")).unwrap()
    }

    #[test]
    fn moving_a_file_flushes_its_row_and_restores_the_writer_even_on_panic() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(&dir);
        let mode = |tx: &Transaction<'_>| -> Result<i64> {
            Ok(tx.query_row("PRAGMA synchronous", [], |row| row.get(0))?)
        };
        let ordinary = db.write(mode).unwrap();
        db.write_durable(|tx| {
            assert_eq!(mode(tx)?, 2);
            tx.execute("INSERT INTO category(name) VALUES('kept')", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(db.write(mode).unwrap(), ordinary);
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = db.write_durable::<()>(|tx| {
                tx.execute("DELETE FROM category", [])?;
                panic!("interrupted");
            });
        }));
        assert!(failed.is_err());
        assert_eq!(db.write(mode).unwrap(), ordinary);
        assert!(
            db.read(|c| Ok(c
                .prepare("SELECT 1 FROM category WHERE name='kept'")?
                .exists([])?))
                .unwrap()
        );
    }

    #[test]
    fn readers_see_a_steady_state_while_someone_writes() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(&dir);
        let count = |c: &Connection| -> Result<i64> {
            Ok(c.query_row("SELECT count(*) FROM category", [], |r| r.get(0))?)
        };
        db.read(|c| {
            assert_eq!(count(c)?, 0);
            db.write(|tx| {
                tx.execute("INSERT INTO category(name) VALUES('Weekend')", [])?;
                Ok(())
            })?;
            assert_eq!(count(c)?, 0);
            Ok(())
        })
        .unwrap();
        assert_eq!(db.read(count).unwrap(), 1);
        let failed: Result<()> = db.write(|tx| {
            tx.execute("DELETE FROM category", [])?;
            Err(Error::new(ErrorKind::Invalid, "changed my mind"))
        });
        assert!(failed.is_err());
        assert_eq!(db.read(count).unwrap(), 1);
        let refused = db.read(|c| Ok(c.execute("DELETE FROM category", [])?));
        assert!(refused.is_err());
    }

    #[test]
    fn memory_pressure_releases_idle_readers_but_not_a_live_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(&dir);
        // A registered function lives exactly as long as its connection.
        let track = |c: &Connection| -> Result<_> {
            let value = Arc::new(1);
            let lifetime = Arc::downgrade(&value);
            c.create_scalar_function("held", 0, FunctionFlags::SQLITE_UTF8, move |_| Ok(*value))?;
            Ok(lifetime)
        };
        for _ in 0..=READERS {
            let busy = db
                .read(|c| {
                    let busy = track(c)?;
                    let idle = db.read(track)?;
                    db.release_readers();
                    assert!(idle.upgrade().is_none());
                    assert_eq!(c.query_row("SELECT held()", [], |r| r.get::<_, i64>(0))?, 1);
                    Ok(busy)
                })
                .unwrap();
            assert!(busy.upgrade().is_none());
            // Detect leaked slots before the next read waits for a 30-second timeout.
            assert_eq!(lock(&db.0.readers).open, 0);
        }
        assert_eq!(
            db.read(|c| Ok(c.query_row("SELECT count(*) FROM tag", [], |r| r.get::<_, i64>(0))?))
                .unwrap(),
            0
        );
    }

    #[test]
    fn many_threads_and_two_instances() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (open(&dir), open(&dir));
        let barrier = Barrier::new(12);
        std::thread::scope(|scope| {
            for n in 0..12 {
                let db = if n % 2 == 0 { &one } else { &two };
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    for i in 0..20 {
                        db.write(|tx| {
                            tx.execute("INSERT INTO tag(name) VALUES(?)", [format!("{n}-{i}")])?;
                            Ok(())
                        })
                        .unwrap();
                        db.read(|c| {
                            Ok(
                                c.query_row("SELECT count(*) FROM tag", [], |r| {
                                    r.get::<_, i64>(0)
                                })?,
                            )
                        })
                        .unwrap();
                    }
                });
            }
        });
        let total: i64 = two
            .read(|c| Ok(c.query_row("SELECT count(*) FROM tag", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(total, 240);
        assert!(lock(&one.0.readers).open <= READERS);
    }

    #[test]
    fn long_unicode_paths() {
        let dir = tempfile::tempdir().unwrap();
        let deep = (0..15).fold(dir.path().to_path_buf(), |p, i| {
            p.join(format!("Raccolta 漫画 numero {i:03}"))
        });
        assert!(deep.as_os_str().len() > 260);
        let db = Database::open(&deep.join("reader.sqlite")).unwrap();
        db.write(|tx| Ok(tx.execute("INSERT INTO category(name) VALUES('a')", [])?))
            .unwrap();
        assert!(db.check().unwrap().ok);
    }
}
