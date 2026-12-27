//! Shelves, scans and written books.
mod common;
use common::*;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};
use sumiya_core::{ContentKind, ErrorKind, Result};
use sumiya_database::Database;
use sumiya_reader::*;
use zip::CompressionMethod;

fn put(root: &Path, name: &str, data: &[u8]) -> PathBuf {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, data).unwrap();
    path
}
fn book(seed: u32, pages: u32) -> Vec<u8> {
    let files: Files = (1..=pages)
        .map(|n| (format!("{n}.png"), png(30, 40 + seed, n * 100 + seed)))
        .collect();
    zip(&files, CompressionMethod::Stored)
}
fn indexes(db: &Database) -> i64 {
    db.read(|c| Ok(c.query_row("SELECT count(*) FROM archive_index", [], |r| r.get(0))?))
        .unwrap()
}

#[test]
fn a_shelf_remembers() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
    let path = put(dir.path(), "libri/Uno 漫画.cbz", &book(1, 5));
    {
        let shelf = Shelf::new(Some(db.clone()), 2);
        let first = shelf.open(&path, &ctl()).unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &first,
            &shelf.open(&path, &ctl()).unwrap()
        ));
        assert_eq!(indexes(&db), 1);
        assert_eq!(first.dims(2), None);
        first.measure(&ctl()).unwrap();
        // Two more push it out, and what was learned is written down.
        for n in 2..4 {
            let other = put(dir.path(), &format!("libri/{n}.cbz"), &book(n, 2));
            shelf.open(&other, &ctl()).unwrap();
        }
        assert_eq!(shelf.opened().len(), 2);
    }
    let shelf = Shelf::new(Some(db.clone()), 4);
    let again = shelf.open(&path, &ctl()).unwrap();
    assert_eq!((again.dims(2), again.len()), (Some((30, 41)), 5));
    assert!(again.page(4, &ctl()).is_ok());
    #[cfg(windows)]
    {
        shelf.clear();
        let alias = path.with_file_name("uno 漫画.CBZ");
        let same = shelf.open(&alias, &ctl()).unwrap();
        assert_eq!(same.dims(2), Some((30, 41)));
    }

    // The open handle does not stop anybody from replacing the file.
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, book(9, 7)).unwrap();
    shelf.close(&path);
    assert_eq!(shelf.open(&path, &ctl()).unwrap().len(), 7);

    db.write(|tx| {
        tx.execute(
            "UPDATE archive_index SET version=0 WHERE path LIKE '%2.cbz'",
            [],
        )?;
        tx.execute(
            "UPDATE archive_index SET used=5 WHERE path LIKE '%3.cbz'",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    assert_eq!(shelf.prune(1).unwrap(), 2);
    assert_eq!(indexes(&db), 1);
    let e = shelf
        .open(&dir.path().join("libri/no.cbz"), &ctl())
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::NotFound);
}

#[cfg(not(windows))]
#[test]
fn case_twins_with_equal_stamps_keep_their_own_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
    let root = dir.path().join("books");
    let shelf = Shelf::new(Some(db.clone()), 2);
    let paths = [("Book.cbz", "a.png"), ("book.cbz", "b.png")];
    for (name, page) in paths {
        let data = zip(
            &vec![(page.into(), png(24, 32, 1))],
            CompressionMethod::Stored,
        );
        let path = put(&root, name, &data);
        std::fs::File::open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
    }
    let report = scan(
        &root,
        &KnownFiles::default(),
        Some(&shelf),
        &ctl(),
        &|_, _| {},
    )
    .unwrap();
    assert_eq!(report.series.len(), 2);
    assert_eq!(
        report.series[0].books[0].stamp,
        report.series[1].books[0].stamp
    );
    assert_eq!(indexes(&db), 2);
    for (name, page) in paths {
        let book = shelf.open(&root.join(name), &ctl()).unwrap();
        assert_eq!(book.pages()[0].name, page);
    }
    let known = remember(&report);
    std::fs::rename(root.join("Book.cbz"), root.join("BOOK.cbz")).unwrap();
    let moved = look(&root, &known);
    assert_eq!((moved.unchanged, moved.books().count()), (1, 1));
    assert_eq!(
        moved.books().next().unwrap().moved_from,
        Some(root.join("Book.cbz"))
    );
    assert!(moved.missing.is_empty());
}

