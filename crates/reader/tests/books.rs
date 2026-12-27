//! Every kind of book, tidy, untidy and hostile.
mod common;
use common::*;
use rars::ArchiveVersion;
use std::path::PathBuf;
use sumiya_core::{ErrorKind, Result};
use sumiya_reader::*;
use tempfile::TempDir;
use zip::CompressionMethod;

struct Library {
    dir: TempDir,
}
impl Library {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn put(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, data).unwrap();
        path
    }
}

/// All the ways to pack some files, with the format each should be recognised as.
fn packed(files: &Files) -> Vec<(&'static str, BookFormat, Vec<u8>)> {
    use ArchiveVersion as V;
    vec![
        (
            "stored.cbz",
            BookFormat::Zip,
            zip(files, CompressionMethod::Stored),
        ),
        (
            "deflated.zip",
            BookFormat::Zip,
            zip(files, CompressionMethod::Deflated),
        ),
        ("xz.zip", BookFormat::Zip, zip(files, CompressionMethod::Xz)),
        ("plain.cbt", BookFormat::Tar, tar(files)),
        ("solid.cb7", BookFormat::SevenZip, seven(files, 100, None)),
        ("blocks.7z", BookFormat::SevenZip, seven(files, 4, None)),
        ("single.7z", BookFormat::SevenZip, seven(files, 1, None)),
        (
            "five-stored.cbr",
            BookFormat::Rar,
            rar(files, V::Rar50, false, true),
        ),
        (
            "five.cbr",
            BookFormat::Rar,
            rar(files, V::Rar50, false, false),
        ),
        (
            "five-solid.rar",
            BookFormat::Rar,
            rar(files, V::Rar50, true, false),
        ),
        (
            "four-stored.cbr",
            BookFormat::Rar,
            rar(files, V::Rar40, false, true),
        ),
        (
            "four.cbr",
            BookFormat::Rar,
            rar(files, V::Rar40, false, false),
        ),
        (
            "four-solid.cbr",
            BookFormat::Rar,
            rar(files, V::Rar40, true, false),
        ),
        (
            "two.cbr",
            BookFormat::Rar,
            rar(files, V::Rar20, true, false),
        ),
    ]
}

fn check(book: &Book, pages: &Files, what: &str) {
    let names: Vec<&str> = book.pages().iter().map(|p| p.name.as_str()).collect();
    let wanted: Vec<&str> = pages.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, wanted, "{what}");
    // Forwards, backwards, and jumping around.
    let count = pages.len() as u32;
    let order = (0..count)
        .chain((0..count).rev())
        .chain((0..count).map(|i| i * 7 % count));
    for page in order {
        let bytes = book
            .page(page, &ctl())
            .unwrap_or_else(|e| panic!("{what} {page}: {e:#}"));
        assert!(bytes == pages[page as usize].1, "{what}: page {page}");
    }
    let e = book.page(count, &ctl()).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::NotFound, "error-page-missing")
    );
}

#[test]
fn every_format_gives_the_same_book() {
    let library = Library::new();
    let pages = ten_pages();
    let files = untidy(&pages);
    for (what, format, data) in packed(&files) {
        let path = library.put(what, &data);
        let book = Book::open(&path).unwrap_or_else(|e| panic!("{what}: {e:#}"));
        assert_eq!(book.format(), format, "{what}");
        check(&book, &pages, what);
        assert_eq!(
            book.info().unwrap().series.as_deref(),
            Some("Prova"),
            "{what}"
        );
        assert_eq!(
            book.toc(),
            [
                TocEntry {
                    title: "Capitolo 2".into(),
                    page: 0
                },
                TocEntry {
                    title: "Capitolo 10".into(),
                    page: 5
                }
            ],
            "{what}"
        );
        assert_eq!(book.dims(9), Some((30, 30)), "{what}");

        // The index, saved and read back, opens the same book.
        let json = serde_json::to_string(&book.index()).unwrap();
        let index: BookIndex = serde_json::from_str(&json).unwrap();
        assert_eq!(index, book.index(), "{what}");
        let again = Book::with_index(&path, index, &ctl()).unwrap();
        assert_eq!(again.dims(9), Some((30, 30)), "{what}");
        check(&again, &pages, what);
    }
}

/// Pages at the top and a folder of extras, which is what a folder has to look like to
/// be a book.
fn loose_pages() -> Files {
    ten_pages()
        .into_iter()
        .map(|(name, data)| {
            let name = name
                .replace("Capitolo 2/", "")
                .replace("Capitolo 10/", "z extra/");
            (name, data)
        })
        .collect()
}

#[test]
fn a_folder_is_a_book_too() {
    let library = Library::new();
    let pages = loose_pages();
    let folder = library.dir.path().join("cartella");
    write_folder(&folder, &untidy(&pages));
    let book = Book::open(&folder).unwrap();
    assert_eq!(book.format(), BookFormat::Folder);
    check(&book, &pages, "folder");
    assert_eq!(book.info().unwrap().number.as_deref(), Some("7"));
    let again = Book::with_index(&folder, book.index(), &ctl()).unwrap();
    check(&again, &pages, "folder again");
}

