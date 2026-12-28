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
use sumiya_library::{LocalBook, LocalInfo, Opened, Root, SCAN_BATCH};
use sumiya_reader::{FolderChange, KnownFile, KnownFiles, ScanReport, ScannedBook, Stamp};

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
    /// File names that cannot be stored as text, also listed in `failed`.
    pub skipped: u32,
    /// Books that could not be read, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}
impl FolderScan {
    fn join(&mut self, other: Self) {
        self.added += other.added;
        self.moved += other.moved;
        self.updated += other.updated;
        self.missing += other.missing;
        self.skipped += other.skipped;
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
        file_time: book.file_time,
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

/// Exchanges and chains of renames have to vacate their names together, even
/// if the usual batch boundary falls in the middle.
fn batches(books: &mut [LocalBook]) -> impl Iterator<Item = &[LocalBook]> {
    let mut together = 0;
    if books.len() > SCAN_BATCH && books.iter().any(|b| b.moved_from.is_some()) {
        fn path(p: &Path) -> std::borrow::Cow<'_, Path> {
            if cfg!(windows) {
                std::borrow::Cow::Owned(PathBuf::from(p.to_string_lossy().to_lowercase()))
            } else {
                std::borrow::Cow::Borrowed(p)
            }
        }
        // Folders can exchange names even when no two volumes have the
        // same file name. Keep the corresponding titles together as well.
        let mut sources = HashSet::new();
        for book in books.iter() {
            if let Some(old) = book.moved_from.as_deref() {
                sources.insert(path(old));
                if let Some(parent) = old.parent()
                    && book.series.as_deref().is_some_and(|home| home != parent)
                {
                    sources.insert(path(parent));
                }
            }
        }
        let overlap: HashSet<PathBuf> = books
            .iter()
            .flat_map(|b| std::iter::once(b.path.as_path()).chain(b.series.as_deref()))
            .map(path)
            .filter(|p| sources.contains(p))
            .map(std::borrow::Cow::into_owned)
            .collect();
        if !overlap.is_empty() {
            let shared = |p: &Path| overlap.contains(path(p).as_ref());
            for i in 0..books.len() {
                let b = &books[i];
                if let Some(old) = b.moved_from.as_deref()
                    && (shared(old)
                        || shared(&b.path)
                        || old.parent().is_some_and(shared)
                        || b.series.as_deref().is_some_and(shared))
                {
                    books.swap(together, i);
                    together += 1;
                }
            }
        }
    }
    let (renamed, rest) = books.split_at(together);
    renamed
        .chunks(together.max(1))
        .chain(rest.chunks(SCAN_BATCH))
}

impl App {
    /// The title and chapter of a file or folder the reader pointed at. It is remembered
    /// in the history, not added to the library.
    pub async fn open_path(&self, path: PathBuf) -> Result<Opened> {
        self.open_path_with(path, &Ctl::new(Priority::Visible))
            .await
    }