#[test]
fn a_book_wanted_by_many_is_opened_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = put(dir.path(), "a.cbz", &book(1, 300));
    let shelf = Shelf::new(None, 3);
    let books: Vec<_> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..8)
            .map(|_| s.spawn(|| shelf.open(&path, &ctl()).unwrap()))
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert!(
        books
            .windows(2)
            .all(|w| std::sync::Arc::ptr_eq(&w[0], &w[1]))
    );
}

fn look(root: &Path, known: &KnownFiles) -> ScanReport {
    let steps = AtomicU32::new(0);
    let report = scan(root, known, None, &ctl(), &|done, total| {
        assert!(done <= total);
        steps.fetch_max(done, Ordering::Relaxed);
    })
    .unwrap();
    let count = report.books().count() as u32 + report.unchanged + report.failed.len() as u32;
    assert_eq!(steps.into_inner(), count);
    report
}
fn remember(report: &ScanReport) -> KnownFiles {
    report
        .books()
        .map(|b| {
            (
                b.path.clone(),
                KnownFile {
                    stamp: b.stamp,
                    fingerprint: b.fingerprint,
                },
            )
        })
        .collect()
}

static PAGE_LISTINGS: AtomicU32 = AtomicU32::new(0);

fn document_root(dir: &tempfile::TempDir) -> PathBuf {
    use std::{fs::File, io};
    use sumiya_files::{DOCUMENTS, Documents, Entry, Meta};

    struct Provider(PathBuf);
    impl Provider {
        fn real(&self, path: &Path) -> PathBuf {
            self.0.join(path.strip_prefix(DOCUMENTS).unwrap())
        }
    }
    impl Documents for Provider {
        fn meta(&self, path: &Path) -> io::Result<Meta> {
            let mut meta = sumiya_files::meta(&self.real(path))?;
            meta.size = 0;
            Ok(meta)
        }
        fn list(&self, path: &Path) -> io::Result<Vec<Entry>> {
            if path.ends_with("Unavailable") {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            if path.ends_with("Counted") || path.ends_with("Counted/Extra") {
                PAGE_LISTINGS.fetch_add(1, Ordering::Relaxed);
            }
            Ok(sumiya_files::list(&self.real(path))?
                .map(|mut entry| {
                    entry.meta.size = 0;
                    entry
                })
                .collect())
        }
        fn open(&self, path: &Path) -> io::Result<(File, Meta)> {
            Ok((File::open(self.real(path))?, self.meta(path)?))
        }
    }

    // Each temporary folder is a separate grant from the same provider.
    sumiya_files::provide(Box::new(Provider(std::env::temp_dir())));
    Path::new(DOCUMENTS)
        .join(dir.path().file_name().unwrap())
        .join("Books")
}

#[test]
fn a_document_with_neither_size_nor_date_cannot_reuse_an_old_page_table() {
    let dir = tempfile::tempdir().unwrap();
    let root = document_root(&dir);
    let replace = |pages| {
        let path = put(dir.path(), "Books/A.cbz", &book(pages, pages));
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
    };
    replace(3);
    let path = root.join("A.cbz");
    let known = remember(&look(&root, &KnownFiles::default()));
    let index = Book::open(&path).unwrap().index();
    assert_eq!(index.stamp, Stamp::default());
    replace(1);
    let again = Book::with_index(&path, index, &ctl()).unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again.head(0, &ctl()).unwrap().size(), (30, 41));
    assert_eq!(look(&root, &known).books().next().unwrap().pages, 1);
}

#[test]
fn documents_without_a_listed_size_are_read_once_and_recognised_on_the_next_scan() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "Books/A.cbz", &book(1, 3));
    let root = document_root(&dir);
    let first = look(&root, &KnownFiles::default());
    let found = first.books().next().unwrap();
    assert_eq!((found.stamp.size, found.pages), (0, 3));
    assert_eq!(look(&root, &remember(&first)).unchanged, 1);
    let opened = Book::open(&found.path).unwrap();
    let again = Book::with_index(&found.path, opened.index(), &ctl()).unwrap();
    assert_eq!(again.head(2, &ctl()).unwrap().size(), (30, 41));

    let gone = root.join("Gone");
    let e = scan(&gone, &KnownFiles::default(), None, &ctl(), &|_, _| {}).unwrap_err();
    assert_eq!(e.message_key(), "error-library-unreachable");
    for (_, value) in e.args() {
        assert_eq!(
            value,
            &Path::new("Books").join("Gone").display().to_string()
        );
    }
}