#[test]
fn many_threads_read_one_book() {
    let library = Library::new();
    let pages = ten_pages();
    for (name, _, data) in packed(&pages) {
        let book = Book::open(&library.put(name, &data)).unwrap();
        std::thread::scope(|s| {
            for t in 0..8 {
                let (book, pages) = (&book, &pages);
                s.spawn(move || {
                    for i in 0..30 {
                        let page = (t * 3 + i * 7) % 10;
                        let bytes = book.page(page as u32, &ctl()).unwrap();
                        assert!(bytes == pages[page].1, "{name} {page}");
                    }
                });
            }
        });
    }
}

#[test]
fn heads_and_measures() {
    let library = Library::new();
    let pages = ten_pages();
    for (name, _, data) in packed(&pages) {
        let book = Book::open(&library.put(name, &data)).unwrap();
        assert_eq!(book.dims(3), None, "{name}");
        assert_eq!(book.head(3, &ctl()).unwrap().size(), (24, 30), "{name}");
        let known = book.measure(&ctl()).unwrap();
        if !book.is_solid() {
            assert_eq!(known, 10, "{name}");
        }
        let stop = ctl();
        stop.cancel.cancel();
        assert!(book.page(0, &stop).unwrap_err().is_cancelled());
    }
}

#[test]
fn single_pictures_and_wrong_names() {
    let library = Library::new();
    let pages = ten_pages();
    let alone = Book::open(&library.put("disegno.png", &pages[0].1)).unwrap();
    assert_eq!((alone.format(), alone.len()), (BookFormat::Image, 1));
    assert!(alone.page(0, &ctl()).unwrap() == pages[0].1);

    let rar = rar(&pages, ArchiveVersion::Rar50, false, true);
    assert_eq!(
        Book::open(&library.put("in realtà rar.cbz", &rar))
            .unwrap()
            .format(),
        BookFormat::Rar
    );
    let archive = zip(&pages, CompressionMethod::Stored);
    assert_eq!(
        Book::open(&library.put("in realtà zip.cbr", &archive))
            .unwrap()
            .format(),
        BookFormat::Zip
    );
    // Something in front of the archive, as in a self-extracting one.
    let mut shifted = vec![b'x'; 5000];
    shifted.extend(&archive);
    let book = Book::open(&library.put("spostato.cbz", &shifted)).unwrap();
    check(&book, &pages, "shifted");

    let e = Book::open(&library.put("lettera.docx", b"niente di che")).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Unsupported, "error-book-format")
    );
    let e = Book::open(&library.put("rotto.cbz", b"niente di che")).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Corrupt, "error-archive-damaged")
    );
    let e = Book::open(&library.dir.path().join("manca.cbz")).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::NotFound, "error-book-missing")
    );
    let text = zip(
        &vec![("leggimi.txt".to_owned(), vec![1; 9])],
        CompressionMethod::Stored,
    );
    let e = Book::open(&library.put("vuoto.cbz", &text)).unwrap_err();
    assert_eq!(e.message_key(), "error-book-empty");
}

#[test]
fn rar_from_another_tool() {
    let raw = include_bytes!("fixtures/rar3.cbr");
    assert_eq!(
        sumiya_core::digest(raw),
        "6598d1c5f7accfeefbda2bf03f934181486a42ea06a4d322d6016410d1a89cc1"
    );
    let library = Library::new();
    let book = Book::open(&library.put("vecchio.cbr", raw)).unwrap();
    assert_eq!(book.len(), 2);
    for page in 0..2 {
        let bytes = book.page(page, &ctl()).unwrap();
        decode(&bytes, &DecodeOptions::default()).unwrap();
    }
}

#[test]
fn rar_in_volumes() {
    let library = Library::new();
    let pages: Files = (1..=6)
        .map(|n| (format!("p{n}.png"), png(90, 90, n)))
        .collect();
    for solid in [false, true] {
        let volumes = rar_builder(&pages, ArchiveVersion::Rar50)
            .solid(solid)
            .store(!solid)
            .volume_size(Some(9000))
            .build_volumes(None)
            .unwrap();
        assert!(volumes.len() > 2);
        let mut paths = Vec::new();
        for (i, data) in volumes.iter().enumerate() {
            paths.push(library.put(&format!("{solid}/libro.part{}.rar", i + 1), data));
        }
        let book = Book::open(&paths[0]).unwrap();
        check(&book, &pages, "volumes");
        let index = book.index();
        drop(book);
        // The name on a stream is not permission to read the neighbouring files.
        let e = Book::from_stream(
            paths[0].to_str().unwrap(),
            volumes[0].len() as u64,
            Slow(volumes[0].clone()),
            &ctl(),
        )
        .unwrap_err();
        assert_eq!(
            (e.message_key(), &e.args()[0].1[..]),
            ("error-archive-volume", "2")
        );
        let e = Book::open(&paths[1]).unwrap_err();
        assert_eq!(e.message_key(), "error-archive-volume", "{e:#}");
        std::fs::remove_file(&paths[1]).unwrap();
        let e = Book::with_index(&paths[0], index, &ctl()).unwrap_err();
        assert_eq!(e.message_key(), "error-archive-volume");
        let e = Book::open(&paths[0]).unwrap_err();
        assert_eq!(
            (e.message_key(), &e.args()[0].1[..]),
            ("error-archive-volume", "2")
        );
    }
}

