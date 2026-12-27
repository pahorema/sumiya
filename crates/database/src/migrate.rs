//! Schema versions. Each step runs once, inside one transaction for all of them.
use crate::{maintenance, settings};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use std::path::{Path, PathBuf};
use sumiya_core::{Result, Settings, digest, ensure, text};

pub(crate) const LATEST: u32 = 11;
const STEPS: [&str; LATEST as usize] = [
    include_str!("../migrations/001.sql"),
    include_str!("../migrations/002.sql"),
    include_str!("../migrations/003.sql"),
    include_str!("../migrations/004.sql"),
    include_str!("../migrations/005.sql"),
    include_str!("../migrations/006.sql"),
    include_str!("../migrations/007.sql"),
    include_str!("../migrations/008.sql"),
    include_str!("../migrations/009.sql"),
    include_str!("../migrations/010.sql"),
    include_str!("../migrations/011.sql"),
];

pub(super) fn version(db: &Connection) -> Result<u32> {
    let found = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    ensure!(
        found <= LATEST,
        Unsupported,
        "the profile was written by a newer version (schema {found}, this one knows {LATEST})"
    );
    Ok(found)
}

/// Where the copy made before leaving schema `from` goes.
pub(crate) fn snapshot_before_upgrade(database: &Path, from: u32) -> PathBuf {
    database
        .with_file_name("backups")
        .join(format!("before-schema-{}-from-{from}.sqlite", from + 1))
}

pub(crate) fn upgrade(db: &mut Connection, path: &Path) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Another instance may have upgraded the file while we waited for the lock.
    let current = version(&tx)?;
    if current == LATEST {
        return Ok(());
    }
    if current > 0 {
        // A failed attempt can leave a snapshot of a now older state. Keep both.
        let mut copy = snapshot_before_upgrade(path, current);
        let mut attempt = 0;
        while copy.try_exists()? {
            attempt += 1;
            copy =
                snapshot_before_upgrade(path, current).with_extension(format!("{attempt}.sqlite"));
        }
        // Keep the write lock from snapshot through commit. SQLite's backup API
        // needs a separate reader while this connection holds a write transaction.
        maintenance::copy(&crate::reopen(path)?, &copy)?;
    }
    for step in current..LATEST {
        tx.execute_batch(STEPS[step as usize])?;
        if step + 1 == 7 {
            fill_columns(&tx)?;
        }
    }
    tx.commit()?;
    tracing::info!(from = current, to = LATEST, "database upgraded");
    Ok(())
}

/// The part of step 7 that SQL alone cannot do: folding titles, splitting names,
/// renaming preferences of local books, converting the settings.
fn fill_columns(tx: &Transaction<'_>) -> Result<()> {
    let books = tx
        .prepare("SELECT id,title,author,artist,genres,package,url FROM manga")?
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, title, author, artist, genres, package, url) in books {
        let list: Vec<String> = serde_json::from_str::<Vec<String>>(&genres)
            .unwrap_or_default()
            .iter()
            .flat_map(|g| g.split(','))
            .map(|g| g.trim().to_owned())
            .filter(|g| !g.is_empty())
            .collect();
        tx.prepare_cached("UPDATE manga SET sort_key=?,genres=? WHERE id=?")?
            .execute(params![
                text::sort_key(&title),
                serde_json::to_string(&list)?,
                id
            ])?;
        for genre in &list {
            tx.prepare_cached("INSERT OR IGNORE INTO manga_genre VALUES(?,?)")?
                .execute(params![id, genre])?;
        }
        for (names, role) in [(author, 0), (artist, 1)] {
            for name in names
                .iter()
                .flat_map(|n| n.split([',', ';']))
                .map(str::trim)
            {
                if !name.is_empty() {
                    tx.prepare_cached("INSERT OR IGNORE INTO manga_person VALUES(?,?,?)")?
                        .execute(params![id, name, role])?;
                }
            }
        }
        if package == "local" {
            tx.execute(
                "UPDATE OR IGNORE setting SET key=? WHERE key=?",
                params![
                    format!("book/{id}"),
                    format!("local/{}", digest(url.as_bytes()))
                ],
            )?;
        }
    }
    let chapters = tx
        .prepare("SELECT id,title FROM chapter")?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, title) in chapters {
        tx.prepare_cached("UPDATE chapter SET number=coalesce(number,?),volume=? WHERE id=?")?
            .execute(params![
                text::chapter_number(&title),
                text::volume_number(&title),
                id
            ])?;
    }
    let raw = settings::get::<serde_json::Value>(tx, "settings")?;
    let mut next = raw.as_ref().map(Settings::from_saved).unwrap_or_default();
    keep_reader_keys(tx, &mut next)?;
    if raw.is_some() || !next.shortcuts.0.is_empty() {
        settings::set(tx, "settings", &next)?;
    }
    // The upgrade itself is not a change made by the reader.
    tx.execute_batch("UPDATE manga SET modified=0; UPDATE chapter SET modified=0;")?;
    Ok(())
}

