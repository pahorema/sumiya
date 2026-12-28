//! Several computers and one meeting place.
use crate::{
    SyncService,
    testing::{Flip, Shared, fill, number, profile, source, sql, state, text},
};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use std::{
    collections::{BTreeMap, HashMap},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use sumiya_core::{Ctl, ErrorKind, Event, Priority};
use sumiya_database::Database;
use sumiya_exec::{Exec, ExecConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn ctl() -> Ctl {
    Ctl::new(Priority::Background)
}
fn exec() -> Exec {
    Exec::new(ExecConfig {
        async_threads: 2,
        cpu_threads: 2,
        disk_threads: 3,
    })
    .unwrap()
}
struct Computer {
    dir: tempfile::TempDir,
    db: Database,
    settings: Shared,
    sync: SyncService,
}
impl Computer {
    fn new(exec: &Exec, target: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        fill(&db);
        Self::on(exec, dir, db, target)
    }
    fn on(exec: &Exec, dir: tempfile::TempDir, db: Database, target: &str) -> Self {
        let settings = Shared::default();
        settings.lock().unwrap().backup.sync_target = Some(target.to_owned());
        let sync = SyncService::new(exec.clone(), db.clone(), Arc::new(Flip), source(&settings));
        Self {
            dir,
            db,
            settings,
            sync,
        }
    }
}
fn place() -> (tempfile::TempDir, String, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().to_string_lossy().into_owned();
    let inside = dir.path().join("sumiya-sync");
    (dir, target, inside)
}
fn names(folder: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    out.sort();
    out
}

// Paths of documents are not whole ones on Windows, which has no documents.
#[cfg(unix)]
#[path = "../../files/tests/common/mod.rs"]
mod documents;

#[cfg(unix)]
#[test]
fn sync_and_backup_with_a_document_provider_without_sizes_or_dates() {
    use crate::Backups;
    use sumiya_core::Paths;
    let drive = documents::provide();
    let exec = exec();
    let (_shared, target, inside) = place();
    let phone = Computer::new(&exec, documents::ROOT);
    let pc = Computer::new(&exec, &target);
    let root = Path::new(documents::ROOT);
    let shared = root.join("sumiya-sync");
    let backups = Backups::new(
        exec.clone(),
        phone.db.clone(),
        Paths::single(phone.dir.path()),
        source(&phone.settings),
        Some("phone".into()),
    );
    {
        let mut settings = phone.settings.lock().unwrap();
        settings.backup.folder = Some(root.to_owned());
        settings.backup.keep = 1;
    }
    exec.block_on(async {
        sql(&phone.db, "UPDATE manga SET favorite=1,added=5 WHERE id=1; UPDATE chapter SET progress=3 WHERE id=1;");
        phone.sync.run(&ctl()).await.unwrap();
        std::fs::create_dir(&inside).unwrap();
        for (path, data) in &drive.lock().unwrap().items {
            if path.parent() == Some(&shared) {
                std::fs::write(inside.join(path.file_name().unwrap()), data.as_ref().unwrap()).unwrap();
            }
        }
        pc.sync.run(&ctl()).await.unwrap();
        assert_eq!(number(&pc.db, "SELECT progress FROM chapter WHERE id=1"), 3);
        sql(&pc.db, "UPDATE chapter SET progress=8 WHERE id=1;");
        pc.sync.run(&ctl()).await.unwrap();
        for name in names(&inside) {
            drive.lock().unwrap().items.insert(shared.join(&name), Some(std::fs::read(inside.join(name)).unwrap()));
        }
        phone.sync.run(&ctl()).await.unwrap();
        assert_eq!(number(&phone.db, "SELECT progress FROM chapter WHERE id=1"), 8);
        sql(&phone.db, "UPDATE chapter SET progress=12 WHERE id=1;");
        drive.lock().unwrap().truncate = true;
        assert!(phone.sync.run(&ctl()).await.is_err());
        drive.lock().unwrap().truncate = false;
        assert!(phone.sync.run(&ctl()).await.unwrap().sent > 0);
        let first = backups.run_if_due(&ctl()).await.unwrap().unwrap();
        let actual = drive.lock().unwrap().items[&first].as_ref().unwrap().len();
        assert_eq!(backups.inspect(first.clone(), &ctl()).await.unwrap().bytes, actual as u64);
        crate::verify_backup(&first, &ctl()).unwrap();
        let due = || sql(&phone.db, "DELETE FROM setting WHERE key='backup/auto'");
        due();
        drive.lock().unwrap().truncate = true;
        assert!(backups.run_if_due(&ctl()).await.is_err());
        drive.lock().unwrap().truncate = false;
        assert_eq!(backups.automatic(&ctl()).await.unwrap(), [first]);
        due();
        let latest = backups.run_if_due(&ctl()).await.unwrap().unwrap();
        assert_eq!(backups.automatic(&ctl()).await.unwrap(), [latest]);
        due();
        let other = root.join("sumiya-auto-2000-01-01-000000.sumiya");
        drive.lock().unwrap().sibling_on_upload = Some(other.clone());
        let this = backups.run_if_due(&ctl()).await.unwrap().unwrap();
        assert_eq!(backups.automatic(&ctl()).await.unwrap(), [this.clone(), other.clone()]);
        due();
        drive.lock().unwrap().listing_error = true;
        let new = backups.run_if_due(&ctl()).await.unwrap().unwrap();
        drive.lock().unwrap().listing_error = false;
        crate::verify_backup(&new, &ctl()).unwrap();
        assert_eq!(backups.automatic(&ctl()).await.unwrap(), [new, this, other.clone()]);
        let another = Backups::new(exec.clone(), pc.db.clone(), Paths::single(pc.dir.path()), source(&pc.settings), Some("pc".into()));
        {
            let mut s = pc.settings.lock().unwrap();
            s.backup.folder = Some(root.to_owned());
            s.backup.keep = 1;
        }
        let foreign = another.run_if_due(&ctl()).await.unwrap().unwrap();
        due();
        let latest = backups.run_if_due(&ctl()).await.unwrap().unwrap();
        assert_eq!(backups.automatic(&ctl()).await.unwrap(), [latest.clone(), foreign.clone(), other.clone()]);
        assert_eq!(another.automatic(&ctl()).await.unwrap(), [foreign.clone(), latest, other]);
        crate::verify_backup(&foreign, &ctl()).unwrap();
        drive.lock().unwrap().absent = true;
        assert_eq!(phone.sync.run(&ctl()).await.unwrap_err().message_key(), "error-sync-folder");
        assert_eq!(backups.automatic(&ctl()).await.unwrap_err().message_key(), "error-backup-folder");
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn through_a_folder() {
    let exec = exec();
    let (_place, target, inside) = place();
    let (a, b) = (Computer::new(&exec, &target), Computer::new(&exec, &target));
    exec.block_on(async {
        sql(&a.db, "UPDATE manga SET favorite=1,added=5,notes='segreto?' WHERE id=1; UPDATE chapter SET progress=3,visited=9 WHERE id=1;");
        let first = a.sync.run(&ctl()).await.unwrap();
        assert!(first.sent > 0 && first.received == 0);
        let events = exec.bus().subscribe(None);
        let got = b.sync.run(&ctl()).await.unwrap();
        assert!(got.received >= 2, "{got:?}");
        assert!(events.drain().contains(&Event::Library));
        a.sync.run(&ctl()).await.unwrap();
        assert_eq!(state(&a.db), state(&b.db));
        // Nothing new: nothing is written.
        let quiet = names(&inside);
        for c in [&a, &b, &a] {
            let r = c.sync.run(&ctl()).await.unwrap();
            assert_eq!((r.received, r.sent, r.pending), (0, 0, 0));
        }
        assert_eq!(names(&inside), quiet);
        // Small changes travel in small files, and are folded together in the end.
        for page in 4..18 {
            sql(&b.db, &format!("UPDATE chapter SET progress={page} WHERE id=1;"));
            assert_eq!(b.sync.run(&ctl()).await.unwrap().sent, 1);
        }
        assert!(names(&inside).iter().filter(|n| n.ends_with(".log")).count() >= 14);
        a.sync.run(&ctl()).await.unwrap();
        assert_eq!(number(&a.db, "SELECT progress FROM chapter WHERE id=1"), 17);
        for n in 0..10 {
            sql(&b.db, &format!("UPDATE manga SET rating={} WHERE id=2;", n + 1));
            b.sync.run(&ctl()).await.unwrap();
        }
        assert!(names(&inside).len() < 20, "{:?}", names(&inside));
        // Someone who missed all of that catches up from one large file.
        let c = Computer::new(&exec, &target);
        c.sync.run(&ctl()).await.unwrap();
        a.sync.run(&ctl()).await.unwrap();
        assert_eq!(state(&c.db), state(&b.db));
        let status = c.sync.status().await.unwrap();
        assert_eq!(status.others.len(), 2);
        assert!(status.last.is_some() && status.error.is_none());
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn clearing_a_visit_by_hand_travels_even_when_expiry_catches_up_before_the_exchange() {
    use sumiya_core::{ChapterId, Paths};
    use sumiya_library::Library;

    let exec = exec();
    let (_place, target, _) = place();
    let (a, b) = (Computer::new(&exec, &target), Computer::new(&exec, &target));
    let library = Library::new(a.db.clone(), exec.clone(), Paths::single(a.dir.path()));
    let mut settings = a.db.settings().unwrap();
    settings.privacy.history_days = Some(7);
    a.db.save_settings(&settings).unwrap();
    sql(
        &a.db,
        "UPDATE chapter SET progress=4,visited=10 WHERE id=1;",
    );
    exec.block_on(async {
        a.sync.run(&ctl()).await.unwrap();
        b.sync.run(&ctl()).await.unwrap();
        library.forget_visits(&[ChapterId(1)]).unwrap();
        a.sync.note_changes(&ctl()).await.unwrap();
        library.prune_history().unwrap();
        b.sync.run(&ctl()).await.unwrap();
        assert_eq!(number(&b.db, "SELECT visited FROM chapter WHERE id=1"), 10);
        a.sync.run(&ctl()).await.unwrap();
        b.sync.run(&ctl()).await.unwrap();
        assert_eq!(
            number(&b.db, "SELECT visited IS NULL FROM chapter WHERE id=1"),
            1
        );
        assert_eq!(number(&b.db, "SELECT progress FROM chapter WHERE id=1"), 4);
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn files_that_arrive_late_or_broken() {
    let exec = exec();
    let (_place, target, inside) = place();
    let (a, b) = (Computer::new(&exec, &target), Computer::new(&exec, &target));
    exec.block_on(async {
        sql(&a.db, "UPDATE manga SET rating=30 WHERE id=1;");
        a.sync.run(&ctl()).await.unwrap();
        // The program that copies the folder has brought the head, not the rest.
        let all = names(&inside)
            .into_iter()
            .find(|n| n.ends_with(".all"))
            .unwrap();
        let hidden = inside.join("..").join("later");
        std::fs::rename(inside.join(&all), &hidden).unwrap();
        let r = b.sync.run(&ctl()).await.unwrap();
        assert_eq!((r.received, r.pending), (0, 1));
        // Half of it.
        let raw = std::fs::read(&hidden).unwrap();
        std::fs::write(inside.join(&all), &raw[..raw.len() / 2]).unwrap();
        assert_eq!(b.sync.run(&ctl()).await.unwrap().pending, 1);
        std::fs::write(inside.join(&all), &raw).unwrap();
        // Copies that cloud programs make of files they cannot merge are ignored.
        let head = names(&inside)
            .into_iter()
            .find(|n| n.ends_with(".head"))
            .unwrap();
        std::fs::copy(
            inside.join(&head),
            inside.join(format!("{} (1).head", &head[..16])),
        )
        .unwrap();
        std::fs::write(inside.join("0123456789abcdef.head"), b"garbage").unwrap();
        let r = b.sync.run(&ctl()).await.unwrap();
        assert_eq!((r.received, r.pending), (1, 1));
        assert_eq!(number(&b.db, "SELECT rating FROM manga WHERE id=1"), 30);
        // The place was emptied: everybody starts again and nothing is lost.
        for name in names(&inside) {
            std::fs::remove_file(inside.join(name)).unwrap();
        }
        sql(&b.db, "UPDATE manga SET rating=31 WHERE id=1;");
        b.sync.run(&ctl()).await.unwrap();
        a.sync.run(&ctl()).await.unwrap();
        assert_eq!(state(&a.db), state(&b.db));
        // The drive is not there at all.
        let nowhere = if cfg!(windows) {
            r"Z:\non\esiste"
        } else {
            "/run/media/nobody/non/esiste"
        };
        let gone = Computer::new(&exec, nowhere);
        let e = gone.sync.run(&ctl()).await.unwrap_err();
        assert_eq!(e.message_key(), "error-sync-folder");
        assert!(
            gone.sync
                .status()
                .await
                .unwrap()
                .error
                .unwrap()
                .starts_with("error-sync-folder\n")
        );
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn a_device_republishes_its_data_when_its_head_or_snapshot_is_lost() {
    let exec = exec();
    let (_place, target, inside) = place();
    let a = Computer::new(&exec, &target);
    exec.block_on(async {
        sql(&a.db, "UPDATE manga SET rating=42 WHERE id=1;");
        a.sync.run(&ctl()).await.unwrap();
        let id = a.sync.status().await.unwrap().device;
        std::fs::write(inside.join(format!("{id}.head")), b"broken").unwrap();
        assert_eq!(a.sync.run(&ctl()).await.unwrap().sent, 1);
        let all = names(&inside)
            .into_iter()
            .find(|n| n.ends_with(".all"))
            .unwrap();
        std::fs::remove_file(inside.join(all)).unwrap();
        assert_eq!(a.sync.run(&ctl()).await.unwrap().sent, 1);
        assert_eq!(a.sync.status().await.unwrap().device, id);
        let b = Computer::new(&exec, &target);
        assert_eq!(b.sync.run(&ctl()).await.unwrap().pending, 0);
        assert_eq!(number(&b.db, "SELECT rating FROM manga WHERE id=1"), 42);
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn a_new_category_beats_an_undated_one_from_before_the_first_exchange() {
    let exec = exec();
    let (_place, target, _) = place();
    let (a, b) = (Computer::new(&exec, &target), Computer::new(&exec, &target));
    exec.block_on(async {
        // Give the older category the winning tie-breaker.
        let (old, new) =
            if a.sync.status().await.unwrap().device > b.sync.status().await.unwrap().device {
                (&a, &b)
            } else {
                (&b, &a)
            };
        new.sync.run(&ctl()).await.unwrap();
        sql(
            &old.db,
            "INSERT INTO category(name,position) VALUES('Series',1)",
        );
        old.sync.run(&ctl()).await.unwrap();
        sql(
            &new.db,
            "INSERT INTO category(name,position) VALUES('Series',2)",
        );
        new.sync.run(&ctl()).await.unwrap();
        old.sync.run(&ctl()).await.unwrap();
        for computer in [old, new] {
            assert_eq!(number(&computer.db, "SELECT position FROM category"), 2);
        }
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn a_bad_record_does_not_acknowledge_the_file() {
    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut writer = GzEncoder::new(Vec::new(), Compression::default());
        writer.write_all(bytes).unwrap();
        writer.finish().unwrap()
    }
    let exec = exec();
    let (_place, target, inside) = place();
    let (a, b) = (Computer::new(&exec, &target), Computer::new(&exec, &target));
    exec.block_on(async {
        sql(&a.db, "UPDATE manga SET rating=30 WHERE id=1;");
        a.sync.run(&ctl()).await.unwrap();
        let id = a.sync.status().await.unwrap().device;
        let head = inside.join(format!("{id}.head"));
        let original = std::fs::read(&head).unwrap();
        let mut manifest: serde_json::Value =
            serde_json::from_reader(GzDecoder::new(original.as_slice())).unwrap();
        let snapshot = &mut manifest["snapshot"];
        let file = inside.join(snapshot["name"].as_str().unwrap());
        let good = std::fs::read(&file).unwrap();
        // Both the transport digest and gzip trailer are valid. The known
        // record itself is incomplete.
        let bad = gzip(br#"{"k":"manga","i":"[5,\"/a\"]","f":null}"#);
        snapshot["sha256"] = sumiya_core::digest(&bad).into();
        snapshot["bytes"] = bad.len().into();
        std::fs::write(&file, bad).unwrap();
        std::fs::write(&head, gzip(&serde_json::to_vec(&manifest).unwrap())).unwrap();
        assert_eq!(b.sync.run(&ctl()).await.unwrap().pending, 1);
        std::fs::write(head, original).unwrap();
        std::fs::write(file, good).unwrap();
        let report = b.sync.run(&ctl()).await.unwrap();
        assert_eq!((report.pending, report.received), (0, 1));
        assert_eq!(number(&b.db, "SELECT rating FROM manga WHERE id=1"), 30);
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn two_profiles_can_publish_different_changes_at_the_same_sequence() {
    let exec = exec();
    let (_place, target, inside) = place();
    let (a, b) = (Computer::new(&exec, &target), Computer::new(&exec, &target));
    exec.block_on(async {
        a.sync.run(&ctl()).await.unwrap();
        let id = a.sync.status().await.unwrap().device;
        let head = inside.join(format!("{id}.head"));
        let common = std::fs::read(&head).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reader.sqlite");
        a.db.copy_to(&path).unwrap();
        let twin = Computer::on(&exec, dir, Database::open(&path).unwrap(), &target);
        sql(&a.db, "UPDATE manga SET rating=30 WHERE id=1;");
        a.sync.run(&ctl()).await.unwrap();
        b.sync.run(&ctl()).await.unwrap();
        // An offline copy only saw the common snapshot. Its second head
        // replaces the one that b has just read.
        std::fs::write(&head, common).unwrap();
        sql(&twin.db, "UPDATE manga SET rating=40 WHERE id=2;");
        twin.sync.run(&ctl()).await.unwrap();
        assert_eq!(twin.sync.status().await.unwrap().device, id);
        b.sync.run(&ctl()).await.unwrap();
        assert_eq!(number(&b.db, "SELECT rating FROM manga WHERE id=1"), 30);
        assert_eq!(number(&b.db, "SELECT rating FROM manga WHERE id=2"), 40);
        assert_eq!(b.sync.run(&ctl()).await.unwrap().received, 0);
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn retiring_a_device_keeps_its_work_for_new_readers() {
    let exec = exec();
    let (_place, target, inside) = place();
    let (a, b) = (Computer::new(&exec, &target), Computer::new(&exec, &target));
    exec.block_on(async {
        a.sync.run(&ctl()).await.unwrap();
        sql(&b.db, "UPDATE manga SET rating=45 WHERE id=1;");
        b.sync.run(&ctl()).await.unwrap();
        a.sync.run(&ctl()).await.unwrap();
        let id = b.sync.status().await.unwrap().device;
        let unrelated = inside.join(format!("{id}-notes.txt"));
        std::fs::write(&unrelated, b"private").unwrap();
        a.sync.forget(&id, &ctl()).await.unwrap();
        assert_eq!(std::fs::read(unrelated).unwrap(), b"private");
        let c = Computer::new(&exec, &target);
        c.sync.run(&ctl()).await.unwrap();
        assert_eq!(number(&c.db, "SELECT rating FROM manga WHERE id=1"), 45);
        assert_eq!(c.sync.status().await.unwrap().others.len(), 1);
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn forgetting_a_damaged_device_requires_consent_and_recovers_later_changes() {
    let exec = exec();
    let (_place, target, inside) = place();
    let (a, b) = (Computer::new(&exec, &target), Computer::new(&exec, &target));
    exec.block_on(async {
        sql(&b.db, "UPDATE manga SET rating=10 WHERE id=1");
        b.sync.run(&ctl()).await.unwrap();
        let id = b.sync.status().await.unwrap().device;
        let all = names(&inside)
            .into_iter()
            .find(|n| n.ends_with(".all"))
            .unwrap();
        sql(&b.db, "UPDATE manga SET rating=40 WHERE id=2");
        b.sync.run(&ctl()).await.unwrap();
        std::fs::remove_file(inside.join(all)).unwrap();
        for (broken, pending) in [(id, 2), ("0123456789abcdef".to_owned(), 1)] {
            let path = inside.join(format!("{broken}.head"));
            if broken == "0123456789abcdef" {
                std::fs::write(&path, b"broken").unwrap();
            }
            assert_eq!(a.sync.run(&ctl()).await.unwrap().pending, pending);
            assert!(
                a.sync
                    .status()
                    .await
                    .unwrap()
                    .others
                    .iter()
                    .any(|d| d.id == broken)
            );
            let e = a.sync.forget(&broken, &ctl()).await.unwrap_err();
            assert_eq!(e.message_key(), "error-sync-incomplete");
            assert!(path.exists());
            a.sync.forget_incomplete(&broken, &ctl()).await.unwrap();
            assert!(!path.exists());
        }
        let c = Computer::new(&exec, &target);
        assert_eq!(c.sync.run(&ctl()).await.unwrap().pending, 0);
        assert_eq!(number(&c.db, "SELECT rating FROM manga WHERE id=2"), 40);
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn a_copied_profile_becomes_a_device_of_its_own() {
    let exec = exec();
    let (_place, target, _) = place();
    let a = Computer::new(&exec, &target);
    exec.block_on(async {
        sql(&a.db, "UPDATE manga SET rating=30 WHERE id=1;");
        a.sync.run(&ctl()).await.unwrap();
        // The whole profile is copied to another computer, identity included.
        let dir = tempfile::tempdir().unwrap();
        a.db.copy_to(&dir.path().join("reader.sqlite")).unwrap();
        let twin_db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let twin = Computer::on(&exec, dir, twin_db, &target);
        sql(&a.db, "UPDATE manga SET rating=40 WHERE id=1;");
        a.sync.run(&ctl()).await.unwrap();
        sql(&twin.db, "UPDATE manga SET rating=50 WHERE id=2;");
        twin.sync.run(&ctl()).await.unwrap();
        a.sync.run(&ctl()).await.unwrap();
        twin.sync.run(&ctl()).await.unwrap();
        let (x, y) = (
            a.sync.status().await.unwrap(),
            twin.sync.status().await.unwrap(),
        );
        assert_ne!(x.device, y.device);
        assert_eq!(state(&a.db), state(&twin.db));
        assert_eq!(
            text(&a.db, "SELECT group_concat(rating,' ') FROM manga"),
            "40 50"
        );
        // A device nobody uses any more is taken away; what it brought stays.
        let old = y.device;
        a.sync.forget(&old, &ctl()).await.unwrap();
        assert!(
            a.sync
                .status()
                .await
                .unwrap()
                .others
                .iter()
                .all(|d| d.id != old)
        );
        assert_eq!(number(&a.db, "SELECT rating FROM manga WHERE id=2"), 50);
        assert!(!twin.dir.path().join("none").exists());
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn only_what_was_chosen_travels() {
    let exec = exec();
    let (_place, target, _) = place();
    let (a, b) = (Computer::new(&exec, &target), Computer::new(&exec, &target));
    for c in [&a, &b] {
        let mut s = c.settings.lock().unwrap();
        s.backup.sync_library = false;
        s.backup.sync_statistics = false;
    }
    exec.block_on(async {
        sql(&a.db, "UPDATE manga SET rating=30,notes='privata' WHERE id=1; UPDATE chapter SET progress=3,visited=9 WHERE id=1;
            INSERT INTO session(title,source,started,seconds,pages) VALUES('T',5,1,60,3);");
        a.sync.run(&ctl()).await.unwrap();
        b.sync.run(&ctl()).await.unwrap();
        assert_eq!(number(&b.db, "SELECT progress FROM chapter WHERE id=1"), 3);
        assert_eq!(number(&b.db, "SELECT coalesce(rating,0)+length(notes) FROM manga WHERE id=1"), 0);
        assert_eq!(number(&b.db, "SELECT count(*) FROM session"), 0);
        // Changing one's mind brings the rest.
        for c in [&a, &b] {
            c.settings.lock().unwrap().backup.sync_library = true;
        }
        a.sync.run(&ctl()).await.unwrap();
        b.sync.run(&ctl()).await.unwrap();
        assert_eq!(number(&b.db, "SELECT rating FROM manga WHERE id=1"), 30);
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn reducing_the_shared_sections_replaces_the_old_snapshot() {
    let exec = exec();
    let (_place, target, inside) = place();
    let a = Computer::new(&exec, &target);
    exec.block_on(async {
        sql(
            &a.db,
            "UPDATE manga SET notes='private' WHERE id=1;
                    UPDATE chapter SET progress=3,visited=5 WHERE id=1;",
        );
        a.sync.run(&ctl()).await.unwrap();
        let id = a.sync.status().await.unwrap().device;
        let unrelated = inside.join(format!("{id}-notes.txt"));
        std::fs::write(&unrelated, b"private").unwrap();
        a.settings.lock().unwrap().backup.sync_library = false;
        a.sync.run(&ctl()).await.unwrap();
        assert_eq!(a.sync.status().await.unwrap().device, id);
        assert_eq!(std::fs::read(unrelated).unwrap(), b"private");
        let b = Computer::new(&exec, &target);
        b.sync.run(&ctl()).await.unwrap();
        assert_eq!(text(&b.db, "SELECT notes FROM manga WHERE id=1"), "");
        assert_eq!(number(&b.db, "SELECT progress FROM chapter WHERE id=1"), 3);
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn encrypted_places() {
    let exec = exec();
    let (_place, target, inside) = place();
    let (a, b) = (Computer::new(&exec, &target), Computer::new(&exec, &target));
    exec.block_on(async {
        a.sync
            .set_passphrase(Some("quattro parole a caso".into()))
            .await
            .unwrap();
        sql(
            &a.db,
            "UPDATE manga SET notes='cosa molto privata' WHERE id=1;",
        );
        a.sync.run(&ctl()).await.unwrap();
        for name in names(&inside) {
            let raw = std::fs::read(inside.join(&name)).unwrap();
            assert!(
                !raw.windows(7).any(|w| w == b"privata" || w == b"Titolo "),
                "{name}"
            );
        }
        assert_eq!(
            b.sync.run(&ctl()).await.unwrap_err().message_key(),
            "error-sync-passphrase"
        );
        b.sync
            .set_passphrase(Some("sbagliate".into()))
            .await
            .unwrap();
        assert_eq!(
            b.sync.run(&ctl()).await.unwrap_err().message_key(),
            "error-sync-passphrase"
        );
        b.sync
            .set_passphrase(Some("quattro parole a caso".into()))
            .await
            .unwrap();
        b.sync.run(&ctl()).await.unwrap();
        assert_eq!(
            text(&b.db, "SELECT notes FROM manga WHERE id=1"),
            "cosa molto privata"
        );
        // Never in clear by mistake.
        let (_open, plain, _) = place();
        Computer::new(&exec, &plain).sync.run(&ctl()).await.unwrap();
        a.settings.lock().unwrap().backup.sync_target = Some(plain);
        assert_eq!(
            a.sync.run(&ctl()).await.unwrap_err().message_key(),
            "error-sync-plain"
        );
    });
    exec.shutdown(Duration::from_secs(5));
}

/// Enough of a WebDAV server, with or without ETags.
#[derive(Default)]
struct Dav {
    files: BTreeMap<String, (Vec<u8>, u64)>,
    made: bool,
    count: u64,
    no_tags: bool,
    /// Lose the acknowledgement after committing a head.
    fail_after_head: bool,
    /// Another writer replaced a head just before a conditional DELETE.
    replace_before_delete: bool,
    /// Writes refused because the file was not as expected.
    refused: u32,
    seen: Vec<String>,
}
async fn dav(site: Arc<Mutex<Dav>>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/remote.php/dav", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let site = site.clone();
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut part = vec![0u8; 65536];
                let head = loop {
                    if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break at;
                    }
                    match stream.read(&mut part).await {
                        Ok(n) if n > 0 => raw.extend_from_slice(&part[..n]),
                        _ => return,
                    }
                };
                let text = String::from_utf8_lossy(&raw[..head]).into_owned();
                let mut lines = text.split("\r\n");
                let mut first = lines.next().unwrap().split(' ');
                let (method, path) = (
                    first.next().unwrap().to_owned(),
                    first.next().unwrap().to_owned(),
                );
                let headers: HashMap<String, String> = lines
                    .filter_map(|l| l.split_once(": "))
                    .map(|(k, v)| (k.to_lowercase(), v.to_owned()))
                    .collect();
                let length = headers
                    .get("content-length")
                    .map_or(0, |l| l.parse().unwrap());
                let mut body = raw.split_off(head + 4);
                while body.len() < length {
                    let n = stream.read(&mut part).await.unwrap();
                    body.extend_from_slice(&part[..n]);
                }
                let (status, tag, out) =
                    answer(&mut site.lock().unwrap(), &method, &path, &headers, body);
                let mut reply = format!(
                    "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Length: {}\r\n",
                    out.len()
                )
                .into_bytes();
                if let Some(tag) = tag {
                    reply.extend(format!("ETag: {tag}\r\n").bytes());
                }
                reply.extend(b"\r\n");
                reply.extend(out);
                let _ = stream.write_all(&reply).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    address
}
fn answer(
    site: &mut Dav,
    method: &str,
    path: &str,
    headers: &HashMap<String, String>,
    body: Vec<u8>,
) -> (u16, Option<String>, Vec<u8>) {
    site.seen.push(method.to_owned());
    // "io:chiave"
    if headers.get("authorization").map(String::as_str) != Some("Basic aW86Y2hpYXZl") {
        return (401, None, Vec::new());
    }
    let name = path
        .strip_prefix("/remote.php/dav/sumiya-sync/")
        .unwrap_or("?")
        .to_owned();
    let tag = |n: u64| (!site.no_tags).then(|| format!("\"{n}\""));
    match method {
        "MKCOL" => {
            let had = std::mem::replace(&mut site.made, true);
            (if had { 405 } else { 201 }, None, Vec::new())
        }
        "PROPFIND" => {
            assert_eq!(headers["depth"], "1");
            let mut out = String::from(
                "<D:multistatus xmlns:D=\"DAV:\"><D:response><D:href>/remote.php/dav/sumiya-sync/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response>",
            );
            for (name, (raw, n)) in &site.files {
                out.push_str(&format!("<D:response><D:href>/remote.php/dav/sumiya-sync/{name}</D:href><D:propstat><D:prop>{}<D:getcontentlength>{}</D:getcontentlength><D:resourcetype/></D:prop></D:propstat></D:response>",
                    tag(*n).map_or(String::new(), |t| format!("<D:getetag>{t}</D:getetag>")), raw.len()));
            }
            out.push_str("</D:multistatus>");
            (207, None, out.into_bytes())
        }
        "GET" => match site.files.get(&name) {
            Some((raw, n)) => (200, tag(*n), raw.clone()),
            None => (404, None, Vec::new()),
        },
        "PUT" => {
            let now = site.files.get(&name).map(|f| format!("\"{}\"", f.1));
            let clash = headers.get("if-none-match").is_some_and(|_| now.is_some())
                || headers
                    .get("if-match")
                    .is_some_and(|m| Some(m) != now.as_ref());
            if clash {
                site.refused += 1;
                return (412, None, Vec::new());
            }
            site.count += 1;
            let n = site.count;
            let tag = tag(n);
            let fail = name.ends_with(".head") && std::mem::take(&mut site.fail_after_head);
            site.files.insert(name, (body, n));
            (if fail { 500 } else { 201 }, tag, Vec::new())
        }
        "DELETE" => {
            if name.ends_with(".head") && std::mem::take(&mut site.replace_before_delete) {
                site.count += 1;
                site.files.get_mut(&name).unwrap().1 = site.count;
            }
            if let Some(expected) = headers.get("if-match")
                && site.files.get(&name).and_then(|f| tag(f.1)).as_ref() != Some(expected)
            {
                return (412, None, Vec::new());
            }
            let code = if site.files.remove(&name).is_some() {
                204
            } else {
                404
            };
            (code, None, Vec::new())
        }
        _ => (405, None, Vec::new()),
    }
}

#[test]
fn through_webdav() {
    let exec = exec();
    exec.block_on(async {
        for no_tags in [false, true] {
            let site = Arc::new(Mutex::new(Dav {
                no_tags,
                ..Dav::default()
            }));
            let address = dav(site.clone()).await;
            let (a, b) = (
                Computer::new(&exec, &address),
                Computer::new(&exec, &address),
            );
            let e = a.sync.run(&ctl()).await.unwrap_err();
            assert_eq!(
                (e.kind(), e.message_key()),
                (ErrorKind::Auth, "error-sync-login")
            );
            for c in [&a, &b] {
                c.sync
                    .set_login(Some(("io".into(), "chiave".into())))
                    .await
                    .unwrap();
            }
            sql(&a.db, "UPDATE manga SET favorite=1,added=5 WHERE id=1;");
            a.sync.run(&ctl()).await.unwrap();
            b.sync.run(&ctl()).await.unwrap();
            for n in 1..5 {
                sql(&b.db, &format!("UPDATE manga SET rating={n} WHERE id=1;"));
                b.sync.run(&ctl()).await.unwrap();
                a.sync.run(&ctl()).await.unwrap();
            }
            assert_eq!(state(&a.db), state(&b.db));
            assert_eq!(site.lock().unwrap().refused, 0);
            // Offline is said, not tried.
            a.settings.lock().unwrap().network.offline = true;
            let before = site.lock().unwrap().seen.len();
            assert_eq!(
                a.sync.run(&ctl()).await.unwrap_err().kind(),
                ErrorKind::Offline
            );
            assert_eq!(site.lock().unwrap().seen.len(), before);
            // The password is stored sealed and never shown.
            let raw: Vec<u8> =
                a.db.read(|c| {
                    Ok(c.query_row(
                        "SELECT value FROM secret WHERE name='sync/webdav'",
                        [],
                        |r| r.get(0),
                    )?)
                })
                .unwrap();
            assert!(!raw.windows(6).any(|w| w == b"chiave"));
        }
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn webdav_logins_are_bound_to_the_endpoint() {
    let exec = exec();
    exec.block_on(async {
        let first = dav(Arc::new(Mutex::new(Dav::default()))).await;
        let second = dav(Arc::new(Mutex::new(Dav::default()))).await;
        let a = Computer::new(&exec, &second);
        a.sync
            .set_login_for(&first, "io".into(), "chiave".into())
            .await
            .unwrap();
        a.settings.lock().unwrap().backup.sync_target = Some(format!("{first}/"));
        a.sync.run(&ctl()).await.unwrap();
        a.settings.lock().unwrap().backup.sync_target = Some(second);
        assert_eq!(
            a.sync.run(&ctl()).await.unwrap_err().kind(),
            ErrorKind::Auth
        );
    });
    exec.shutdown(Duration::from_secs(5));
}

#[test]
fn webdav_recovers_a_lost_reply_and_checks_before_retiring() {
    let exec = exec();
    exec.block_on(async {
        let site = Arc::new(Mutex::new(Dav {
            fail_after_head: true,
            ..Dav::default()
        }));
        let address = dav(site.clone()).await;
        let (a, b) = (
            Computer::new(&exec, &address),
            Computer::new(&exec, &address),
        );
        for c in [&a, &b] {
            c.sync
                .set_login(Some(("io".into(), "chiave".into())))
                .await
                .unwrap();
        }
        sql(&a.db, "UPDATE manga SET rating=35 WHERE id=1;");
        assert_eq!(
            a.sync.run(&ctl()).await.unwrap_err().kind(),
            ErrorKind::Network
        );
        let id = a.sync.status().await.unwrap().device;
        sql(&a.db, "UPDATE manga SET rating=25 WHERE id=2;");
        assert_eq!(a.sync.run(&ctl()).await.unwrap().sent, 1);
        assert_eq!(a.sync.status().await.unwrap().device, id);
        b.sync.run(&ctl()).await.unwrap();
        assert_eq!(state(&a.db), state(&b.db));
        site.lock().unwrap().replace_before_delete = true;
        assert_eq!(
            b.sync.forget(&id, &ctl()).await.unwrap_err().kind(),
            ErrorKind::Conflict
        );
        let c = Computer::new(&exec, &address);
        c.sync
            .set_login(Some(("io".into(), "chiave".into())))
            .await
            .unwrap();
        assert_eq!(c.sync.run(&ctl()).await.unwrap().pending, 0);
        assert_eq!(c.sync.status().await.unwrap().others.len(), 2);
        b.sync.forget(&id, &ctl()).await.unwrap();
        assert!(
            !site
                .lock()
                .unwrap()
                .files
                .contains_key(&format!("{id}.head"))
        );
    });
    exec.shutdown(Duration::from_secs(5));
}

/// How long a large library takes. Run by hand, in release.
#[test]
#[ignore = "measures a large library"]
fn a_large_library() {
    let exec = exec();
    let (_place, target, inside) = place();
    let (a, b) = (Computer::new(&exec, &target), Computer::new(&exec, &target));
    sql(
        &a.db,
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<2000)
            INSERT INTO manga(package,source,url,title,favorite,added) SELECT 'ext.a',5,'/t'||i,'Titolo '||i,1,i FROM n;
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50)
            INSERT INTO chapter(manga,url,title,position,number,progress,finished,visited)
            SELECT m.id,'c'||n.i,'Capitolo '||n.i,50-n.i,n.i,20,1,1000+n.i FROM manga m,n WHERE m.url LIKE '/t%';",
    );
    let time = |what: &str, c: &Computer| {
        let start = std::time::Instant::now();
        let r = exec.block_on(c.sync.run(&ctl())).unwrap();
        println!("{what}: {:?} {r:?}", start.elapsed());
    };
    time("first, 100000 chapters", &a);
    let size: u64 = names(&inside)
        .iter()
        .map(|n| inside.join(n).metadata().unwrap().len())
        .sum();
    println!("{} KiB", size / 1024);
    time("another computer", &b);
    sql(&a.db, "UPDATE chapter SET progress=3 WHERE id=500;");
    time("one change", &a);
    time("one change received", &b);
    exec.shutdown(Duration::from_secs(5));
}