#[test]
fn solid_volumes_publish_verified_pages_before_a_damaged_tail() {
    let library = Library::new();
    let pages: Files = (1..=6)
        .map(|n| (format!("p{n}.png"), png(90, 90, n)))
        .collect();
    let mut builder = rars::Builder::new(ArchiveVersion::Rar50)
        .solid(true)
        .store(false)
        .volume_size(Some(9000));
    builder
        .add_directory(b"extra".to_vec(), None, None)
        .unwrap();
    for (name, data) in &pages {
        builder
            .add_bytes(name.as_bytes().to_vec(), data.clone(), None, None)
            .unwrap();
    }
    let mut volumes = builder.build_volumes(None).unwrap();
    assert!(volumes.len() > 2);

    // Flip a packed byte, not a header: listing still succeeds, verification
    // of the last file must fail without hiding the five good pages.
    let (volume, range) = volumes
        .iter()
        .enumerate()
        .filter_map(|(i, data)| {
            let archive =
                rars::ArchiveReader::read_reader(std::io::Cursor::new(data.clone())).unwrap();
            archive
                .member_refs()
                .find(|m| m.name_bytes() == b"p6.png")
                .map(|m| (i, m.packed_range()))
        })
        .max_by_key(|(_, r)| r.end - r.start)
        .unwrap();
    volumes[volume][range.start.midpoint(range.end) as usize] ^= 0x80;
    for (i, data) in volumes.iter().enumerate() {
        library.put(&format!("libro.part{}.rar", i + 1), data);
    }
    let book = Book::open(&library.dir.path().join("libro.part1.rar")).unwrap();
    assert!(book.is_solid());
    for (i, (_, data)) in pages[..5].iter().enumerate() {
        assert_eq!(book.pages()[i].size, data.len() as u64);
        assert_eq!(book.page(i as u32, &ctl()).unwrap().as_ref(), data);
    }
    assert!(book.page(5, &ctl()).is_err());
    assert_eq!(book.page(0, &ctl()).unwrap(), pages[0].1);
}

#[test]
fn encrypted_archives_say_so() {
    let library = Library::new();
    let pages = ten_pages();
    let locked_zip = {
        use std::io::Write;
        use zip::unstable::write::FileOptionsExt;
        let options =
            zip::write::SimpleFileOptions::default().with_deprecated_encryption(b"segreto");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer.start_file("p1.png", options.unwrap()).unwrap();
        writer.write_all(&pages[0].1).unwrap();
        writer.finish().unwrap().into_inner()
    };
    let locked_rar = |version, headers| {
        rar_builder(&pages, version)
            .password(Some(b"segreto".to_vec()))
            .header_encryption(headers)
            .to_bytes()
            .unwrap()
    };
    for (name, data) in [
        ("a.cbz", locked_zip),
        ("b.cb7", seven(&pages, 3, Some("segreto"))),
        ("c.cb7", seven(&pages, 3, Some("header"))),
        ("d.cbr", locked_rar(ArchiveVersion::Rar50, false)),
        ("e.cbr", locked_rar(ArchiveVersion::Rar50, true)),
        ("f.cbr", locked_rar(ArchiveVersion::Rar40, false)),
        ("g.cbr", locked_rar(ArchiveVersion::Rar40, true)),
    ] {
        let e = Book::open(&library.put(name, &data)).unwrap_err();
        assert_eq!(
            (e.kind(), e.message_key()),
            (ErrorKind::Unsupported, "error-archive-encrypted"),
            "{name}: {e:#}"
        );
    }
}

#[test]
fn hostile_archives() {
    let library = Library::new();
    // Names that would escape are only names: nothing is written under them.
    let small = png(8, 8, 1);
    let names = [
        "../../fuori.png",
        "C:\\Windows\\x.png",
        "/etc/y.png",
        "CON.png",
        "a/../b.png",
    ];
    let files: Files = names
        .iter()
        .map(|n| ((*n).to_owned(), small.clone()))
        .collect();
    let book =
        Book::open(&library.put("evasione.cbz", &zip(&files, CompressionMethod::Stored))).unwrap();
    assert_eq!(book.len(), 5);
    for page in 0..5 {
        assert!(book.page(page, &ctl()).unwrap() == small);
    }
    assert!(
        !library
            .dir
            .path()
            .parent()
            .unwrap()
            .join("fuori.png")
            .exists()
    );

    // A page of 60 MiB that shrinks to nothing: listed, never produced.
    let bomb: Files = vec![
        ("1.png".into(), small.clone()),
        ("2.png".into(), vec![0; 60 << 20]),
    ];
    let book =
        Book::open(&library.put("bomba.cbz", &zip(&bomb, CompressionMethod::Deflated))).unwrap();
    let e = book.page(1, &ctl()).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Invalid, "error-page-too-large")
    );
    assert!(book.page(0, &ctl()).is_ok());

    // The directory lies about the size of the page.
    let honest = zip(
        &vec![("1.png".into(), vec![7; 100_000])],
        CompressionMethod::Deflated,
    );
    for lie in [10u32, 200_000] {
        let mut lying = honest.clone();
        let entry = lying.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        lying[entry + 24..entry + 28].copy_from_slice(&lie.to_le_bytes());
        let book = Book::open(&library.put(&format!("bugia{lie}.cbz"), &lying)).unwrap();
        let e = book.page(0, &ctl()).unwrap_err();
        assert_eq!(e.message_key(), "error-archive-damaged");
    }

    // Two entries with one name are two pages in a TAR; in a ZIP the last one counts.
    let twice: Files = vec![
        ("p.png".into(), small.clone()),
        ("p.png".into(), png(9, 9, 2)),
    ];
    let book = Book::open(&library.put("doppio.cbt", &tar(&twice))).unwrap();
    assert_eq!(book.len(), 2);
    assert_ne!(book.page(0, &ctl()).unwrap(), book.page(1, &ctl()).unwrap());
}

