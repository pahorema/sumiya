//! The reader's own books: single files, and folders that are followed.
use crate::App;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::atomic::{AtomicI64, Ordering},
    time::Duration,
};
use sumiya_core::{
    ContentHash, Ctl, Error, ErrorKind, Event, Priority, Result, RootId, Settings, Timestamp,
    ensure,
};
use sumiya_library::{LocalBook, LocalInfo, Opened, SCAN_BATCH};
use sumiya_reader::{FolderChange, KnownFile, KnownFiles, ScannedBook, Stamp};

/// How long a folder has to be quiet before it is looked at again.
const QUIET: Duration = Duration::from_secs(2);
/// Revisit every followed folder after this long without a change.
const REVISIT: Duration = Duration::from_secs(30 * 60);
/// A look this recent still holds when something else asks for one. Nothing tells of changes
/// to the documents of Android: there every return to the window asks.
const RECENT: Duration = if cfg!(target_os = "android") {
    Duration::from_secs(60)
} else {
    REVISIT
};

fn due(visited: Timestamp, now: Timestamp) -> bool {
    now.since(visited) >= RECENT.as_secs() as i64
}

/// What a look at a folder changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderScan {
    pub added: u32,
    pub moved: u32,
    pub updated: u32,
    pub missing: u32,
    /// Books that could not be read, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}
impl FolderScan {
    fn join(&mut self, other: Self) {
        self.added += other.added;
        self.moved += other.moved;
        self.updated += other.updated;
        self.missing += other.missing;
        self.failed.extend(other.failed);
    }
}

fn info(book: &ScannedBook) -> Option<LocalInfo> {
    let said = book.info.as_ref();
    if said.is_none() && book.language.is_none() && book.year.is_none() {
        return None;
    }
    let of = |s: Option<&String>| s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    Some(LocalInfo {
        series: of(said.and_then(|i| i.series.as_ref())),
        title: of(said.and_then(|i| i.title.as_ref())),
        summary: of(said.and_then(|i| i.summary.as_ref())),
        author: said.and_then(|i| i.author()).map(str::to_owned),
        artist: said.and_then(|i| i.artist()).map(str::to_owned),
        genres: said.map(|i| i.genres.clone()).unwrap_or_default(),
        publisher: of(said.and_then(|i| i.publisher.as_ref())),
        language: book.language.clone(),
        year: book.year,
        kind: book.kind,
        scanlator: of(said.and_then(|i| i.scan_information.as_ref())),
    })
}
fn local_book(book: &ScannedBook, series: Option<(&Path, &str)>) -> LocalBook {
    LocalBook {
        path: book.path.clone(),
        size: book.stamp.size,
        modified: book.stamp.modified,
        fingerprint: book.fingerprint.to_string(),
        moved_from: book.moved_from.clone(),
        series: series.map(|(path, _)| path.to_owned()),
        series_title: series.map(|(_, title)| title.to_owned()),
        title: book.title.clone(),
        number: book.number,
        volume: book.volume,
        pages: Some(book.pages),
        info: info(book),
    }
}

impl App {
    /// The title and chapter of a file or folder the reader pointed at. It is remembered
    /// in the history, not added to the library.
    pub async fn open_path(&self, path: PathBuf) -> Result<Opened> {
        self.remember_file(path.clone());
        let app = self.clone();
        let ctl = Ctl::new(Priority::Visible);
        let inner = ctl.clone();
        self.exec()
            .disk(&ctl, move || {
                let path = std::path::absolute(path)?;
                let mut book = LocalBook::from_path(&path)?;
                // Opening it now says at once whether it can be read, and keeps its index.
                let open = app.0.pages.shelf.open(&path, &inner)?;
                ensure!(!open.is_empty(), Invalid, "no pages in {}", path.display());
                book.pages = Some(open.len());
                if sumiya_files::is_file(&path) {
                    book.fingerprint = sumiya_reader::fingerprint(&path)?.to_string();
                }
                if let Some(said) = open.info() {
                    book.info = Some(LocalInfo {
                        series: said.series.clone(),
                        title: said.title.clone(),
                        summary: said.summary.clone(),
                        author: said.author().map(str::to_owned),
                        artist: said.artist().map(str::to_owned),
                        genres: said.genres.clone(),
                        publisher: said.publisher.clone(),
                        language: said.language.clone(),
                        year: said.year,
                        ..LocalInfo::default()
                    });
                }
                app.library().open_book(&book)
            })
            .await
    }