    /// The caller can withdraw a long document request when the window moves on.
    pub async fn open_path_with(&self, path: PathBuf, ctl: &Ctl) -> Result<Opened> {
        self.remember_file(path.clone());
        let app = self.clone();
        let inner = ctl.clone();
        self.exec()
            .disk(ctl, move || {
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
        #[cfg(target_os = "android")]
        let app = self.clone();
        let id = self
            .query(move |library| {
                let _grant = sumiya_files::hold(&path);
                if let Some(provider) = sumiya_files::documents(&path) {
                    provider.retain_read(&path)?;
                }
                #[cfg(target_os = "android")]
                let before = library.roots()?;
                let result = library.add_root(&path);
                #[cfg(target_os = "android")]
                match &result {
                    Ok(_) => {
                        for root in removed(before, &library.roots()?) {
                            if sumiya_files::contains_tree(&path, &root) {
                                app.release_folder(root);
                            }
                        }
                    }
                    Err(_) => app.release_folder(path),
                }
                result
            })
            .await?;
        self.0.folders.notify_one();
        let ctl = Ctl::new(Priority::Adjacent).cancel_with(self.exec().stopping().child_token());
        self.scan_folder(id, &ctl).await
    }
    pub async fn set_root_enabled(&self, id: RootId, enabled: bool) -> Result<()> {
        self.query(move |library| library.set_root_enabled(id, enabled))
            .await?;
        self.0.folders.notify_one();
        if enabled {
            let ctl =
                Ctl::new(Priority::Background).cancel_with(self.exec().stopping().child_token());
            self.scan_folder(id, &ctl).await?;
        }
        Ok(())
    }
    /// Stop following a folder. With `forget` its titles leave the library too.
    pub async fn unfollow_folder(&self, id: RootId, forget: bool) -> Result<()> {
        #[cfg(target_os = "android")]
        let app = self.clone();
        self.query(move |library| {
            #[cfg(target_os = "android")]
            let gone = library.roots()?.into_iter().find(|r| r.id == id);
            library.remove_root(id, forget)?;
            // Android remembers only so many permissions. Titles that stay need theirs.
            #[cfg(target_os = "android")]
            if let Some(root) = gone.filter(|_| forget) {
                app.release_folder(root.path);
            }
            Ok(())
        })
        .await?;
        if forget {
            self.0.pages.forget_homes();
        }
        self.0.folders.notify_one();
        Ok(())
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
        let _turn = tokio::select! {
            () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            turn = self.0.scanning.lock() => turn,
        };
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
        if !root.enabled {
            return Ok(FolderScan::default());
        }
        let mut known = KnownFiles::default();
        for f in library.known_files(id)? {
            if let Ok(fingerprint) = f.fingerprint.parse::<ContentHash>() {
                let stamp = if f.missing || f.modified == sumiya_sync::UNCHECKED_FILE {
                    Stamp::default()
                } else {
                    Stamp {
                        size: f.size,
                        modified: f.modified,
                    }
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
            if done < total && now - last > 100 {
                told.store(now, Ordering::Relaxed);
                self.exec().emit(Event::Scan { done, total });
            }
        };
        let report = match sumiya_reader::scan(
            &root.path,
            &known,
            Some(&self.0.pages.shelf),
            ctl,
            &progress,
        ) {
            Ok(report) => report,
            Err(e) => {
                if e.message_key() == "error-library-unreachable"
                    && let Err(check) = library.check_root(id)
                {
                    tracing::warn!("checking an unreachable folder: {check:#}");
                }
                return Err(e);
            }
        };
        let mut books: Vec<LocalBook> = report
            .series
            .iter()
            .flat_map(|s| {
                s.books
                    .iter()
                    .map(move |b| local_book(b, Some((&s.path, &s.title))))
            })
            .collect();
        let mut result = FolderScan::default();
        for batch in batches(&mut books) {
            ctl.check()?;
            let import = library.import_books(id, batch)?;
            result.added += import.added;
            result.moved += import.moved;
            result.updated += import.updated;
            if import.moved > 0 {
                self.0.pages.forget_homes();
            }
            result.skipped += import.skipped;
        }
        let unknown: Vec<PathBuf> = report
            .unreadable
            .iter()
            .chain(&report.failed)
            .map(|(p, _)| p.clone())
            .collect();
        ctl.check()?;
        let certain = self.certainly_gone(&root, &report)?;
        result.missing = library.finish_scan(id, &report.missing, &unknown, certain)?;
        let total = report.unchanged + (books.len() + report.failed.len()) as u32;
        self.exec().emit(Event::Scan { done: total, total });
        for (path, e) in &report.failed {
            tracing::warn!(path = %path.display(), "book left out: {e:#}");
        }
        result.failed = report
            .failed
            .iter()
            .map(|(p, e)| (p.clone(), sumiya_i18n::error(e)))
            .collect();
        if result.skipped > 0 {
            result.failed.extend(
                books
                    .into_iter()
                    .filter(|b| b.path.to_str().is_none())
                    .map(|b| (b.path, sumiya_i18n::t("error-book-name").into_owned())),
            );
        }
        Ok(result)
    }

    /// Whether the books a scan did not find can only have been deleted.
    fn certainly_gone(&self, root: &Root, report: &ScanReport) -> Result<bool> {
        if report.missing.is_empty() {
            return Ok(true);
        }
        // The place of a drive that is not mounted is there, and empty.
        let nothing = report.unchanged == 0 && report.series.is_empty() && report.failed.is_empty();
        let slow = |(_, e): &(PathBuf, Error)| e.kind().is_transient();
        // A link can lead to a drive that is away.
        let away = |path: &PathBuf| {
            path.ancestors()
                .skip(1)
                .take_while(|folder| *folder != root.path)
                .any(|folder| folder.is_symlink() && !folder.exists())
        };
        if nothing || report.unreadable.iter().any(slow) || report.missing.iter().any(away) {
            return Ok(false);
        }
        if report.failed.is_empty() {
            return Ok(true);
        }
        // A new book that cannot be read may be a missing one under another name.
        let missing: HashSet<&Path> = report.missing.iter().map(PathBuf::as_path).collect();
        let (mut sizes, mut names) = (HashSet::new(), HashSet::new());
        for file in self.library().known_files(root.id)? {
            if missing.contains(file.path.as_path()) {
                sizes.insert(file.size);
            } else {
                names.insert(file.path);
            }
        }
        Ok(!report.failed.iter().any(|(path, _)| {
            !names.contains(path)
                && sumiya_files::meta(path).map_or(true, |m| {
                    !m.is_file() || m.size == 0 || sizes.contains(&m.size)
                })
        }))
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

/// Old profiles may already follow both trees. Never give up a grant still in use.
#[cfg(any(target_os = "android", test))]
fn removed(
    before: Vec<sumiya_library::Root>,
    after: &[sumiya_library::Root],
) -> impl Iterator<Item = PathBuf> {
    before
        .into_iter()
        .map(|root| root.path)
        .filter(|path| !after.iter().any(|root| root.path == *path))
}

/// A tree permission belongs to the installation, not to the profile that asked for it.
/// Compare the digest component: the display name of a grant can change independently.
#[derive(Default)]
struct Trees {
    read: HashSet<PathBuf>,
    write: HashSet<PathBuf>,
}

impl Trees {
    /// One scan per profile, not one per permission.
    fn include(&mut self, db: &sumiya_database::Connection) -> Result<()> {
        let mut stmt = db.prepare(
            "WITH paths(name, writable) AS (
                SELECT path, 0 FROM library_root
                UNION ALL SELECT path, 0 FROM local_file
                UNION ALL SELECT location, 1 FROM chapter WHERE location IS NOT NULL
                UNION ALL SELECT json_extract(value,'$.backup.folder'), 1 FROM setting WHERE key='settings'
                UNION ALL SELECT json_extract(value,'$.backup.sync_target'), 1 FROM setting WHERE key='settings'
                UNION ALL SELECT json_extract(value,'$.downloads.folder'), 1 FROM setting WHERE key='settings'
                UNION ALL SELECT json_extract(value,'$.location'), 1 FROM setting WHERE key GLOB 'downloads/removing/*'
             ) SELECT DISTINCT substr(name, 1, length(?1) + instr(substr(name, length(?1)+1), '/') - 1), writable
               FROM paths WHERE name GLOB ?1 || '*/*'",
        )?;
        let mut rows = stmt.query([format!("{}/", sumiya_files::DOCUMENTS)])?;
        while let Some(row) = rows.next()? {
            let set = if row.get::<_, bool>(1)? {
                &mut self.write
            } else {
                &mut self.read
            };
            set.insert(PathBuf::from(row.get::<_, String>(0)?));
        }
        Ok(())
    }
}

impl App {
    /// Reconsider a permission once a draft, a followed folder or a setting goes away.
    pub fn release_folder(&self, path: PathBuf) {
        if sumiya_files::documents(&path).is_none() {
            return;
        }
        let app = self.clone();
        self.exec().vital(async move {
            if let Err(e) = app.release_unused(Some(path)).await {
                tracing::warn!("giving a folder back: {e:#}");
            }
        });
    }

    pub(crate) async fn release_unused(&self, one: Option<PathBuf>) -> Result<()> {
        use sumiya_database::{Connection, rusqlite::OpenFlags};
        let Some(provider) = sumiya_files::documents(Path::new(sumiya_files::DOCUMENTS)) else {
            return Ok(());
        };
        let app = self.clone();
        self.exec()
            .disk(&Ctl::new(Priority::Background), move || {
                let sweep = sumiya_files::Sweep::begin();
                let trees = match one {
                    Some(path) => vec![path],
                    None => provider.trees()?,
                };
                if trees.is_empty() {
                    return Ok(());
                }
                // Don't give away access until changes to the chosen places are durable.
                {
                    let mut saved = app
                        .0
                        .saving
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    app.save_settings(&mut saved)?;
                }
                let mut used = Trees::default();
                app.database().read(|db| used.include(db))?;
                for profile in app.0.profiles.list()? {
                    let file = app.0.profiles.paths(&profile)?.database();
                    if file != app.paths().database() && file.try_exists()? {
                        let db =
                            Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                        used.include(&db)?;
                    }
                }
                for path in trees {
                    if let Some(tree) = path.parent()
                        && !used.write.contains(tree)
                    {
                        let app = app.clone();
                        let retry = path.clone();
                        sweep.release(&path, used.read.contains(tree), move || {
                            app.release_folder(retry)
                        })?;
                    }
                }
                Ok(())
            })
            .await
    }
}

pub(crate) type Turn = tokio::sync::Mutex<()>;

// Paths of documents are not whole ones on Windows, which has no documents.
#[cfg(all(test, unix))]
#[path = "../../files/tests/common/mod.rs"]
mod test_documents;

#[cfg(test)]
mod tests {
    use super::{RECENT, due};
    use crate::App;
    use std::{fs, io::Write, path::PathBuf};
    use sumiya_core::{Ctl, Paths, Priority, Timestamp};

    #[test]
    fn retired_folders_keep_access_for_backups_and_saved_chapters() {
        let dir = tempfile::tempdir().unwrap();
        let db = sumiya_database::Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let tree = std::path::Path::new("/documents/123");
        let used = || {
            let mut used = super::Trees::default();
            db.read(|db| used.include(db)).unwrap();
            (used.read.contains(tree), used.write.contains(tree))
        };
        let mut settings = db.settings().unwrap();
        settings.backup.folder = Some("/documents/123/Books".into());
        db.save_settings(&settings).unwrap();
        assert_eq!(used(), (false, true));
        settings.backup.folder = None;
        settings.backup.sync_target = Some("/documents/123/Old name".into());
        db.save_settings(&settings).unwrap();
        assert_eq!(used(), (false, true));
        settings.backup.sync_target = Some("/documents/1234/Other".into());
        db.save_settings(&settings).unwrap();
        assert_eq!(used(), (false, false));
        db.write(|db| {
            Ok(db.execute(
                "INSERT INTO library_root(path) VALUES('/documents/123/Library')",
                [],
            )?)
        })
        .unwrap();
        assert_eq!(used(), (true, false));
        db.write(|db| {
            db.execute_batch(
                "INSERT INTO manga(package,source,url,title) VALUES('a',1,'a','book');
                INSERT INTO chapter(manga,url,title,position,offline,location)
                VALUES(last_insert_rowid(),'c','c',0,1,'/documents/123/Books/book.cbz');",
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(used(), (true, true));
    }

    #[test]
    fn exchanges_of_names_do_not_get_split_between_batches() {
        let mut books: Vec<super::LocalBook> = (0..=super::SCAN_BATCH)
            .map(|i| super::LocalBook {
                path: format!("{i}.cbz").into(),
                ..Default::default()
            })
            .collect();
        books[0].moved_from = Some(books.last().unwrap().path.clone());
        books.last_mut().unwrap().moved_from = Some(books[0].path.clone());
        let mut count = 0;
        for batch in super::batches(&mut books) {
            count += batch.len();
            assert_ne!(batch.iter().filter(|b| b.moved_from.is_some()).count(), 1);
        }
        assert_eq!(count, books.len());

        let last = books.len() - 1;
        books.fill(super::LocalBook::default());
        for (i, old, new, n) in [(0, "A", "B", 1), (last, "B", "A", 2)] {
            books[i] = super::LocalBook {
                path: format!("{new}/{n}.cbz").into(),
                series: Some(new.into()),
                moved_from: Some(format!("{old}/{n}.cbz").into()),
                ..Default::default()
            };
        }
        let mut parts = super::batches(&mut books);
        let first = parts.next().unwrap();
        assert_eq!(first.iter().filter(|b| b.moved_from.is_some()).count(), 2);
    }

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
        zip.set_comment(path.file_name().unwrap().to_string_lossy())
            .unwrap();
        let options = zip::write::SimpleFileOptions::default();
        for page in 0..3 {
            zip.start_file(format!("{page}.png"), options).unwrap();
            zip.write_all(&png).unwrap();
        }
        // Make different editions distinguishable even on a coarse file system.
        zip.finish()
            .unwrap()
            .set_modified(
                std::time::UNIX_EPOCH
                    + std::time::Duration::from_secs(1_600_000_000 + u64::from(color) * 2),
            )
            .unwrap();
    }

    struct Books {
        app: App,
        root: PathBuf,
        id: sumiya_core::RootId,
        _dir: tempfile::TempDir,
    }
    impl Books {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("Books");
            fs::create_dir(&root).unwrap();
            let app = App::open_quietly(Paths::single(dir.path().join("data"))).unwrap();
            let id = app.library().add_root(&root).unwrap();
            Self {
                app,
                root,
                id,
                _dir: dir,
            }
        }
        fn put(&self, name: &str, color: u8) {
            let path = self.root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            cbz(&path, color);
        }
        fn rename(&self, old: &str, new: &str) {
            let path = self.root.join(new);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::rename(self.root.join(old), path).unwrap();
        }
        fn scan(&self) -> super::FolderScan {
            self.app
                .scan_now(self.id, &Ctl::new(Priority::Visible))
                .unwrap()
        }
        fn twice(&self, id: sumiya_core::RootId) -> super::FolderScan {
            let ctl = Ctl::new(Priority::Visible);
            let first = self.app.scan_now(id, &ctl).unwrap();
            assert!(first.failed.is_empty());
            let second = self.app.scan_now(id, &ctl).unwrap();
            assert_eq!(
                second,
                super::FolderScan {
                    missing: first.missing,
                    ..Default::default()
                }
            );
            first
        }
        fn second_drive(&self) -> sumiya_core::RootId {
            let other = self.root.with_extension("second");
            fs::create_dir(&other).unwrap();
            self.app.library().add_root(&other).unwrap()
        }
        fn at(&self, name: &str) -> sumiya_core::Chapter {
            // With the separators of the system, as the library keeps it.
            let path: PathBuf = self.root.join(name).components().collect();
            let id = self
                .app
                .database()
                .read(|db| {
                    Ok(db.query_row(
                        "SELECT chapter FROM local_file WHERE path=? AND NOT missing",
                        [path.to_str().unwrap()],
                        |row| row.get(0).map(sumiya_core::ChapterId),
                    )?)
                })
                .unwrap();
            self.app.library().chapter(id).unwrap()
        }
        fn read(&self, name: &str) -> sumiya_core::Chapter {
            let lib = self.app.library();
            lib.progress(sumiya_library::Progress {
                chapter: self.at(name).id,
                page: 1,
                offset: 0.,
                pages: 3,
            });
            lib.flush_progress().unwrap();
            self.at(name)
        }
    }
    impl Drop for Books {
        fn drop(&mut self) {
            self.app.shutdown();
        }
    }

    #[test]
    fn a_book_with_no_date_is_reopened_only_when_its_stamp_needs_checking() {
        let books = Books::new();
        books.put("one.cbz", 10);
        let path = books.root.join("one.cbz");
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        assert_eq!(books.scan().added, 1);
        books.app.close_books();
        // Keep only the stamp readable. Reopening the archive would now fail.
        let size = fs::metadata(&path).unwrap().len();
        let file = fs::File::create(&path).unwrap();
        file.set_len(size).unwrap();
        file.set_modified(std::time::UNIX_EPOCH).unwrap();
        drop(file);
        assert!(books.scan().failed.is_empty());
        books
            .app
            .database()
            .write(|tx| {
                tx.execute(
                    "UPDATE local_file SET modified=?",
                    [sumiya_sync::UNCHECKED_FILE],
                )?;
                Ok(())
            })
            .unwrap();
        let scan = books.scan();
        assert_eq!(scan.failed[0].0, path);
        assert_eq!(scan.missing, 0);
    }

    #[test]
    fn picking_an_existing_outer_folder_does_not_release_a_still_followed_grant() {
        let books = Books::new();
        let lib = books.app.library();
        let inner = books.root.join("Inner");
        // An older profile can already have both grants.
        books
            .app
            .database()
            .write(|tx| {
                tx.execute(
                    "INSERT INTO library_root(path) VALUES(?)",
                    [inner.to_str().unwrap()],
                )?;
                Ok(())
            })
            .unwrap();
        let before = lib.roots().unwrap();
        assert_eq!(lib.add_root(&books.root).unwrap(), books.id);
        assert!(
            super::removed(before, &lib.roots().unwrap())
                .next()
                .is_none()
        );
        let before = lib.roots().unwrap();
        let child = before.iter().find(|r| r.path == inner).unwrap().id;
        lib.remove_root(child, false).unwrap();
        assert_eq!(
            super::removed(before, &lib.roots().unwrap()).collect::<Vec<_>>(),
            [inner]
        );
    }

    #[test]
    fn repeated_scans_distinguish_renumbering_from_replacement_and_exchange() {
        for prefix in ["v", "ch"] {
            let books = Books::new();
            let name = |n| format!("S/{prefix}{n}.cbz");
            books.put(&name(2), 20);
            books.put(&name(3), 30);
            books.scan();
            let two = books.read(&name(2));
            let three = books.read(&name(3));
            books.rename(&name(3), &name(4));
            books.rename(&name(2), &name(3));
            books.put(&name(2), 40);
            let scan = books.twice(books.id);
            assert_eq!((scan.moved, scan.added), (2, 1));
            assert_eq!(books.at(&name(2)).progress, 0);
            assert_eq!(books.at(&name(3)).id, two.id);
            assert_eq!(books.at(&name(4)).id, three.id);
            books.rename(&name(2), "tmp");
            books.rename(&name(3), &name(2));
            books.rename(&name(4), &name(3));
            books.rename("tmp", &name(4));
            assert_eq!(books.twice(books.id).moved, 3);
            assert_eq!(books.at(&name(2)).id, two.id);
            assert_eq!(books.at(&name(3)).id, three.id);
            assert_eq!(books.at(&name(4)).progress, 0);
            assert!(books.app.database().check().unwrap().ok);
        }
        replacing_an_edition_keeps_progress_at_its_path_not_on_the_archived_copy();
        a_deleted_chapter_cannot_give_its_progress_to_a_new_book_at_a_vacated_name();
        a_rename_with_both_names_reoccupied_and_no_exchange_keeps_progress_by_path();
        series_swapping_folders_keep_their_own_ratings_notes_categories_and_tracker();
        exchanges_between_drives_keep_both_reading_histories();
        a_returning_drive_does_not_invalidate_unchanged_covers();
        #[cfg(unix)]
        {
            let books = Books::new();
            books.put("Visible/v1.cbz", 10);
            books.put(".store/Hidden/v2.cbz", 20);
            for (name, target) in [("Link", "Visible"), ("Hidden", ".store/Hidden")] {
                std::os::unix::fs::symlink(books.root.join(target), books.root.join(name)).unwrap();
            }
            assert_eq!(books.twice(books.id).added, 2);
            assert_ne!(
                books.at("Visible/v1.cbz").manga,
                books.at("Hidden/v2.cbz").manga
            );
        }
    }

    fn replacing_an_edition_keeps_progress_at_its_path_not_on_the_archived_copy() {
        for copy in [false, true] {
            let books = Books::new();
            books.put("S/v1.cbz", 10);
            books.scan();
            let old = books.read("S/v1.cbz");
            if copy {
                fs::create_dir(books.root.join("Old")).unwrap();
                fs::copy(books.root.join("S/v1.cbz"), books.root.join("Old/v1.cbz")).unwrap();
            } else {
                books.rename("S/v1.cbz", "Old/v1.cbz");
            }
            books.put("S/v1.cbz", 90);
            let scan = books.twice(books.id);
            assert_eq!((scan.moved, scan.added), (0, 1));
            let new = books.at("S/v1.cbz");
            assert_eq!((new.id, new.manga, new.progress), (old.id, old.manga, 2));
            assert_eq!(books.at("Old/v1.cbz").progress, 0);
            books.rename("S/v1.cbz", "S/v1 (old).cbz");
            books.put("S/v1.cbz", 50);
            assert_eq!(books.twice(books.id).moved, 0);
            assert_eq!(books.at("S/v1.cbz").id, old.id);
        }
        for original_first in [false, true] {
            let books = Books::new();
            let second = books.second_drive();
            books.put("S/v1.cbz", 10);
            books.scan();
            let old = books.read("S/v1.cbz");
            let copy = books.root.with_extension("second").join("v1.cbz");
            fs::rename(books.root.join("S/v1.cbz"), &copy).unwrap();
            books.put("S/v1.cbz", 90);
            let order = if original_first {
                [books.id, second]
            } else {
                [second, books.id]
            };
            for id in order {
                assert_eq!(books.twice(id).moved, 0);
            }
            assert_eq!(books.at("S/v1.cbz").id, old.id);
            assert_eq!(books.at(copy.to_str().unwrap()).progress, 0);
        }
    }

    fn a_deleted_chapter_cannot_give_its_progress_to_a_new_book_at_a_vacated_name() {
        let books = Books::new();
        books.put("S/v1.cbz", 10);
        books.put("S/v2.cbz", 20);
        books.scan();
        let deleted = books.read("S/v1.cbz");
        let kept = books.at("S/v2.cbz");
        let aside = books.root.with_extension("saved");
        fs::rename(books.root.join("S/v1.cbz"), &aside).unwrap();
        books.rename("S/v2.cbz", "S/v1.cbz");
        assert_eq!(books.twice(books.id).moved, 1);
        assert_eq!(books.at("S/v1.cbz").id, kept.id);
        books.put("S/v2.cbz", 30);
        assert_eq!(books.twice(books.id).added, 1);
        let new = books.at("S/v2.cbz");
        assert_ne!(new.id, deleted.id);
        assert_eq!(new.progress, 0);
        let missing = books.app.library().chapter(deleted.id).unwrap();
        assert!(!missing.offline && missing.progress == 2);
        fs::rename(aside, books.root.join("S/v3.cbz")).unwrap();
        assert_eq!(books.twice(books.id).moved, 1);
        assert_eq!(books.at("S/v3.cbz").id, deleted.id);
    }

    fn a_rename_with_both_names_reoccupied_and_no_exchange_keeps_progress_by_path() {
        let books = Books::new();
        books.put("S/v1.cbz", 10);
        books.put("S/v2.cbz", 20);
        books.scan();
        let first = books.read("S/v1.cbz");
        let second = books.at("S/v2.cbz");
        fs::remove_file(books.root.join("S/v1.cbz")).unwrap();
        books.rename("S/v2.cbz", "S/v1.cbz");
        books.put("S/v2.cbz", 30);
        assert_eq!(books.twice(books.id).moved, 0);
        assert_eq!(books.at("S/v1.cbz").id, first.id);
        assert_eq!(books.at("S/v2.cbz").id, second.id);
        assert_eq!(books.at("S/v2.cbz").progress, 0);
    }

    fn series_swapping_folders_keep_their_own_ratings_notes_categories_and_tracker() {
        for (folders, count) in [(&["A", "B"][..], 2), (&["A", "B", "C"][..], 120)] {
            let books = Books::new();
            let lib = books.app.library();
            for (i, folder) in folders.iter().enumerate() {
                for n in 1..=count {
                    books.put(&format!("{folder}/v{n}.cbz"), (10 * i + n) as u8);
                }
            }
            books.scan();
            let originals: Vec<_> = folders
                .iter()
                .map(|folder| {
                    let first = books.read(&format!("{folder}/v1.cbz"));
                    lib.set_notes(first.manga, folder).unwrap();
                    lib.set_category(&[first.manga], folder, true).unwrap();
                    first
                })
                .collect();
            let tracked = originals[1].manga;
            lib.set_rating(&[tracked], Some(90)).unwrap();
            books.app.database().write(|tx| {
                tx.execute("INSERT INTO track_account(service,user,name) VALUES('anilist','1','Reader')", [])?;
                tx.execute("INSERT INTO tracking(manga,service,remote) VALUES(?,'anilist','2')", [tracked.0])?;
                Ok(())
            }).unwrap();
            books.rename("A", "tmp");
            for pair in folders.windows(2) {
                books.rename(pair[1], pair[0]);
            }
            books.rename("tmp", folders.last().unwrap());
            assert_eq!(books.twice(books.id).moved, (count * folders.len()) as u32);
            for (i, folder) in folders.iter().enumerate() {
                let j = (i + 1) % folders.len();
                let chapter = books.at(&format!("{folder}/v1.cbz"));
                let old = &originals[j];
                assert_eq!(
                    (chapter.id, chapter.manga, chapter.progress),
                    (old.id, old.manga, 2)
                );
                assert_eq!(books.at(&format!("{folder}/v2.cbz")).manga, old.manga);
                assert_eq!(lib.manga(old.manga).unwrap().notes, folders[j]);
                assert_eq!(
                    lib.summary(old.manga).unwrap().unwrap().categories,
                    [folders[j]]
                );
            }
            assert_eq!(lib.manga(tracked).unwrap().rating, Some(90));
            let owner: i64 = books
                .app
                .database()
                .read(|db| {
                    Ok(
                        db.query_row("SELECT manga FROM tracking WHERE remote='2'", [], |row| {
                            row.get(0)
                        })?,
                    )
                })
                .unwrap();
            assert_eq!(owner, tracked.0);
        }
    }

    fn exchanges_between_drives_keep_both_reading_histories() {
        for away in [false, true] {
            let books = Books::new();
            let second = books.second_drive();
            let a = books.root.join("one.cbz");
            let b = books.root.with_extension("second").join("two.cbz");
            cbz(&a, 10);
            cbz(&b, 20);
            books.scan();
            books.twice(second);
            let first = books.read("one.cbz");
            let other = books.at(b.to_str().unwrap());
            let tmp = books.root.join("swap");
            fs::rename(&a, &tmp).unwrap();
            fs::rename(&b, &a).unwrap();
            fs::rename(&tmp, &b).unwrap();
            let elsewhere = books.root.with_extension("away");
            if away {
                fs::rename(&books.root, &elsewhere).unwrap();
                assert!(!books.app.library().check_root(books.id).unwrap());
            }
            books.twice(second);
            if away {
                fs::rename(&elsewhere, &books.root).unwrap();
            }
            books.twice(books.id);
            let (left, right) = if away { (other, first) } else { (first, other) };
            assert_eq!(books.at("one.cbz").id, left.id);
            assert_eq!(books.at(b.to_str().unwrap()).id, right.id);
            assert!(books.app.database().check().unwrap().ok);
        }
    }

    fn a_returning_drive_does_not_invalidate_unchanged_covers() {
        let books = Books::new();
        for n in 1..=252 {
            books.put(&format!("S/v{n}.cbz"), n);
        }
        books.scan();
        let manga = books.at("S/v1.cbz").manga;
        let lib = books.app.library();
        let revision = lib.manga(manga).unwrap().cover_revision;
        let away = books.root.with_extension("away");
        for _ in 0..2 {
            fs::rename(&books.root, &away).unwrap();
            assert!(!lib.check_root(books.id).unwrap());
            fs::rename(&away, &books.root).unwrap();
            let scan = books.twice(books.id);
            assert_eq!((scan.missing, scan.added), (0, 0));
            assert_eq!(lib.manga(manga).unwrap().cover_revision, revision);
        }
    }

    #[cfg(unix)]
    #[test]
    fn equal_document_names_keep_the_known_books_progress_when_forgetting_missing_files() {
        let drive = super::test_documents::provide();
        let mut books = Books::new();
        let root = PathBuf::from(super::test_documents::ROOT);
        let one = root.join("one.cbz");
        let two = root.join("two.cbz");
        for (path, color) in [(&one, 8), (&two, 20)] {
            let tmp = books._dir.path().join(path.file_name().unwrap());
            cbz(&tmp, color);
            drive
                .lock()
                .unwrap()
                .items
                .insert(path.clone(), Some(fs::read(tmp).unwrap()));
        }
        let chosen = root.clone();
        let checked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = checked.clone();
        drive.lock().unwrap().on_retain = Some(Box::new(move || {
            sumiya_files::Sweep::begin()
                .release(&chosen, false, move || {
                    done.store(true, std::sync::atomic::Ordering::SeqCst)
                })
                .unwrap();
        }));
        books
            .app
            .exec()
            .block_on(books.app.follow_folder(root.clone()))
            .unwrap();
        assert_eq!(drive.lock().unwrap().releases, 0);
        assert!(checked.load(std::sync::atomic::Ordering::SeqCst));
        books.id = books
            .app
            .library()
            .roots()
            .unwrap()
            .into_iter()
            .find(|r| r.path == root)
            .unwrap()
            .id;
        books.root = root;
        let old = books.read("one.cbz");
        drive.lock().unwrap().duplicate = Some(one.clone());
        books.app.close_books();
        let report = books.scan();
        let forgotten = books.app.library().forget_missing().unwrap();
        assert_eq!((forgotten, report.missing), (0, 0));
        assert!(report.failed.iter().any(|(path, _)| path == &one));
        drive.lock().unwrap().duplicate = None;
        books.scan();
        let current = books.at("one.cbz");
        assert_eq!((current.id, current.progress), (old.id, old.progress));
    }

    #[test]
    fn only_a_book_that_is_certainly_gone_can_be_forgotten() {
        let forget = |books: &Books| books.app.library().forget_missing().unwrap();
        let books = Books::new();
        books.put("S/v1.cbz", 10);
        books.put("S/v2.cbz", 20);
        books.scan();
        let read = books.read("S/v1.cbz");
        // The place of a drive that is not mounted.
        let away = books.root.with_extension("away");
        fs::rename(&books.root, &away).unwrap();
        fs::create_dir(&books.root).unwrap();
        assert_eq!(books.scan().missing, 2);
        assert_eq!(forget(&books), 0);
        fs::remove_dir(&books.root).unwrap();
        fs::rename(&away, &books.root).unwrap();
        assert_eq!(books.scan().missing, 0);
        assert_eq!(books.at("S/v1.cbz").id, read.id);
        // Renamed, and unreadable for now.
        let content = fs::read(books.root.join("S/v1.cbz")).unwrap();
        books.rename("S/v1.cbz", "T/v1.cbz");
        let new = books.root.join("T/v1.cbz");
        fs::write(&new, vec![0; content.len()]).unwrap();
        for _ in 0..2 {
            let scan = books.scan();
            assert_eq!((scan.failed.len(), scan.missing), (1, 1));
            assert_eq!(forget(&books), 0);
        }
        fs::write(&new, &content).unwrap();
        assert_eq!(books.scan().moved, 1);
        assert_eq!(books.at("T/v1.cbz").id, read.id);
        // Another damaged book says nothing about a deleted one.
        fs::write(books.root.join("bad.cbz"), b"not an archive").unwrap();
        fs::remove_file(&new).unwrap();
        let scan = books.scan();
        assert_eq!((scan.failed.len(), scan.missing), (1, 1));
        assert_eq!(forget(&books), 1);
        #[cfg(unix)]
        {
            let drive = books.root.with_extension("drive");
            let link = books.root.join("Link");
            fs::create_dir(&drive).unwrap();
            cbz(&drive.join("v1.cbz"), 30);
            std::os::unix::fs::symlink(&drive, &link).unwrap();
            assert_eq!(books.scan().added, 1);
            fs::rename(&drive, &away).unwrap();
            assert_eq!(books.scan().missing, 1);
            assert_eq!(forget(&books), 0);
            fs::remove_file(link).unwrap();
            assert_eq!(books.scan().missing, 1);
            assert_eq!(forget(&books), 1);
        }
    }

    #[test]
    fn histories_follow_their_books_when_a_volume_is_deleted_meanwhile() {
        for target in ["Aold", "B"] {
            let books = Books::new();
            let lib = books.app.library();
            for (i, folder) in ["A", "B"].iter().enumerate() {
                for n in 1..=3 {
                    books.put(&format!("{folder}/v{n}.cbz"), (10 * i + n) as u8);
                }
            }
            books.scan();
            let (a, b) = (books.read("A/v2.cbz"), books.read("B/v1.cbz"));
            lib.set_notes(a.manga, "A").unwrap();
            lib.set_notes(b.manga, "B").unwrap();
            fs::remove_file(books.root.join("A/v1.cbz")).unwrap();
            books.rename("A", "tmp");
            books.rename("B", "A");
            books.rename("tmp", target);
            assert_eq!(books.twice(books.id).moved, 5);
            let second = books.at(&format!("{target}/v2.cbz"));
            assert_eq!((second.id, second.manga), (a.id, a.manga));
            let first = books.at("A/v1.cbz");
            assert_eq!((first.id, first.manga), (b.id, b.manga));
            assert_eq!(lib.manga(a.manga).unwrap().notes, "A");
            assert_eq!(lib.manga(b.manga).unwrap().notes, "B");
        }
        // Volumes move up into the place of a deleted one, and a new one comes first.
        for noticed in [false, true] {
            let books = Books::new();
            let name = |n: u8| format!("S/v{n}.cbz");
            for n in 1..=4 {
                books.put(&name(n), 10 * n);
            }
            books.scan();
            let old: Vec<_> = (1..=3).map(|n| books.read(&name(n)).id).collect();
            fs::remove_file(books.root.join(name(4))).unwrap();
            if noticed {
                books.twice(books.id);
            }
            for n in (1..=3).rev() {
                books.rename(&name(n), &name(n + 1));
            }
            books.put(&name(1), 90);
            let scan = books.twice(books.id);
            assert_eq!((scan.moved, scan.added), (3, 1));
            assert_eq!(books.at(&name(1)).progress, 0);
            let now: Vec<_> = (2..=4).map(|n| books.at(&name(n)).id).collect();
            assert_eq!(now, old);
        }
        // Of two equal books one is replaced and the other renamed.
        let books = Books::new();
        books.put("A/v1.cbz", 10);
        fs::create_dir(books.root.join("K")).unwrap();
        fs::copy(books.root.join("A/v1.cbz"), books.root.join("K/v1.cbz")).unwrap();
        books.scan();
        let (a, k) = (books.read("A/v1.cbz"), books.read("K/v1.cbz"));
        books.put("A/v1.cbz", 60);
        books.rename("K/v1.cbz", "K/v9.cbz");
        books.twice(books.id);
        assert_eq!(books.at("A/v1.cbz").id, a.id);
        assert_eq!(books.at("K/v9.cbz").id, k.id);
    }

    #[test]
    fn a_replacement_after_a_scan_without_the_book_refreshes_the_cover() {
        let books = Books::new();
        books.put("S/v1.cbz", 10);
        books.scan();
        let manga = books.at("S/v1.cbz").manga;
        let revision = || books.app.library().manga(manga).unwrap().cover_revision;
        let initial = revision();
        fs::remove_file(books.root.join("S/v1.cbz")).unwrap();
        assert_eq!(books.twice(books.id).missing, 1);
        assert_eq!(revision(), initial);
        books.put("S/v1.cbz", 90);
        books.twice(books.id);
        assert_eq!(revision(), initial + 1);
    }

    #[test]
    fn exchanging_or_shifting_series_with_a_missing_book_keeps_both_titles() {
        for (exchange, extra) in [(true, false), (true, true), (false, true)] {
            let books = Books::new();
            let lib = books.app.library();
            let second = if exchange { "B" } else { "Title HQ" };
            let first = if exchange { "A" } else { "Title" };
            let target = if exchange { "B" } else { "Title old" };
            for (i, title) in [first, second].iter().enumerate() {
                let count = if i == 0 || extra { 3 } else { 2 };
                for n in 1..=count {
                    books.put(&format!("{title}/v{n}.cbz"), (10 * i + n) as u8);
                }
            }
            books.scan();
            let missing = if exchange { "A/v3.cbz" } else { "Title/v1.cbz" };
            let lost = books.read(missing);
            let other = books.read(&format!("{second}/v2.cbz"));
            lib.set_rating(&[other.manga], Some(90)).unwrap();
            fs::remove_file(books.root.join(missing)).unwrap();
            assert_eq!(books.twice(books.id).missing, 1);
            books.rename(first, "tmp");
            books.rename(second, first);
            books.rename("tmp", target);
            let scan = books.twice(books.id);
            assert_eq!((scan.moved, scan.missing), (4 + u32::from(extra), 1));
            assert_eq!(books.at(&format!("{target}/v2.cbz")).manga, lost.manga);
            assert_eq!(books.at(&format!("{first}/v2.cbz")).id, other.id);
            let still_missing = lib.chapter(lost.id).unwrap();
            assert!(!still_missing.offline && still_missing.progress == 2);
            assert_eq!(lib.manga(other.manga).unwrap().rating, Some(90));
            assert_eq!(lib.roots().unwrap()[0].books, 5 + u32::from(extra));
            if !extra {
                books.put(missing, 90);
                books.twice(books.id);
                assert_eq!(books.at(missing).progress, 0);
                assert_eq!(books.at(missing).manga, other.manga);
            }
            let returned = if exchange {
                "B/v3.cbz"
            } else {
                "Title old/v1.cbz"
            };
            books.put(returned, if exchange { 3 } else { 1 });
            books.twice(books.id);
            assert_eq!(books.at(returned).id, lost.id);
            assert!(books.app.database().check().unwrap().ok);
        }
    }

    #[test]
    fn a_failed_second_check_keeps_the_error_that_names_the_folder() {
        let books = Books::new();
        fs::remove_dir(&books.root).unwrap();
        fs::write(&books.root, b"not a directory").unwrap();
        let error = books
            .app
            .scan_now(books.id, &Ctl::new(Priority::Visible))
            .unwrap_err();
        assert_eq!(error.message_key(), "error-library-unreachable");
        assert!(
            error
                .args()
                .contains(&("path", books.root.display().to_string()))
        );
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

    #[cfg(unix)]
    #[test]
    fn unreadable_file_names_are_reported_and_disabled_folders_are_left_alone() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let dir = tempfile::tempdir().unwrap();
        let books = dir.path().join("Books");
        std::fs::create_dir(&books).unwrap();
        let invalid = books.join(OsStr::from_bytes(b"\x83e.cbz"));
        cbz(&invalid, 20);
        let app = App::open(Paths::single(dir.path().join("data"))).unwrap();
        app.exec().block_on(async {
            let scan = app.follow_folder(books.clone()).await.unwrap();
            assert_eq!(scan.skipped, 1);
            assert_eq!(scan.failed[0].0, invalid);
            let id = app.library().roots().unwrap()[0].id;
            app.set_root_enabled(id, false).await.unwrap();
            cbz(&books.join("new.cbz"), 10);
            let ctl = Ctl::new(Priority::Visible);
            assert_eq!(app.scan_folder(id, &ctl).await.unwrap().added, 0);
            app.set_root_enabled(id, true).await.unwrap();
            assert_eq!(app.library().roots().unwrap()[0].books, 1);
            assert_eq!(app.scan_folder(id, &ctl).await.unwrap().added, 0);
            app.unfollow_folder(id, true).await.unwrap();
            assert!(app.library().roots().unwrap().is_empty());
        });
        app.shutdown();
    }

    #[test]
    fn a_queued_folder_scan_can_be_cancelled_before_its_turn() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(Paths::single(dir.path().join("data"))).unwrap();
        app.exec().block_on(async {
            let _turn = app.0.scanning.lock().await;
            let ctl = Ctl::new(Priority::Adjacent);
            let scan = app.scan_folder(sumiya_core::RootId(1), &ctl);
            tokio::pin!(scan);
            tokio::select! {
                biased;
                _ = &mut scan => panic!("a second scan started"),
                () = std::future::ready(()) => ctl.cancel.cancel(),
            }
            let error = tokio::time::timeout(std::time::Duration::from_secs(2), scan)
                .await
                .unwrap()
                .unwrap_err();
            assert!(error.is_cancelled());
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
            app.close_books();
            assert!(app.measure_chapter(first, 3, &ctl).await.is_ok());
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