#[test]
fn zip_stored_and_secondary_codecs_require_exact_sizes() {
    let page = png(12, 16, 1);
    let files = vec![("p.png".into(), page)];
    let size = files[0].1.len() as u32;
    for method in [CompressionMethod::Stored, CompressionMethod::Xz] {
        let mut data = zip(&files, method);
        let at = data.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        for lie in [size - 1, size + 1] {
            data[at + 24..at + 28].copy_from_slice(&lie.to_le_bytes());
            let book =
                Book::from_stream("p.cbz", data.len() as u64, Slow(data.clone()), &ctl()).unwrap();
            let e = book.page(0, &ctl()).unwrap_err();
            assert_eq!(
                e.message_key(),
                "error-archive-damaged",
                "{method:?}: {e:#}"
            );
        }
    }
}

#[test]
fn zip_duplicates_keep_the_last_contents_after_reopening() {
    let library = Library::new();
    let files = vec![
        ("a.png".into(), png(1, 1, 1)),
        ("b.png".into(), png(2, 2, 2)),
        ("c.png".into(), png(3, 3, 3)),
    ];
    let mut data = zip(&files, CompressionMethod::Xz);
    // Give b the name of a in both headers.
    for magic in [b"PK\x03\x04", b"PK\x01\x02"] {
        let at = data
            .windows(4)
            .enumerate()
            .filter(|(_, w)| *w == magic)
            .nth(1)
            .unwrap()
            .0;
        let name = at + if magic == b"PK\x03\x04" { 30 } else { 46 };
        data[name] = b'a';
    }
    let path = library.put("doppio.cbz", &data);
    let book = Book::open(&path).unwrap();
    assert_eq!(book.len(), 2);
    for book in [Book::with_index(&path, book.index(), &ctl()).unwrap(), book] {
        assert_eq!(book.page(0, &ctl()).unwrap(), files[1].1);
        assert_eq!(book.page(1, &ctl()).unwrap(), files[2].1);
    }
}

#[test]
fn absurd_numbers_of_entries() {
    let library = Library::new();
    // Written by hand: a real writer takes longer than the test should.
    let count = MAX_ENTRIES + 1;
    let mut raw = Vec::new();
    for i in 0..count {
        let name = format!("{i:07}.png");
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..107].copy_from_slice(b"0000644");
        header[124..135].copy_from_slice(b"00000000000");
        header[136..147].copy_from_slice(b"00000000000");
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[148..156].copy_from_slice(b"        ");
        let sum: u32 = header.iter().map(|b| u32::from(*b)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        raw.extend(header);
    }
    raw.extend([0; 1024]);
    let e = Book::open(&library.put("troppi.cbt", &raw)).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Invalid, "error-book-too-many")
    );
}

#[test]
fn long_unicode_paths() {
    let library = Library::new();
    let deep = (0..12).fold(PathBuf::from("Raccolta"), |p, i| {
        p.join(format!("Città 漫画 第{i}巻 una cartella dal nome lungo"))
    });
    let pages = ten_pages();
    let name = deep.join("libro 第1巻.cbz");
    let path = library.put(
        &name.to_string_lossy(),
        &zip(&pages, CompressionMethod::Stored),
    );
    assert!(path.as_os_str().len() > 400);
    check(&Book::open(&path).unwrap(), &pages, "long");
    let folder = path.with_extension("");
    let pages = loose_pages();
    write_folder(&folder, &pages);
    check(&Book::open(&folder).unwrap(), &pages, "long folder");
}