    /// Take in what was dropped on the window: folders are followed from now on, single
    /// books join the library. Returns how many books are new.
    pub async fn import_paths(&self, paths: Vec<PathBuf>) -> Result<u32> {
        ensure!(!paths.is_empty(), Invalid, "nothing to import");
        let (mut count, mut failure) = (0, None);
        for path in paths {
            let result = if self.is_library_folder(&path).await? {
                self.follow_folder(path).await.map(|s| s.added)
            } else {
                match self.open_path(path).await {
                    Ok(opened) => self
                        .query(move |library| library.set_favorite(&[opened.manga], true))
                        .await
                        .map(|()| 1),
                    Err(e) => Err(e),
                }
            };
            match result {
                Ok(n) => count += n,
                Err(e) => failure = Some(e),
            }
        }
        match failure {
            Some(e) if count == 0 => Err(e),
            _ => Ok(count),
        }
    }
    /// A folder of books, as opposed to a folder of pages, which is a book.
    pub async fn is_library_folder(&self, path: &Path) -> Result<bool> {
        let path = path.to_owned();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                if !sumiya_files::is_dir(&path) {
                    return Ok(false);
                }
                let mut pages = false;
                for entry in sumiya_files::list(&path)? {
                    if entry.meta.is_dir() || sumiya_reader::is_archive_name(&entry.name) {
                        return Ok(true);
                    }
                    pages |= sumiya_reader::is_page_name(&entry.name);
                }
                Ok(!pages)
            })
            .await
    }

    /// Add a folder to the library and look inside it.
    pub async fn follow_folder(&self, path: PathBuf) -> Result<FolderScan> {
        let id = self.query(move |library| library.add_root(&path)).await?;
        self.0.folders.notify_one();
        self.scan_folder(id, &Ctl::new(Priority::Adjacent)).await
    }
    /// Stop following a folder. With `forget` its titles leave the library too.
    pub async fn unfollow_folder(&self, id: RootId, forget: bool) -> Result<()> {
        self.query(move |library| {
            #[cfg(target_os = "android")]
            let gone = library.roots()?.into_iter().find(|r| r.id == id);
            library.remove_root(id, forget)?;
            // Android remembers only so many permissions. Titles that stay need theirs.
            #[cfg(target_os = "android")]
            if let Some(root) = gone.filter(|_| forget)
                && let Err(e) = sumiya_platform::activity::release(&root.path)
            {
                tracing::warn!("giving a folder back: {e:#}");
            }
            Ok(())
        })
        .await
    }
    /// Look at every followed folder now.
    pub async fn scan_folders(&self, ctl: &Ctl) -> Result<FolderScan> {
        let roots = self.query(|library| library.roots()).await?;
        let mut all = FolderScan::default();
        let mut failure = None;
        for root in roots.into_iter().filter(|r| r.enabled) {
            match self.scan_folder(root.id, ctl).await {
                Ok(scan) => all.join(scan),
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => failure = Some(e),
            }
        }
        failure.map_or(Ok(all), Err)
    }
    /// Look at one folder. Books that did not change are not opened.
    pub async fn scan_folder(&self, id: RootId, ctl: &Ctl) -> Result<FolderScan> {
        // One at a time: two would read the same disk against each other.
        let _turn = self.0.scanning.lock().await;
        let (app, inner) = (self.clone(), ctl.clone());
        self.exec()
            .disk(ctl, move || app.scan_now(id, &inner))
            .await
    }
    fn scan_now(&self, id: RootId, ctl: &Ctl) -> Result<FolderScan> {
        let library = self.library();
        let root = library
            .roots()?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "the folder is no longer followed"))?;
        if !library.check_root(id)? {
            return Err(Error::new(ErrorKind::Storage, "the folder does not answer")
                .key("error-library-unreachable")
                .arg("path", sumiya_files::shown(&root.path).display()));
        }
        let mut known = KnownFiles::default();
        for f in library.known_files(id)? {
            if !f.missing
                && let Ok(fingerprint) = f.fingerprint.parse::<ContentHash>()
            {
                let stamp = Stamp {
                    size: f.size,
                    modified: f.modified,
                };
                known.insert(f.path, KnownFile { stamp, fingerprint });
            } else {
                known.recheck(f.path);
            }
        }
        let told = AtomicI64::new(0);
        let progress = |done: u32, total: u32| {
            // Ten times a second is enough for a bar.
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64);
            let last = told.load(Ordering::Relaxed);
            if done == total || now - last > 100 {
                told.store(now, Ordering::Relaxed);
                self.exec().emit(Event::Scan { done, total });
            }
        };
        let report = sumiya_reader::scan(
            &root.path,
            &known,
            Some(&self.0.pages.shelf),
            ctl,
            &progress,
        )?;
        let books: Vec<LocalBook> = report
            .series
            .iter()
            .flat_map(|s| {
                s.books
                    .iter()
                    .map(move |b| local_book(b, Some((&s.path, &s.title))))
            })
            .collect();
        let mut result = FolderScan::default();
        for batch in books.chunks(SCAN_BATCH) {
            ctl.check()?;
            let import = library.import_books(id, batch)?;
            result.added += import.added;
            result.moved += import.moved;
            result.updated += import.updated;
        }
        let unknown: Vec<PathBuf> = report
            .unreadable
            .iter()
            .chain(&report.failed)
            .map(|(p, _)| p.clone())
            .collect();
        result.missing = library.finish_scan(id, &report.missing, &unknown)?;
        for (path, e) in &report.failed {
            tracing::warn!(path = %path.display(), "book left out: {e:#}");
        }
        result.failed = report
            .failed
            .iter()
            .map(|(p, e)| (p.clone(), sumiya_i18n::error(e)))
            .collect();
        Ok(result)
    }

    /// Follow the folders for as long as the application runs.
    pub(crate) fn watch_folders(&self) {
        let app = self.clone();
        self.exec().service("folders", move |stop| async move {
            let ctl = Ctl::new(Priority::Background).cancel_with(stop.clone());
            // Let the first window appear before reading the disks.
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(Duration::from_secs(3)) => {}
            }
            let mut visited = Timestamp(0);
            loop {
                let wanted = app.settings().library.watch_folders;
                let roots = match app.query(|library| library.roots()).await {
                    Ok(roots) => roots,
                    Err(e) => {
                        tracing::warn!("folders: {e:#}");
                        Vec::new()
                    }
                };
                let paths: Vec<_> = roots
                    .iter()
                    .filter(|r| r.enabled)
                    .map(|r| (r.id, r.path.clone()))
                    .collect();
                let (send, mut changes) = tokio::sync::mpsc::unbounded_channel::<FolderChange>();
                let watch = if wanted && !paths.is_empty() {
                    let folders: Vec<_> = paths.iter().map(|(_, p)| p.clone()).collect();
                    let made = tokio::task::spawn_blocking(move || {
                        sumiya_reader::watch(&folders, QUIET, move |change| {
                            let _ = send.send(change);
                        })
                    })
                    .await;
                    match made {
                        Ok(Ok(watch)) => Some(watch),
                        Ok(Err(e)) => {
                            tracing::warn!("watching folders: {e:#}");
                            None
                        }
                        Err(_) => None,
                    }
                } else {
                    None
                };
                let now = Timestamp::now();
                if wanted && !paths.is_empty() && due(visited, now) {
                    visited = now;
                    if let Err(e) = app.scan_folders(&ctl).await
                        && !e.is_cancelled()
                    {
                        tracing::warn!("looking at the folders: {e:#}");
                    }
                }
                // Until the list of folders or the setting changes.
                loop {
                    let changed = tokio::select! {
                        () = stop.cancelled() => {
                            drop(watch);
                            return;
                        }
                        () = app.0.folders.notified() => break,
                        () = tokio::time::sleep(REVISIT) => break,
                        change = changes.recv(), if watch.is_some() => change,
                    };
                    let Some(change) = changed else { break };
                    let touched: HashSet<RootId> = paths
                        .iter()
                        .filter(|(_, root)| {
                            change.lost_track || change.paths.iter().any(|p| p.starts_with(root))
                        })
                        .map(|(id, _)| *id)
                        .collect();
                    for id in touched {
                        if let Err(e) = app.scan_folder(id, &ctl).await
                            && !e.is_cancelled()
                        {
                            tracing::warn!("a folder changed: {e:#}");
                        }
                    }
                }
                drop(watch);
            }
        });
    }
    /// The settings changed: look whether something here has to change with them.
    pub(crate) fn folders_follow(&self, before: &Settings, after: &Settings) {
        if before.library.watch_folders != after.library.watch_folders {
            self.0.folders.notify_one();
        }
    }
    /// What the shelf of open books holds is only worth its room while reading.
    pub fn close_books(&self) {
        self.0.pages.shelf.clear();
    }
}

