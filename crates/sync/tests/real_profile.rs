//! Copies of profiles somebody really used. Point `SUMIYA_PROFILES` at a folder of
//! copies, each with its `reader.sqlite`: they are upgraded in place.
use std::path::{Path, PathBuf};
use sumiya_core::{ChapterId, Ctl, Paths, Priority};
use sumiya_database::Database;
use sumiya_sync::{
    BackupOptions, Choice, RestoreFiles, create_backup, export_mihon, import_mihon, inspect_mihon,
    restore_backup, verify_backup,
};

const COUNTS: &str = "SELECT (SELECT count(*) FROM manga WHERE favorite)||' titles '||(SELECT count(*) FROM chapter WHERE finished OR progress>0)
    ||' read '||(SELECT coalesce(sum(progress),0) FROM chapter)||' pages '||(SELECT count(*) FROM membership)||' in categories '
    ||(SELECT count(*) FROM chapter WHERE bookmark)||' bookmarks '||(SELECT count(*) FROM session)||' sessions '||(SELECT count(*) FROM tracking)||' links'";
fn counts(db: &Database) -> String {
    db.read(|c| Ok(c.query_row(COUNTS, [], |r| r.get(0))?))
        .unwrap()
}

#[test]
#[ignore = "needs copies of real profiles"]
fn copies_of_real_profiles() {
    let folder = PathBuf::from(std::env::var("SUMIYA_PROFILES").unwrap());
    let ctl = Ctl::new(Priority::Background);
    let work = tempfile::tempdir().unwrap();
    let fresh = |name: &str| {
        let paths = Paths::single(work.path().join(name));
        (Database::open(&paths.database()).unwrap(), paths)
    };
    for (n, profile) in std::fs::read_dir(&folder).unwrap().flatten().enumerate() {
        let root = profile.path();
        if !root.join("reader.sqlite").is_file() {
            if root.extension().is_some_and(|e| e == "tachibk") {
                let (db, _) = fresh(&format!("mihon-{n}"));
                let seen = inspect_mihon(&db, &root, &ctl).unwrap();
                let report = import_mihon(&db, &root, &Choice::default(), &ctl).unwrap();
                println!("{}: {} titles, {report:?}", name(&root), seen.titles.len());
                assert_eq!(report.titles_added as usize, seen.titles.len());
            }
            continue;
        }
        let paths = Paths::single(&root);
        let db = Database::open(&paths.database()).unwrap();
        let chapters: Vec<ChapterId> = db
            .read(|c| {
                Ok(c.prepare("SELECT c.id FROM chapter c JOIN manga m ON m.id=c.manga WHERE offline AND m.source!=0")?
                    .query_map([], |r| Ok(ChapterId(r.get(0)?)))?
                    .collect::<Result<_, _>>()?)
            })
            .unwrap();
        println!(
            "{}: {} and {} saved chapters",
            name(&root),
            counts(&db),
            chapters.len()
        );
        let file = work.path().join(format!("{n}.sumiya"));
        let options = BackupOptions {
            covers: true,
            chapters,
            ..BackupOptions::default()
        };
        create_backup(&db, &paths, &file, &options, &ctl, None).unwrap();
        let made = verify_backup(&file, &ctl).unwrap();
        println!(
            "  backup of {} KiB, {} saved chapters",
            made.bytes / 1024,
            made.saved_chapters
        );
        let (other, there) = fresh(&format!("native-{n}"));
        let report = restore_backup(
            &other,
            &there,
            &file,
            &Choice::default(),
            RestoreFiles::default(),
            &ctl,
            None,
        )
        .unwrap();
        println!("  {report:?}");
        assert_eq!(counts(&other), counts(&db));
        assert_eq!(report.saved_chapters, made.saved_chapters);
        assert!(other.check().unwrap().ok);

        let file = work.path().join(format!("{n}.tachibk"));
        let made = export_mihon(&db, &file, &ctl).unwrap();
        let (third, _) = fresh(&format!("back-{n}"));
        let report = import_mihon(&third, &file, &Choice::default(), &ctl).unwrap();
        println!(
            "  Mihon: {} titles, {} chapters, {} skipped; {report:?}",
            made.titles, made.chapters, made.skipped
        );
        assert_eq!(report.titles_added, made.titles);
        assert_eq!(report.chapters, made.chapters);
    }
}
fn name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}