#[test]
fn classification() {
    let library = Library::new();
    let page = png(8, 8, 0);
    let root = library.dir.path();
    for name in [
        "Serie/cover.jpg",
        "Serie/v01.cbz",
        "Serie/v02.cbz",
        "Serie/note.txt",
        "Tomi/Volume 2/1.png",
        "Tomi/Volume 10/1.png",
        "Tomi/promo.png",
        "Vuota/leggimi.txt",
        "Vuota/.nascosto/1.png",
        "Copertina/cover.png",
    ] {
        library.put(name, &page);
    }
    for n in 0..8 {
        library.put(&format!("Capitolo/{n}.png"), &page);
        library.put(&format!("Capitolo/extra/{n}.png"), &page);
    }
    let of = |name: &str| classify(&root.join(name)).unwrap();
    let series = |names: &[&str]| Classified::Series(names.iter().map(|n| root.join(n)).collect());
    assert_eq!(of("Serie"), series(&["Serie/v01.cbz", "Serie/v02.cbz"]));
    assert_eq!(of("Tomi"), series(&["Tomi/Volume 2", "Tomi/Volume 10"]));
    assert_eq!(of("Capitolo"), Classified::Book);
    assert_eq!(of("Copertina"), Classified::Book);
    assert_eq!(of("Vuota"), Classified::Nothing);
    assert_eq!(of("Serie/v01.cbz"), Classified::Book);
    assert_eq!(of("Serie/note.txt"), Classified::Nothing);
    assert_eq!(Book::open(&root.join("Capitolo")).unwrap().len(), 16);
    let e = Book::open(&root.join("Serie")).unwrap_err();
    assert_eq!(e.message_key(), "error-book-series");
    let e = Book::open(&root.join("Vuota")).unwrap_err();
    assert_eq!(e.message_key(), "error-book-empty");
}

#[test]
fn renaming_a_page_invalidates_the_saved_folder_index() -> Result<()> {
    let library = Library::new();
    let page = png(30, 40, 1);
    let path = library.put("Book/1.png", &page);
    let folder = path.parent().unwrap();
    let index = Book::open(folder)?.index();
    std::fs::rename(&path, folder.join("2.png"))?;
    let reopened = Book::with_index(folder, index, &ctl())?;
    assert_eq!(reopened.pages()[0].name, "2.png");
    assert_eq!(reopened.page(0, &ctl())?.as_ref(), page);
    Ok(())
}

#[cfg(unix)]
#[test]
fn pages_with_the_same_lossy_name_keep_their_own_bytes() -> Result<()> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let library = Library::new();
    let folder = library.dir.path();
    let a = png(12, 20, 1);
    let b = png(13, 30, 2);
    std::fs::write(folder.join(OsStr::from_bytes(b"\x83e.png")), &a)?;
    std::fs::write(folder.join(OsStr::from_bytes(b"\x84e.png")), &b)?;
    let book = Book::open(folder)?;
    for book in [Book::with_index(folder, book.index(), &ctl())?, book] {
        assert_eq!(book.page(0, &ctl())?, a);
        assert_eq!(book.page(1, &ctl())?, b);
    }
    Ok(())
}

#[test]
fn reading_a_page_corrects_dimensions_claimed_by_comic_info() -> Result<()> {
    let library = Library::new();
    let page = png(12, 20, 1);
    let info = format!(
        r#"<ComicInfo><Pages><Page Image="0" ImageSize="{}" ImageWidth="20" ImageHeight="12"/></Pages></ComicInfo>"#,
        page.len()
    );
    let data = zip(
        &vec![
            ("1.png".into(), page),
            ("ComicInfo.xml".into(), info.into_bytes()),
        ],
        CompressionMethod::Stored,
    );
    let book = Book::open(&library.put("wrong.cbz", &data))?;
    assert_eq!(book.dims(0), Some((20, 12)));
    book.page(0, &ctl())?;
    assert_eq!(book.index().pages[0].dims, Some((12, 20)));
    Ok(())
}

#[test]
fn a_changed_book_is_analysed_again() -> Result<()> {
    let library = Library::new();
    let pages = ten_pages();
    let path = library.put("libro.cbz", &zip(&pages, CompressionMethod::Stored));
    let book = Book::open(&path)?;
    let index = book.index();
    let fewer: Files = pages[..4].to_vec();
    std::fs::write(&path, zip(&fewer, CompressionMethod::Deflated))?;
    let book = Book::with_index(&path, index.clone(), &ctl())?;
    check(&book, &fewer, "changed");

    let folder = library.dir.path().join("cartella");
    write_folder(&folder, &loose_pages());
    let index = Book::open(&folder)?.index();
    write_folder(&folder, &vec![("tavola0.png".into(), pages[0].1.clone())]);
    assert_eq!(Book::with_index(&folder, index, &ctl())?.len(), 11);
    Ok(())
}

fn epub(files: &[(&str, &str)], pictures: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let container = r#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
        <rootfiles><rootfile full-path="OEBPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let mut all: Files = vec![
        ("mimetype".into(), b"application/epub+zip".to_vec()),
        (
            "META-INF/container.xml".into(),
            container.as_bytes().to_vec(),
        ),
    ];
    all.extend(
        files
            .iter()
            .map(|(n, t)| ((*n).to_owned(), t.as_bytes().to_vec())),
    );
    all.extend(pictures.iter().map(|(n, d)| ((*n).to_owned(), d.clone())));
    zip(&all, CompressionMethod::Deflated)
}