pub(crate) type Turn = tokio::sync::Mutex<()>;

#[cfg(test)]
mod tests {
    use super::{RECENT, due};
    use crate::App;
    use std::io::Write;
    use sumiya_core::{Ctl, Paths, Priority, Timestamp};

    #[test]
    fn folders_are_due_the_moment_the_interval_ends() {
        let last = Timestamp(42);
        let next = last.0 + RECENT.as_secs() as i64;
        assert!(!due(last, Timestamp(next - 1)));
        assert!(due(last, Timestamp(next)));
    }

    fn cbz(path: &std::path::Path, color: u8) {
        let mut png = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut png);
        image::ImageEncoder::write_image(
            encoder,
            &[color; 40 * 60 * 3],
            40,
            60,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for page in 0..3 {
            zip.start_file(format!("{page}.png"), options).unwrap();
            zip.write_all(&png).unwrap();
        }
        zip.finish().unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn case_twins_stay_separate_across_scans() {
        let dir = tempfile::tempdir().unwrap();
        let books = dir.path().join("Libri");
        let series = books.join("Serie");
        std::fs::create_dir_all(&series).unwrap();
        let upper = series.join("Volume.cbz");
        let lower = series.join("volume.cbz");
        cbz(&upper, 20);
        cbz(&lower, 40);
        let app = App::open(Paths::single(dir.path().join("dati"))).unwrap();
        let exec = app.exec().clone();
        exec.block_on(async {
            let ctl = Ctl::new(Priority::Visible);
            let scan = app.follow_folder(books).await.unwrap();
            assert_eq!((scan.added, scan.missing), (2, 0));
            let first = app.open_path(upper.clone()).await.unwrap();
            let second = app.open_path(lower.clone()).await.unwrap();
            assert_eq!(first.manga, second.manga);
            assert_ne!(first.chapter, second.chapter);
            std::fs::remove_file(&upper).unwrap();
            for _ in 0..2 {
                let scan = app.scan_folders(&ctl).await.unwrap();
                assert_eq!((scan.added, scan.updated, scan.missing), (0, 0, 1));
            }
            cbz(&upper, 20);
            let scan = app.scan_folders(&ctl).await.unwrap();
            assert_eq!((scan.added, scan.updated, scan.missing), (0, 1, 0));
            assert_eq!(app.open_path(upper).await.unwrap(), first);
            assert_eq!(app.open_path(lower).await.unwrap(), second);
        });
        app.shutdown();
    }

    #[test]
    fn folders_are_followed_and_moves_keep_progress() {
        let dir = tempfile::tempdir().unwrap();
        let books = dir.path().join("Libri");
        let series = books.join("Il viaggio");
        std::fs::create_dir_all(&series).unwrap();
        cbz(&series.join("Il viaggio 01.cbz"), 10);
        cbz(&series.join("Il viaggio 02.cbz"), 90);
        let app = App::open(Paths::single(dir.path().join("dati"))).unwrap();
        let exec = app.exec().clone();
        exec.block_on(async {
            let scan = app.follow_folder(books.clone()).await.unwrap();
            assert_eq!((scan.added, scan.missing), (2, 0));
            let titles = app.quick_titles("viaggio".into(), 5).await.unwrap();
            assert_eq!(titles.len(), 1, "one folder is one title");
            let id = titles[0].id;
            let chapters = app.chapter_list(id).await.unwrap();
            assert_eq!(chapters.len(), 2);
            let first = chapters.iter().find(|c| c.number == Some(1.)).unwrap().id;
            let ctl = Ctl::new(Priority::Visible);
            let open = app.open_chapter(first, &ctl).await.unwrap();
            assert_eq!(
                (open.pages, open.next.is_some(), open.previous.is_some()),
                (3, true, false)
            );
            let shapes = app.measure_chapter(first, 3, &ctl).await.unwrap();
            assert!(shapes.iter().all(|s| s.size == Some((40, 60))));
            assert_eq!(app.cover(id, 200, &ctl).await.unwrap().size(), (40, 60));

            // Renamed while the application looks elsewhere: the same chapter.
            std::fs::rename(
                series.join("Il viaggio 01.cbz"),
                series.join("Il viaggio 1 (nuovo).cbz"),
            )
            .unwrap();
            let scan = app.scan_folders(&ctl).await.unwrap();
            assert_eq!((scan.added, scan.moved, scan.missing), (0, 1, 0));
            assert!(app.open_chapter(first, &ctl).await.is_ok());

            // A file opened on its own is not added to the library.
            let alone = dir.path().join("Da solo.cbz");
            cbz(&alone, 200);
            let opened = app.open_path(alone.clone()).await.unwrap();
            assert_eq!(app.open_path(alone).await.unwrap(), opened);
            assert!(
                app.open_path(dir.path().join("non esiste.cbz"))
                    .await
                    .is_err()
            );
        });
        app.shutdown();
    }
}