#[test]
fn scanning_lists_each_folder_of_pages_once_even_with_extras() {
    let dir = tempfile::tempdir().unwrap();
    let root = document_root(&dir);
    for n in 0..6 {
        put(
            dir.path(),
            &format!("Books/Counted/{n}.png"),
            &png(12, 16, n),
        );
    }
    put(dir.path(), "Books/Counted/Extra/7.png", &png(18, 19, 7));
    let first = look(&root, &KnownFiles::default());
    assert_eq!(first.books().next().unwrap().pages, 7);
    assert_eq!(PAGE_LISTINGS.swap(0, Ordering::Relaxed), 2);
    assert_eq!(look(&root, &remember(&first)).unchanged, 1);
    assert_eq!(PAGE_LISTINGS.swap(0, Ordering::Relaxed), 2);
    std::fs::rename(
        dir.path().join("Books/Counted/Extra"),
        dir.path().join("Books/Counted/Unavailable"),
    )
    .unwrap();
    let partial = look(&root, &remember(&first));
    assert!(partial.books().next().is_none() && partial.missing.is_empty());
    assert!(
        partial
            .unreadable
            .iter()
            .any(|(path, _)| path.ends_with("Counted"))
    );
}

#[test]
fn renames_are_matched_even_when_every_name_stays_occupied() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a = put(root, "A.cbz", &book(1, 2));
    let b = put(root, "B.cbz", &book(2, 3));
    let known = remember(&look(root, &KnownFiles::default()));
    let temp = root.join("temp");
    std::fs::rename(&a, &temp).unwrap();
    std::fs::rename(&b, &a).unwrap();
    std::fs::rename(&temp, &b).unwrap();
    let report = look(root, &known);
    assert!(report.missing.is_empty());
    assert_eq!(
        report
            .books()
            .map(|b| b.moved_from.as_deref())
            .collect::<Vec<_>>(),
        [Some(b.as_path()), Some(a.as_path())]
    );
}