#[test]
fn nested_epub_links_and_subjects_do_not_multiply_long_text() {
    let library = Library::new();
    let nested = |open: &str, close: &str| {
        format!(
            "{}{}{}",
            open.repeat(100),
            "字".repeat(20_000),
            close.repeat(100)
        )
    };
    let opf = format!(
        r#"<package><metadata>{}</metadata>
        <manifest><item id="nav" href="nav.xhtml" properties="nav"/>
        <item id="p" href="page.png"/></manifest><spine><itemref idref="p"/></spine></package>"#,
        nested("<subject>", "</subject>")
    );
    let nav = format!(
        r#"<nav type="toc">{}</nav>"#,
        nested(r#"<a href="page.png">"#, "</a>")
    );
    let bytes = epub(
        &[("OEBPS/book.opf", &opf), ("OEBPS/nav.xhtml", &nav)],
        &[("OEBPS/page.png", png(11, 20, 1))],
    );
    let book = Book::open(&library.put("nested.epub", &bytes)).unwrap();
    assert_eq!(book.toc().len(), 100);
    assert_eq!(book.info().unwrap().genres.len(), 100);
    assert!(serde_json::to_string(&book.index()).unwrap().len() < 400_000);
}

#[test]
fn epub_creator_roles_follow_their_ids_instead_of_document_order() {
    let library = Library::new();
    let creators: String = (0..1000)
        .map(|i| format!(r#"<creator id="a{i}">{i}</creator>"#))
        .collect();
    let opf = format!(
        r##"<package><metadata>{creators}
        <meta property="role" refines="#a999">art</meta><meta property="role" refines="#a999">aut</meta>
        <meta property="role" refines="#a0">ill</meta></metadata>
        <manifest><item id="p" href="page.png"/></manifest><spine><itemref idref="p"/></spine></package>"##
    );
    let bytes = epub(
        &[("OEBPS/book.opf", &opf)],
        &[("OEBPS/page.png", png(11, 20, 1))],
    );
    let book = Book::open(&library.put("roles.epub", &bytes)).unwrap();
    let info = book.info().unwrap();
    assert_eq!(info.penciller.as_deref(), Some("0, 999"));
    assert_eq!(info.writer.as_ref().unwrap().split(", ").count(), 998);
}

#[test]
fn epub_of_pictures() {
    let library = Library::new();
    let opf = r##"<package xmlns="http://www.idpf.org/2007/opf" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">
      <metadata><dc:title>Il  volume</dc:title><dc:creator id="a">Ada</dc:creator><dc:creator opf:role="ill">Bruno</dc:creator>
        <meta property="role" refines="#a">aut</meta><dc:language>it</dc:language><dc:date>2019-04-02</dc:date>
        <meta name="calibre:series" content="La serie"/><meta name="calibre:series_index" content="4"/></metadata>
      <manifest><item id="nav" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/>
        <item id="p1" href="text/p1.xhtml"/><item id="p2" href="text/p2.xhtml"/><item id="p3" href="text/p3.xhtml"/>
        <item id="img" href="img/due%20tre.png" properties="cover-image"/><item id="gone" href="text/no.xhtml"/></manifest>
      <spine page-progression-direction="rtl"><itemref idref="p2"/><itemref idref="p1"/><itemref idref="gone"/><itemref idref="p3"/></spine></package>"##;
    let nav = r##"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body>
      <nav epub:type="landmarks"><ol><li><a href="text/p1.xhtml">X</a></li></ol></nav>
      <nav epub:type="toc"><ol><li><a href="text/p2.xhtml">Uno</a></li><li><a href="text/p3.xhtml#z"><span>Due</span> bis</a></li>
        <li><a href="https://example.org/">Fuori</a></li></ol></nav></body></html>"##;
    let book = epub(
        &[
            ("OEBPS/book.opf", opf),
            ("OEBPS/nav.xhtml", nav),
            (
                "OEBPS/text/p1.xhtml",
                r#"<!DOCTYPE html><html><body>&nbsp;<img src="../img/uno.png"/> A & B</body></html>"#,
            ),
            (
                "OEBPS/text/p2.xhtml",
                r#"<html xmlns:xlink="http://www.w3.org/1999/xlink"><svg><image xlink:href="../img/due%20tre.png"/></svg></html>"#,
            ),
            (
                "OEBPS/text/p3.xhtml",
                r#"<html><img src="../img/uno.png"/><p id="z"/><img src="../IMG/quattro.png"/><img src="../../../../fuori.png"/></html>"#,
            ),
        ],
        &[
            ("OEBPS/img/uno.png", png(11, 20, 1)),
            ("OEBPS/img/due tre.png", png(12, 20, 2)),
            ("OEBPS/img/quattro.png", png(14, 20, 4)),
        ],
    );
    let book = Book::open(&library.put("libro.epub", &book)).unwrap();
    assert_eq!(book.format(), BookFormat::Epub);
    let widths: Vec<u32> = (0..book.len())
        .map(|p| book.head(p, &ctl()).unwrap().width)
        .collect();
    assert_eq!(widths, [12, 11, 14]);
    assert_eq!(book.cover_page(), 0);
    let toc: Vec<_> = book
        .toc()
        .iter()
        .map(|t| (t.title.as_str(), t.page))
        .collect();
    assert_eq!(toc, [("Uno", 0), ("Due bis", 2)]);
    let info = book.info().unwrap();
    assert_eq!(info.title.as_deref(), Some("Il volume"));
    assert_eq!(
        (info.writer.as_deref(), info.penciller.as_deref()),
        (Some("Ada"), Some("Bruno"))
    );
    assert_eq!(
        (info.series.as_deref(), info.number.as_deref()),
        (Some("La serie"), Some("4"))
    );
    assert_eq!(
        (info.year, info.month, info.right_to_left()),
        (Some(2019), Some(4), Some(true))
    );
}

#[test]
fn epub_direct_picture_spine_obeys_the_page_limit() {
    let package = format!(
        r#"<package><manifest><item id="p" href="p.png"/></manifest><spine>{}</spine></package>"#,
        r#"<itemref idref="p"/>"#.repeat(MAX_PAGES + 1)
    );
    let data = epub(
        &[("OEBPS/book.opf", &package)],
        &[("OEBPS/p.png", png(8, 8, 1))],
    );
    let e = Book::from_stream("many.epub", data.len() as u64, Slow(data), &ctl()).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Invalid, "error-book-too-many")
    );
}

#[test]
fn epub_with_ncx_and_epub_of_text() {
    let library = Library::new();
    let opf = r#"<package><metadata><title>T</title><meta name="cover" content="c"/></metadata><manifest>
      <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/><item id="a" href="a.html"/>
      <item id="c" href="c.jpg"/></manifest><spine toc="ncx"><itemref idref="a"/><itemref idref="c"/></spine></package>"#;
    let ncx = r#"<ncx><navMap><navPoint><navLabel><text>Inizio</text></navLabel><content src="a.html"/>
      <navPoint><navLabel><text>Fine</text></navLabel><content src="c.jpg"/></navPoint></navPoint></navMap></ncx>"#;
    let page = r#"<html><img src="1.png"/></html>"#;
    let files = [
        ("OEBPS/book.opf", opf),
        ("OEBPS/toc.ncx", ncx),
        ("OEBPS/a.html", page),
    ];
    let pictures = [
        ("OEBPS/1.png", png(9, 9, 1)),
        ("OEBPS/c.jpg", jpeg(16, 16, 1)),
    ];
    let book = Book::open(&library.put("a.epub", &epub(&files, &pictures))).unwrap();
    assert_eq!((book.len(), book.cover_page()), (2, 1));
    let toc: Vec<_> = book
        .toc()
        .iter()
        .map(|t| (t.title.as_str(), t.page))
        .collect();
    assert_eq!(toc, [("Inizio", 0), ("Fine", 1)]);

    let novel = format!(
        "<html><img src=\"1.png\"/><p>{}</p></html>",
        "parola ".repeat(3000)
    );
    let files = [
        ("OEBPS/book.opf", opf),
        ("OEBPS/toc.ncx", ncx),
        ("OEBPS/a.html", novel.as_str()),
    ];
    let e = Book::open(&library.put("b.epub", &epub(&files, &pictures))).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Unsupported, "error-epub-text")
    );
}