/// Version 0.2 kept the page turning keys with each title. They now belong to the
/// whole application, so the first ones that differ from the defaults are kept.
fn keep_reader_keys(tx: &Transaction<'_>, next: &mut Settings) -> Result<()> {
    let mut stmt = tx.prepare(
        "SELECT json_extract(value,'$.next_key'),json_extract(value,'$.previous_key') FROM setting
         WHERE (key LIKE 'book/%' OR key LIKE 'source/%' OR key='reader') AND json_type(value)='object' ORDER BY rowid DESC",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        for (column, usual, command) in [
            (0, "PageDown", "reader-next"),
            (1, "PageUp", "reader-previous"),
        ] {
            if let Some(key) = row.get::<_, Option<String>>(column)?
                && key != usual
                && !key.is_empty()
            {
                next.shortcuts.keep_page_keys(command, vec![key]);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Database;
    use sumiya_core::{MangaId, Mode, PreferenceScope, Preferences, Theme};

    fn old_profile(path: &Path) {
        let db = Connection::open(path).unwrap();
        for step in &STEPS[..6] {
            db.execute_batch(step).unwrap();
        }
        let local = r"D:\Manga\Città.cbz";
        db.execute_batch(
            r#"INSERT INTO repo VALUES(1,'https://example.org','fp','{}','{"name":"Prova"}');
            INSERT INTO install VALUES('p',1,3,'h','c','[{"id":7,"name":"Fonte","language":"it","configurable":true}]');
            INSERT INTO manga VALUES(1,'p',7,'/a','{"title":"The Città Vuota","author":"A. Uno, B. Due","genres":["Drama","Slice of Life"],"status":1,"cover":"https://x.org/c.jpg","description":" Una storia ","memo":"{\"k\":1}"}',1),
              (2,'p',7,'/b','{"title":"Altro","genres":"Horror, Azione"}',0),(3,'p',7,'/c','rotto',0);
            INSERT INTO chapter(id,manga,url,data,position,pages,offline,progress,visited,finished,bookmark) VALUES
              (1,1,'c1','{"title":"Vol.2 Ch.11","number":11.5,"uploaded":1700000000123,"scanlator":"Gruppo"}',1,20,1,20,100,1,0),
              (2,1,'c2','{"title":"Capitolo 12","number":-1}',0,NULL,0,0,NULL,0,1);
            INSERT INTO category VALUES('Weekend'); INSERT INTO membership VALUES(1,'Weekend');
            INSERT INTO download(chapter,state) VALUES(2,'paused');
            INSERT INTO setting VALUES('settings','{"english":true,"theme":1,"grid":true}'),
              ('book/1','{"layout":"Double","mode":1,"next_key":"n","previous_key":"PageUp"}');"#,
        )
        .unwrap();
        db.execute(
            "INSERT INTO local_history VALUES(?1,'Città.cbz',4,9,500,1,x'01'),('D:\\solo.cbz','solo.cbz',1,3,0,1,NULL)",
            [local],
        )
        .unwrap();
        db.execute(
            "INSERT INTO setting VALUES(?,?)",
            [
                format!("local/{}", digest(local.as_bytes())),
                r#"{"layout":"Strip"}"#.to_owned(),
            ],
        )
        .unwrap();
    }

    #[test]
    fn a_version_0_2_profile_keeps_everything() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reader.sqlite");
        old_profile(&path);
        let db = Database::open(&path).unwrap();
        db.read(|c| {
            let book: (String, String, String, String, i64, String, Option<i64>) = c.query_row(
                "SELECT title,sort_key,author,genres,publication,memo,added FROM manga WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )?;
            assert_eq!(book.0, "The Città Vuota");
            assert_eq!(book.1, "citta vuota");
            assert_eq!(book.3, r#"["Drama","Slice of Life"]"#);
            assert_eq!((book.4, book.5.as_str()), (1, r#"{"k":1}"#));
            assert!(book.6.is_some());
            let genres: String = c.query_row("SELECT genres FROM manga WHERE id=2", [], |r| r.get(0))?;
            assert_eq!(genres, r#"["Horror","Azione"]"#);
            let people: i64 = c.query_row("SELECT count(*) FROM manga_person WHERE manga=1", [], |r| r.get(0))?;
            assert_eq!(people, 2);
            let chapter: (f64, f64, i64, String) = c.query_row(
                "SELECT number,volume,uploaded,scanlator FROM chapter WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            assert_eq!(chapter, (11.5, 2., 1_700_000_000, "Gruppo".to_owned()));
            let number: f64 = c.query_row("SELECT number FROM chapter WHERE id=2", [], |r| r.get(0))?;
            assert_eq!(number, 12.);
            let stat: (i64, i64, i64, i64, i64) = c.query_row(
                "SELECT total,unread,saved,bookmarks,visited FROM manga_stat WHERE manga=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
            assert_eq!(stat, (2, 1, 1, 1, 100));
            let local: (i64, i64, i64, Option<i64>, i64, i64) = c.query_row(
                "SELECT c.progress,c.pages,c.finished,c.visited,m.favorite,length(a.thumbnail) FROM manga m
                 JOIN chapter c ON c.manga=m.id JOIN artwork a ON a.manga=m.id WHERE m.package='local' AND m.title='Città.cbz'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )?;
            assert_eq!(local, (4, 9, 0, Some(500), 1, 1));
            let fresh: (i64, Option<i64>) = c.query_row(
                "SELECT c.progress,c.visited FROM chapter c JOIN manga m ON m.id=c.manga WHERE m.title='solo.cbz'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!(fresh, (0, None));
            let source: (String, i64) =
                c.query_row("SELECT language,configurable FROM source WHERE id=7", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            assert_eq!(source, ("it".to_owned(), 1));
            let hit: i64 = c.query_row("SELECT rowid FROM manga_fts WHERE manga_fts MATCH 'citta vuot*'", [], |r| r.get(0))?;
            assert_eq!(hit, 1);
            Ok(())
        })
        .unwrap();
        let settings = db.settings().unwrap();
        assert_eq!(
            (settings.language.as_str(), settings.appearance.theme),
            ("en", Theme::Light)
        );
        assert_eq!(settings.shortcuts.0["reader-next"], ["N"]);
        assert!(!settings.shortcuts.0.contains_key("reader-previous"));
        let kept = |id| {
            db.preferences(&[PreferenceScope::Manga(MangaId(id))])
                .unwrap()
                .0
        };
        assert_eq!(kept(1).layout, Mode::Double);
        let local: i64 = db
            .read(|c| {
                Ok(
                    c.query_row("SELECT id FROM manga WHERE title='Città.cbz'", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(
            kept(local),
            Preferences {
                layout: Mode::Strip,
                ..Preferences::default()
            }
        );
        assert!(db.check().unwrap().ok);
        assert!(snapshot_before_upgrade(db.path(), 6).is_file());
        // Opening again changes nothing.
        drop(db);
        Database::open(&path).unwrap();
    }

    #[test]
    fn local_paths_keep_the_last_spelling_and_progress() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reader.sqlite");
        let old = crate::connect(&path).unwrap();
        for step in &STEPS[..8] {
            old.execute_batch(step).unwrap();
        }
        old.execute_batch(
            r"INSERT INTO library_root(id,path,enabled,scanned) VALUES(7,'/Books',0,123);
              INSERT INTO manga(id,package,source,url,title) VALUES(1,'local',0,'/Books/a.cbz','a');
              INSERT INTO chapter(id,manga,url,position,progress) VALUES(10,1,'/Books/a.cbz',0,5);
              INSERT INTO local_file VALUES('/Books/A.cbz',10,7,30,40,'read',1);
              INSERT INTO archive_index VALUES('/Books/A.cbz',30,40,1,'{}',1),('D:\Books\A.cbz',30,40,1,'{}',1);",
        )
        .unwrap();
        drop(old);
        let db = Database::open(&path).unwrap();
        db.write(|tx| {
            let progress: i64 = tx.query_row(
                "SELECT c.progress FROM local_file f JOIN chapter c ON c.id=f.chapter JOIN library_root r ON r.id=f.root
                 WHERE f.path='/Books/a.cbz' AND c.id=10 AND f.size=30 AND f.modified=40 AND f.fingerprint='read'
                 AND f.missing AND r.id=7 AND NOT r.enabled AND r.scanned=123",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(progress, 5);
            tx.execute_batch(
                r"INSERT INTO library_root(path) VALUES('/books'),('D:\Books');
                  INSERT INTO chapter(id,manga,url,position) VALUES(11,1,'/Books/A.cbz',1),(12,1,'D:\Books\A.cbz',2);
                  INSERT INTO local_file VALUES('/Books/A.cbz',11,7,30,40,'copy',0),('D:\Books\A.cbz',12,NULL,30,40,'win',0);",
            )?;
            assert_eq!(tx.execute(r"INSERT OR IGNORE INTO library_root(path) VALUES('d:\books')", [])?, 0);
            assert_eq!(tx.execute(r"INSERT OR IGNORE INTO local_file VALUES('d:\books\a.cbz',12,NULL,30,40,'win',0)", [])?, 0);
            let cached: String = tx.query_row("SELECT path FROM archive_index", [], |r| r.get(0))?;
            assert_eq!(cached, r"d:\books\a.cbz");
            Ok(())
        })
        .unwrap();
        assert!(db.check().unwrap().ok);
    }

    #[test]
    fn every_older_schema_upgrades() {
        for from in 0..LATEST as usize {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("reader.sqlite");
            let old = crate::connect(&path).unwrap();
            for step in &STEPS[..from] {
                old.execute_batch(step).unwrap();
            }
            drop(old);
            let db = Database::open(&path).unwrap();
            assert_eq!(db.check().unwrap().schema, LATEST, "from {from}");
        }
    }

    #[test]
    fn a_retry_snapshots_the_current_profile_without_replacing_the_previous_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reader.sqlite");
        old_profile(&path);
        let previous = snapshot_before_upgrade(&path, 6);
        let backups = dir.path().join("backups");
        std::fs::create_dir(&backups).unwrap();
        std::fs::copy(&path, &previous).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute("INSERT INTO category(name) VALUES('Recently added')", [])
            .unwrap();
        Database::open(&path).unwrap();
        let fresh = backups
            .read_dir()
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|p| p != &previous)
            .unwrap();
        let count = |path: &Path| {
            let db = Connection::open(path).unwrap();
            assert_eq!(version(&db).unwrap(), 6);
            db.query_row("SELECT count(*) FROM category", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!((count(&previous), count(&fresh)), (1, 2));
    }

    #[test]
    fn reader_keys_survive_without_global_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reader.sqlite");
        old_profile(&path);
        Connection::open(&path)
            .unwrap()
            .execute("DELETE FROM setting WHERE key='settings'", [])
            .unwrap();
        let db = Database::open(&path).unwrap();
        assert_eq!(db.settings().unwrap().shortcuts.0["reader-next"], ["N"]);
    }

    #[test]
    fn a_newer_profile_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reader.sqlite");
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "user_version", LATEST + 1).unwrap();
        drop(db);
        let e = Database::open(&path).err().unwrap();
        assert_eq!(e.kind(), sumiya_core::ErrorKind::Unsupported);
        let mode: String = Connection::open(&path)
            .unwrap()
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "delete");
    }

    #[test]
    fn an_upgrade_reserves_numbers_still_in_use_outside_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reader.sqlite");
        let db = crate::connect(&path).unwrap();
        for step in &STEPS[..10] {
            db.execute_batch(step).unwrap();
        }
        db.execute_batch(
            "INSERT INTO cache_entry VALUES('covers','42-0',10,1),('online','54',20,1);
             INSERT INTO setting VALUES('chapter/66','{}');",
        )
        .unwrap();
        drop(db);
        Database::open(&path)
            .unwrap()
            .write(|tx| {
                assert_eq!(crate::next_manga_id(tx)?, 43);
                assert_eq!(crate::next_chapter_id(tx)?, 67);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn counters_and_text_follow_every_change() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        db.write(|tx| {
            tx.execute_batch(
                "INSERT INTO manga(id,package,source,url,title) VALUES(1,'p',1,'a','Vagabond');
                 INSERT INTO chapter(manga,url,position,title) VALUES(1,'1',0,'Uno'),(1,'2',1,'Due'),(1,'3',2,'Tre');
                 UPDATE chapter SET finished=1,visited=50 WHERE url='1';
                 UPDATE chapter SET visited=90,offline=1 WHERE url='2';
                 DELETE FROM chapter WHERE url='3';
                 INSERT INTO manga_alias VALUES(1,'バガボンド','ja');",
            )?;
            Ok(())
        })
        .unwrap();
        let stat = |db: &Database| -> (i64, i64, i64, Option<i64>) {
            db.read(|c| {
                Ok(c.query_row(
                    "SELECT total,unread,saved,visited FROM manga_stat",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?)
            })
            .unwrap()
        };
        assert_eq!(stat(&db), (2, 1, 1, Some(90)));
        db.write(|tx| Ok(tx.execute("UPDATE chapter SET visited=NULL WHERE url='2'", [])?))
            .unwrap();
        assert_eq!(stat(&db), (2, 1, 1, Some(50)));
        let found = |table: &str, q: &str| -> i64 {
            db.read(|c| {
                Ok(c.query_row(
                    &format!("SELECT count(*) FROM {table} WHERE {table} MATCH ?"),
                    [q],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
        };
        assert_eq!(
            (found("manga_fts", "vagab*"), found("manga_tri", "ガボン")),
            (1, 1)
        );
        assert_eq!(
            (found("chapter_fts", "due"), found("chapter_fts", "tre")),
            (1, 0)
        );
        db.write(|tx| Ok(tx.execute("UPDATE manga SET title='Real' WHERE id=1", [])?))
            .unwrap();
        assert_eq!(
            (found("manga_fts", "vagab*"), found("manga_fts", "real")),
            (0, 1)
        );
        assert_eq!(found("manga_tri", "ガボン"), 1);
        let modified: i64 = db
            .read(|c| Ok(c.query_row("SELECT modified FROM manga", [], |r| r.get(0))?))
            .unwrap();
        assert!(modified > 1_700_000_000_000);
        db.write(|tx| {
            Ok(tx.execute("DELETE FROM chapter", [])? + tx.execute("DELETE FROM manga", [])?)
        })
        .unwrap();
        assert_eq!(found("manga_fts", "real"), 0);
        assert!(db.check().unwrap().ok);
    }
}