#[test]
fn a_library_through_time() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, "Naruto (2002)/cover.jpg", &jpeg(20, 30, 1));
    put(root, "Naruto (2002)/Naruto v01.cbz", &book(1, 3));
    put(root, "Naruto (2002)/Naruto v10.cbz", &book(2, 3));
    put(root, "Naruto (2002)/Naruto v02.cbz", &book(3, 3));
    put(root, "Naruto (2002)/Volume 11/95 - Fine.cbz", &book(4, 3));
    put(root, "Akira 1.cbz", &book(5, 3));
    put(root, "Akira 2.cbz", &book(6, 3));
    put(root, "Da solo.cbz", &book(7, 3));
    put(root, "rotto.cbz", b"PK\x03\x04 niente");
    put(root, "note.txt", b"x");
    for n in 0..6 {
        put(
            root,
            &format!("Cartelle/Capitolo 3/{n}.png"),
            &png(20, 90, n),
        );
    }
    let tagged: Files = vec![
        ("1.png".into(), png(30, 40, 1)),
        ("ComicInfo.xml".into(), b"<ComicInfo><Series>Il Titolo Vero</Series><Number>3.5</Number><Title>Neve</Title>
            <Volume>2</Volume><LanguageISO>it</LanguageISO><Manga>YesAndRightToLeft</Manga></ComicInfo>".to_vec()),
    ];
    put(
        root,
        "xyz/file strano.cbz",
        &zip(&tagged, CompressionMethod::Deflated),
    );

    let first = look(root, &KnownFiles::default());
    let titles: Vec<(&str, usize)> = first
        .series
        .iter()
        .map(|s| (s.title.as_str(), s.books.len()))
        .collect();
    assert_eq!(
        titles,
        [
            ("Akira", 2),
            ("Cartelle", 1),
            ("Da solo", 1),
            ("Naruto", 4),
            ("Il Titolo Vero", 1)
        ]
    );
    let naruto = &first.series[3];
    assert_eq!(naruto.path, root.join("Naruto (2002)"));
    let places: Vec<_> = naruto
        .books
        .iter()
        .map(|b| (b.volume, b.number, b.title.as_str()))
        .collect();
    assert_eq!(
        places,
        [
            (Some(1.), None, "Naruto v01"),
            (Some(2.), None, "Naruto v02"),
            (Some(10.), None, "Naruto v10"),
            (Some(11.), Some(95.), "Fine"),
        ]
    );
    assert_eq!(naruto.books[3].year, Some(2002));
    let folder = &first.series[1].books[0];
    assert_eq!(
        (folder.format, folder.pages, folder.number),
        (BookFormat::Folder, 6, Some(3.))
    );
    assert_eq!(folder.kind, ContentKind::Manhwa);
    let tagged = &first.series[4].books[0];
    assert_eq!(
        (tagged.volume, tagged.number, tagged.title.as_str()),
        (Some(2.), Some(3.5), "Neve")
    );
    assert_eq!(
        (tagged.kind, tagged.language.as_deref()),
        (ContentKind::Manga, Some("it"))
    );
    assert_eq!(first.failed.len(), 1);
    assert_eq!(first.failed[0].0, root.join("rotto.cbz"));
    assert!(first.missing.is_empty() && first.unreadable.is_empty());

    // Nothing happened: nothing to say.
    let known = remember(&first);
    let quiet = look(root, &known);
    assert_eq!(
        (quiet.unchanged, quiet.books().count(), quiet.missing.len()),
        (9, 0, 0)
    );

    // One moved, one deleted, one changed, one new, one folder grown.
    std::fs::create_dir(root.join("Akira")).unwrap();
    std::fs::rename(root.join("Akira 1.cbz"), root.join("Akira/volume 1.cbz")).unwrap();
    // A copy of something still in its place did not move from there.
    std::fs::copy(
        root.join("Naruto (2002)/Naruto v01.cbz"),
        root.join("Copia 1.cbz"),
    )
    .unwrap();
    std::fs::remove_file(root.join("Da solo.cbz")).unwrap();
    std::fs::write(root.join("Akira 2.cbz"), book(60, 5)).unwrap();
    put(root, "Nuovo 1.cbz", &book(8, 3));
    put(root, "Cartelle/Capitolo 3/7.png", &png(20, 90, 7));
    let second = look(root, &known);
    assert_eq!(second.unchanged, 5);
    let mut changes: Vec<_> = second
        .books()
        .map(|b| {
            (
                b.path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
                b.pages,
                b.moved_from.clone(),
            )
        })
        .collect();
    changes.sort();
    assert_eq!(
        changes,
        [
            ("Akira 2.cbz".into(), 5, None),
            (
                "Akira/volume 1.cbz".into(),
                3,
                Some(root.join("Akira 1.cbz"))
            ),
            ("Cartelle/Capitolo 3".into(), 7, None),
            ("Copia 1.cbz".into(), 3, None),
            ("Nuovo 1.cbz".into(), 3, None),
        ]
    );
    assert_eq!(second.missing, [root.join("Da solo.cbz")]);

    // The whole root is gone: an error, not an empty library.
    let away = dir.path().with_extension("altrove");
    std::fs::rename(root, &away).unwrap();
    let e = scan(root, &known, None, &ctl(), &|_, _| {}).unwrap_err();
    assert_eq!(e.message_key(), "error-library-unreachable");
    std::fs::rename(&away, root).unwrap();
    let stop = ctl();
    stop.cancel.cancel();
    assert!(
        scan(root, &known, None, &stop, &|_, _| {})
            .unwrap_err()
            .is_cancelled()
    );
}

#[test]
fn links_between_folders_do_not_go_in_circles() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("radice");
    put(&root, "Serie/v1.cbz", &book(1, 2));
    let elsewhere = put(dir.path(), "altrove/v2.cbz", &book(2, 2));
    put(&root, ".store/Hidden/v3.cbz", &book(3, 2));
    #[cfg(unix)]
    let link = |from: &Path, to: &Path| std::os::unix::fs::symlink(to, from).unwrap();
    #[cfg(windows)]
    let link = |from: &Path, to: &Path| {
        // Junctions need no privilege, symbolic links do.
        let done = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([from, to].map(|p| p.to_string_lossy().replace('/', "\\")))
            .output()
            .unwrap();
        assert!(done.status.success());
    };
    link(&root.join("Serie/giro"), &root);
    link(&root.join("Link"), &root.join("Serie"));
    link(&root.join("Hidden"), &root.join(".store/Hidden"));
    link(&root.join("Altra"), elsewhere.parent().unwrap());
    let report = look(&root, &KnownFiles::default());
    let mut names: Vec<_> = report.books().map(|b| b.path.clone()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            root.join("Altra/v2.cbz"),
            root.join("Hidden/v3.cbz"),
            root.join("Serie/v1.cbz")
        ]
    );
    // Take the links away first, so that cleaning up does not follow them.
    let unlink = if cfg!(windows) {
        std::fs::remove_dir
    } else {
        std::fs::remove_file
    };
    unlink(root.join("Serie/giro")).unwrap();
    unlink(root.join("Link")).unwrap();
    unlink(root.join("Hidden")).unwrap();
    unlink(root.join("Altra")).unwrap();
}