/// An archive behind something that is not a file, as the shell of the system gives them.
struct Slow(Vec<u8>);
impl ReadAt for Slow {
    fn read_at(&self, at: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        let rest = self.0.get(at as usize..).unwrap_or_default();
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }
}

/// The local header is beyond 4 GiB; the gap is never allocated or written.
struct Zip64(Vec<u8>);
impl Zip64 {
    const OFFSET: u64 = (1 << 32) + 1234;

    fn open(page: &[u8], copies: usize) -> Result<Book> {
        let data = zip(
            &vec![("p.png".into(), page.to_vec())],
            CompressionMethod::Stored,
        );
        let start = data.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        let mut directory = data[start..data.len() - 22].to_vec();
        // ZIP64 extra field carrying just the offset of the local header.
        directory[42..46].fill(0xff);
        let extra = u16::from_le_bytes([directory[30], directory[31]]);
        directory[30..32].copy_from_slice(&(extra + 12).to_le_bytes());
        directory.extend([1, 0, 8, 0]);
        directory.extend(Self::OFFSET.to_le_bytes());

        let mut raw = data[..start].to_vec();
        for _ in 0..copies {
            raw.extend(&directory);
        }
        let end = Self::OFFSET + raw.len() as u64;
        let at = Self::OFFSET + start as u64;
        raw.extend(b"PK\x06\x06");
        raw.extend(44u64.to_le_bytes());
        raw.extend([45, 0, 45, 0]);
        raw.extend([0; 8]);
        for field in [copies as u64, copies as u64, end - at, at] {
            raw.extend(field.to_le_bytes());
        }
        raw.extend(b"PK\x06\x07");
        raw.extend([0; 4]);
        raw.extend(end.to_le_bytes());
        raw.extend(1u32.to_le_bytes());
        raw.extend(b"PK\x05\x06");
        raw.extend([0; 4]);
        raw.extend([0xff; 12]);
        raw.extend([0; 2]);
        Book::from_stream(
            "large.cbz",
            Self::OFFSET + raw.len() as u64,
            Self(raw),
            &ctl(),
        )
    }
}
impl ReadAt for Zip64 {
    fn read_at(&self, at: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        let gap = buf.len().min(Self::OFFSET.saturating_sub(at) as usize);
        buf[..gap].fill(0);
        let tail = self
            .0
            .get(at.saturating_sub(Self::OFFSET) as usize..)
            .unwrap_or_default();
        let n = tail.len().min(buf.len() - gap);
        buf[gap..gap + n].copy_from_slice(&tail[..n]);
        Ok(gap + n)
    }
}

#[test]
fn zip64_offsets_and_raw_entry_count() {
    let page = png(8, 8, 1);
    let book = Zip64::open(&page, 1).unwrap();
    assert_eq!(book.page(0, &ctl()).unwrap(), page);
    // Repeated records still cost work and count against the archive limit.
    let e = Zip64::open(&page, MAX_ENTRIES + 1).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Invalid, "error-book-too-many")
    );
}

#[test]
fn streamed_cbz_names_stay_in_order_past_four_digits() {
    let library = Library::new();
    let path = library.dir.path().join("stream.cbz");
    let page = Bytes::from(png(1, 1, 0));
    let mut left = 10_000u32;
    let feed = std::iter::from_fn(|| {
        left = left.checked_sub(1)?;
        Some(Ok(page.clone()))
    });
    let written = write_cbz(&path, feed, None, false, &ctl()).unwrap();
    assert_eq!(written.pages, 10_000);
    let book = Book::open(&path).unwrap();
    assert!(
        book.pages()
            .windows(2)
            .all(|pair| pair[0].name < pair[1].name)
    );
    assert_eq!(book.page(9_999, &ctl()).unwrap(), page);
}

#[test]
fn books_from_a_stream() {
    let pages = ten_pages();
    for (name, format, data) in packed(&untidy(&pages)) {
        let size = data.len() as u64;
        let book = Book::from_stream(name, size, Slow(data), &ctl()).unwrap();
        assert_eq!(book.format(), format);
        check(&book, &pages, name);
    }
}

#[test]
fn unknown_compression_and_replaced_files() {
    let library = Library::new();
    let pages = ten_pages();
    let mut odd = zip(&pages, CompressionMethod::Stored);
    let mut at = 0;
    // Method 97 is WavPack, which no book needs.
    while let Some(entry) = odd[at..].windows(4).position(|w| w == b"PK\x01\x02") {
        at += entry + 4;
        odd[at + 6] = 97;
    }
    let book = Book::open(&library.put("strano.cbz", &odd)).unwrap();
    let e = book.page(0, &ctl()).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Unsupported, "error-archive-method"),
        "{e:#}"
    );

    // Known from before, replaced since, and only then read for the first time.
    for (name, _, data) in packed(&pages) {
        let path = library.put(name, &data);
        let index = Book::open(&path).unwrap().index();
        let book = Book::with_index(&path, index, &ctl()).unwrap();
        std::fs::write(&path, b"another thing altogether").unwrap();
        let e = book.page(3, &ctl()).unwrap_err();
        assert_eq!(
            (e.kind(), e.message_key()),
            (ErrorKind::Conflict, "error-book-changed"),
            "{name}: {e:#}"
        );
        std::fs::remove_file(&path).unwrap();
        let e = book.page(3, &ctl()).unwrap_err();
        assert_eq!(e.message_key(), "error-book-missing", "{name}: {e:#}");
    }
}

/// Damage every kind of archive in many places: whatever happens, it is an answer.
#[test]
fn damaged_archives_never_panic() {
    let library = Library::new();
    let pages: Files = (1..=4)
        .map(|n| (format!("{n}.png"), png(24, 24, n)))
        .collect();
    let mut seed = 0x2545_f491_u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    for (name, _, data) in packed(&pages) {
        for round in 0..40 {
            let mut bad = data.clone();
            if round % 5 == 0 {
                bad.truncate(random() % data.len());
            } else {
                for _ in 0..1 + round % 4 {
                    let at = random() % bad.len();
                    bad[at] = random() as u8;
                }
            }
            let path = library.put(&format!("{round}-{name}"), &bad);
            let Ok(book) = Book::open(&path) else {
                continue;
            };
            for page in 0..book.len().min(8) {
                let _ = book.page(page, &ctl());
                let _ = book.head(page, &ctl());
            }
        }
    }
}

/// Uses a drive letter that is then taken away, as a network share would be.
#[cfg(windows)]
#[test]
#[ignore = "maps a drive letter with subst for a moment"]
fn a_drive_that_goes_away() {
    use std::path::Path;
    let library = Library::new();
    let pages = ten_pages();
    library.put("libro.cbz", &zip(&pages, CompressionMethod::Stored));
    let letter = (b'G'..=b'Z')
        .rev()
        .map(|c| format!("{}:", char::from(c)))
        .find(|l| !Path::new(&format!("{l}\\")).exists())
        .unwrap();
    let subst = |args: &[&str]| {
        assert!(
            std::process::Command::new("subst")
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    let real = library.dir.path().to_string_lossy().into_owned();
    subst(&[&letter, &real]);
    let path = PathBuf::from(format!("{letter}\\libro.cbz"));
    let opened = Book::open(&path).and_then(|b| b.page(0, &ctl()).map(|_| b.index()));
    subst(&[&letter, "/d"]);
    let index = opened.unwrap();
    let e = Book::with_index(&path, index, &ctl()).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Storage, "error-book-unreachable")
    );
    let e = scan(
        Path::new(&format!("{letter}\\")),
        &KnownFiles::default(),
        None,
        &ctl(),
        &|_, _| {},
    )
    .unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Storage, "error-library-unreachable")
    );
}