#[test]
fn a_deleted_book_from_an_absorbed_document_grant_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let outer = dir.path().join("Outer");
    let inner = dir.path().join("Separate grant");
    let gone = put(&inner, "gone.cbz", &book(1, 2));
    let before = put(&inner, "present.cbz", &book(2, 3));
    let known = remember(&look(&inner, &KnownFiles::default()));
    std::fs::create_dir_all(outer.join("Inner")).unwrap();
    std::fs::remove_file(&gone).unwrap();
    std::fs::rename(&before, outer.join("Inner/present.cbz")).unwrap();
    let report = look(&outer, &known);
    assert_eq!(report.missing, [gone]);
    assert_eq!(
        report.books().next().unwrap().moved_from.as_ref(),
        Some(&before)
    );
}

#[test]
fn a_scan_fills_the_shelf() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
    let root = dir.path().join("libri");
    for n in 0..12 {
        put(&root, &format!("Serie {n}/v1.cbz"), &book(n, 2));
    }
    let shelf = Shelf::new(Some(db.clone()), 4);
    let report = scan(
        &root,
        &KnownFiles::default(),
        Some(&shelf),
        &ctl(),
        &|_, _| {},
    )
    .unwrap();
    assert_eq!((report.series.len(), indexes(&db)), (12, 12));
    assert!(shelf.opened().is_empty());
}

#[test]
fn written_books_read_back() -> Result<()> {
    let dir = tempfile::tempdir().unwrap();
    let pages = [jpeg(30, 40, 1), png(60, 40, 2), jpeg(31, 40, 3)];
    let info = ComicInfo {
        series: Some("Città".into()),
        manga: MangaFlag::YesAndRightToLeft,
        pages: vec![PageInfo {
            image: 1,
            double: true,
            kind: "Story".into(),
            ..PageInfo::default()
        }],
        ..ComicInfo::default()
    };
    let deep = (0..8).fold(dir.path().to_path_buf(), |p, i| {
        p.join(format!("una cartella dal nome abbastanza lungo {i}"))
    });
    std::fs::create_dir_all(&deep)?;
    let target = deep.join("Capitolo 1.cbz");
    assert!(target.as_os_str().len() > 260);
    let give = || pages.iter().map(|p| Ok(Bytes::from(p.clone())));
    let written = write_cbz(&target, give(), Some(&info), false, &ctl())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let ordinary = std::fs::File::create(deep.join("other"))?;
        assert_eq!(
            std::fs::metadata(&target)?.permissions().mode(),
            ordinary.metadata()?.permissions().mode()
        );
        std::fs::remove_file(deep.join("other"))?;
    }
    assert_eq!(
        (written.pages, written.bytes),
        (3, std::fs::metadata(&target)?.len())
    );

    let book = Book::open(&target)?;
    let names: Vec<_> = book.pages().iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["0001.jpg", "0002.png", "0003.jpg"]);
    for (i, page) in (0..).zip(&pages) {
        assert!(book.page(i, &ctl())? == *page);
    }
    let read = book.info().unwrap();
    assert_eq!(
        (read.series.as_deref(), read.page_count),
        (Some("Città"), Some(3))
    );
    assert_eq!(read.pages[1].size, Some((60, 40)));
    let shapes = book.shapes();
    assert!(shapes[1].double && !shapes[0].double);
    // Sizes written inside are trusted: the strip is laid out before any page is read.
    assert_eq!(book.dims(2), Some((31, 40)));

    let e = write_cbz(&target, give(), None, false, &ctl()).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Conflict, "error-file-exists")
    );
    write_cbz(&target, give().take(2), None, true, &ctl())?;
    assert_eq!(Book::open(&target)?.len(), 2);

    // A failure half way leaves nothing behind.
    let other = deep.join("Capitolo 2.cbz");
    let failing = give().chain([Ok(Bytes::from_static(b"<html>"))]);
    assert_eq!(
        write_cbz(&other, failing, None, false, &ctl())
            .unwrap_err()
            .message_key(),
        "error-page-format"
    );
    let stop = ctl();
    let stopping = give().inspect(|_| stop.cancel.cancel());
    assert!(
        write_cbz(&other, stopping, None, false, &stop)
            .unwrap_err()
            .is_cancelled()
    );
    assert!(write_cbz(&other, [], None, false, &ctl()).is_err());
    assert_eq!(std::fs::read_dir(&deep)?.count(), 1);
    Ok(())
}
