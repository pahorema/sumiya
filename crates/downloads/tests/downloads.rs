//! The whole service against a source made of code.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use sumiya_core::{
    ChapterId, Ctl, DownloadState, Error, ErrorKind, Event, Feed, Field, MangaId, PageArrival,
    PageId, Paths, Priority, Result, Settings, SourceChapter, SourceDetails, SourceGateway,
    SourceId, SourceInfo, SourceManga, SourcePage,
};
use sumiya_database::Database;
use sumiya_downloads::{
    Control, Downloads, Export, Hold, PageData, PageProcessor, Pick, Place, Target,
};
use sumiya_exec::{Exec, ExecConfig};
use sumiya_reader::Book;

fn picture(chapter: &str, page: u32) -> Vec<u8> {
    let shade = chapter.bytes().map(u32::from).sum::<u32>();
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_fn(40, 60, |x, y| {
        image::Rgb([
            (shade + page * 13) as u8,
            (x * 5) as u8,
            (y * 3 + page) as u8,
        ])
    })
    .write_to(&mut out, image::ImageFormat::Png)
    .unwrap();
    out.into_inner()
}

/// Failures to act out, by chapter and page.
#[derive(Clone)]
enum Trouble {
    /// Fails this many times, then works.
    Error(ErrorKind, u32),
    /// The page is cut half way this many times.
    Cut(u32),
}
struct Site {
    pages: Mutex<HashMap<String, u32>>,
    delay: Mutex<Duration>,
    trouble: Mutex<HashMap<(String, u32), Trouble>>,
    /// Every page sent, in order.
    sent: Mutex<Vec<(String, u32)>>,
    requests: AtomicU32,
    busy: Mutex<HashMap<SourceId, (u32, u32)>>,
}
impl Site {
    fn sent(&self, chapter: &str) -> Vec<u32> {
        let sent = self.sent.lock().unwrap();
        sent.iter()
            .filter(|s| s.0 == chapter)
            .map(|s| s.1)
            .collect()
    }
    fn forget(&self) {
        self.sent.lock().unwrap().clear();
    }
}
#[async_trait::async_trait]
impl SourceGateway for Site {
    fn sources(&self) -> Result<Vec<SourceInfo>> {
        Ok(Vec::new())
    }
    async fn list(&self, _: SourceId, _: &Feed, _: u32, _: &Ctl) -> Result<SourcePage> {
        Err(Error::new(ErrorKind::Unsupported, "not needed here"))
    }
    async fn details(&self, _: SourceId, _: &SourceManga, _: &Ctl) -> Result<SourceDetails> {
        Err(Error::new(ErrorKind::Unsupported, "not needed here"))
    }
    async fn pages(
        &self,
        source: SourceId,
        chapter: &SourceChapter,
        first: u32,
        limit: u32,
        dir: &Path,
        arrival: &(dyn Fn(PageArrival) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<u32> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        {
            let mut busy = self.busy.lock().unwrap();
            let b = busy.entry(source).or_default();
            b.0 += 1;
            b.1 = b.1.max(b.0);
        }
        let work = async {
            let total = *self
                .pages
                .lock()
                .unwrap()
                .get(&chapter.url)
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such chapter"))?;
            arrival(PageArrival::Count(total));
            for index in first..total.min(first + limit) {
                let delay = *self.delay.lock().unwrap();
                tokio::select! {
                    () = tokio::time::sleep(delay) => {}
                    () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
                }
                let mut raw = picture(&chapter.url, index);
                let key = (chapter.url.clone(), index);
                let mut trouble = self.trouble.lock().unwrap();
                match trouble.get_mut(&key) {
                    Some(Trouble::Error(kind, left)) if *left > 0 => {
                        *left -= 1;
                        return Err(Error::new(*kind, "acted out"));
                    }
                    Some(Trouble::Cut(left)) if *left > 0 => {
                        *left -= 1;
                        raw.truncate(raw.len() / 2);
                    }
                    _ => {}
                }
                drop(trouble);
                self.sent.lock().unwrap().push(key);
                std::fs::write(dir.join(format!("{index}.img")), &raw)?;
                arrival(PageArrival::Page {
                    index,
                    bytes: raw.len() as u64,
                });
            }
            Ok(total)
        };
        let result = work.await;
        self.busy.lock().unwrap().get_mut(&source).unwrap().0 -= 1;
        result
    }
    async fn cover(&self, _: SourceId, _: &str, _: &Ctl) -> Result<Vec<u8>> {
        Err(Error::new(ErrorKind::Unsupported, "not needed here"))
    }
    async fn filters(&self, _: SourceId, _: &Ctl) -> Result<Vec<Field>> {
        Err(Error::new(ErrorKind::Unsupported, "not needed here"))
    }
}

struct World {
    dir: tempfile::TempDir,
    exec: Exec,
    db: Database,
    paths: Paths,
    site: Arc<Site>,
    settings: Arc<Mutex<Settings>>,
    downloads: Downloads,
}
impl Drop for World {
    fn drop(&mut self) {
        self.exec.shutdown(Duration::from_secs(5));
    }
}
impl World {
    /// Title 1 ("Alfa: uno", source 41) with chapters 1 to 4 of 10 pages, oldest first,
    /// and title 2 (source 42) with chapter 5 of 3 pages.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::single(dir.path().join("profile"));
        let db = Database::open(&paths.database()).unwrap();
        db.write(|tx| {
            tx.execute_batch(
                "INSERT INTO repo(id,url,fingerprint,validators,catalog) VALUES(1,'https://example.org','k','{}','{}');
                 INSERT INTO install(package,repo,version,hash,classes,sources) VALUES('a',1,1,'h','c','[]'),('b',1,1,'h2','c','[]');
                 INSERT INTO source(id,package,name,language) VALUES(41,'a','Fonte','it'),(42,'b','Altra','en');
                 INSERT INTO manga(id,package,source,url,title,author,genres,favorite) VALUES
                    (1,'a',41,'/a','Alfa: uno','Rossi','[\"Azione\"]',1),(2,'b',42,'/b','Beta',NULL,'[]',1);
                 INSERT INTO chapter(id,manga,url,title,position,number,volume) VALUES
                    (1,1,'a1','Capitolo 1',3,1,1),(2,1,'a2','Capitolo 2',2,2,1),(3,1,'a3','Capitolo 3',1,3,2),
                    (4,1,'a4','Capitolo 4',0,4,NULL),(5,2,'b1','Chapter 1',0,1,NULL);",
            )?;
            Ok(())
        })
        .unwrap();
        let site = Arc::new(Site {
            pages: Mutex::new(
                [("a1", 10), ("a2", 10), ("a3", 10), ("a4", 10), ("b1", 3)]
                    .map(|(k, v)| (k.to_owned(), v))
                    .into(),
            ),
            delay: Mutex::new(Duration::from_millis(2)),
            trouble: Mutex::default(),
            sent: Mutex::default(),
            requests: AtomicU32::new(0),
            busy: Mutex::default(),
        });
        let exec = Exec::new(ExecConfig {
            async_threads: 2,
            cpu_threads: 2,
            disk_threads: 4,
        })
        .unwrap();
        let settings = Arc::new(Mutex::new(Settings::default()));
        let shared = settings.clone();
        let downloads = Downloads::new(
            exec.clone(),
            db.clone(),
            paths.clone(),
            site.clone(),
            Arc::new(move || Arc::new(shared.lock().unwrap().clone())),
        );
        Self {
            dir,
            exec,
            db,
            paths,
            site,
            settings,
            downloads,
        }
    }
    fn set(&self, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings.lock().unwrap());
        self.downloads.nudge();
    }
    fn run<T>(&self, work: impl Future<Output = T>) -> T {
        self.exec.block_on(async {
            tokio::time::timeout(Duration::from_secs(40), work)
                .await
                .expect("took too long")
        })
    }
    async fn state(&self, chapter: i64) -> Option<DownloadState> {
        let rows = self.downloads.list().await.unwrap();
        rows.iter()
            .find(|r| r.chapter.0 == chapter)
            .map(|r| r.state)
    }
    async fn until(&self, chapter: i64, wanted: DownloadState) {
        while self.state(chapter).await != Some(wanted) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    fn chapter(&self, id: i64) -> (bool, i64, Option<String>, Option<u32>) {
        self.db
            .read(|c| {
                Ok(c.query_row(
                    "SELECT offline,bytes,location,pages FROM chapter WHERE id=?",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?)
            })
            .unwrap()
    }
    fn sql(&self, text: &str) {
        self.db
            .write(|tx| {
                tx.execute_batch(text)?;
                Ok(())
            })
            .unwrap();
    }
    fn files(&self, id: i64) -> usize {
        std::fs::read_dir(self.paths.chapter(ChapterId(id))).map_or(0, |d| d.count())
    }
}
fn ctl() -> Ctl {
    Ctl::new(Priority::Visible)
}
fn chapters(ids: &[i64]) -> Vec<ChapterId> {
    ids.iter().map(|n| ChapterId(*n)).collect()
}

#[path = "../../files/tests/common/mod.rs"]
mod documents;

fn drive() -> std::sync::MutexGuard<'static, Arc<Mutex<documents::Drive>>> {
    static DRIVE: std::sync::LazyLock<Mutex<Arc<Mutex<documents::Drive>>>> =
        std::sync::LazyLock::new(|| Mutex::new(documents::provide()));
    let drive = DRIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut empty = documents::Drive::default();
    empty.items.insert(documents::ROOT.into(), None);
    *drive.lock().unwrap() = empty;
    drive
}

#[test]
fn an_archive_too_large_for_the_remaining_space_does_not_block_smaller_chapters() {
    let drive = drive();
    let w = World::new();
    w.set(|s| {
        s.downloads.folder = Some(documents::ROOT.into());
        s.downloads.workers = 1;
    });
    // The compressed first page alone exceeds the space above the reserve.
    let mut random = image::RgbImage::new(192, 192);
    let mut seed = 43_u32;
    for byte in random.as_mut() {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *byte = (seed >> 24) as u8;
    }
    let id = ChapterId(1);
    std::fs::create_dir_all(w.paths.chapter(id)).unwrap();
    random
        .save_with_format(w.paths.page(id, 0), image::ImageFormat::Png)
        .unwrap();
    w.sql("UPDATE chapter SET pages=1 WHERE id=1");
    drive.lock().unwrap().free = Some((512 << 20) + (32 << 10));
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[1, 5]), false).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), w.until(5, DownloadState::Done))
            .await
            .unwrap();
        let jobs = w.downloads.list().await.unwrap();
        let failed = jobs.iter().find(|row| row.chapter == id).unwrap();
        assert_eq!(failed.state, DownloadState::Failed);
        assert!(
            failed
                .error
                .as_deref()
                .unwrap()
                .starts_with("error-download-space\n")
        );
        assert_eq!(failed.attempts, 1);
        assert!(w.paths.page(id, 0).is_file());
        assert_eq!(w.downloads.progress().await.unwrap().hold, None);
    });
}

#[test]
fn an_old_upload_failure_does_not_block_the_new_download_folder() {
    let drive = drive();
    let w = World::new();
    w.set(|s| {
        s.downloads.folder = Some(documents::ROOT.into());
        s.downloads.name_pattern = "{chapter}".into();
        s.downloads.workers = 1;
    });
    let next = PathBuf::from("/documents/next/Other");
    drive.lock().unwrap().items.insert(next.clone(), None);
    let folder = next.clone();
    let settings = w.settings.clone();
    let state = Arc::clone(&drive);
    drive.lock().unwrap().on_create = Some(Box::new(move || {
        settings.lock().unwrap().downloads.folder = Some(folder);
        state.lock().unwrap().away_root = Some(documents::ROOT.into());
    }));
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[1, 5]), false).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), w.until(5, DownloadState::Done))
            .await
            .unwrap();
        assert!(
            w.downloads
                .chapter_place(ChapterId(5))
                .await
                .unwrap()
                .starts_with(next)
        );
        assert_eq!(w.downloads.progress().await.unwrap().hold, None);
    });
}

#[test]
fn cancelling_an_upload_does_not_hold_the_next_chapter() {
    let drive = drive();
    let w = World::new();
    w.set(|s| {
        s.downloads.folder = Some(documents::ROOT.into());
        s.downloads.name_pattern = "{chapter}".into();
        s.downloads.workers = 2;
        s.downloads.per_source = 2;
    });
    let started = Arc::new(tokio::sync::Notify::new());
    let signal = started.clone();
    let (release, blocked) = std::sync::mpsc::channel();
    drive.lock().unwrap().on_create = Some(Box::new(move || {
        signal.notify_one();
        blocked.recv_timeout(Duration::from_secs(3)).unwrap();
    }));
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[5]), false).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), started.notified())
            .await
            .unwrap();
        let next = Arc::new(tokio::sync::Notify::new());
        let uploading = next.clone();
        let (go, waiting) = std::sync::mpsc::channel();
        drive.lock().unwrap().on_open = Some(Box::new(move || {
            uploading.notify_one();
            waiting.recv_timeout(Duration::from_secs(6)).unwrap();
        }));
        w.downloads.now(chapters(&[1]), false).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), next.notified())
            .await
            .unwrap();
        w.downloads
            .control(Target::Chapters(chapters(&[5])), Control::Pause)
            .await
            .unwrap();
        release.send(()).unwrap();
        // Another job can be claimed only after the cancelled upload has settled.
        w.downloads.now(chapters(&[2]), false).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while w.state(2).await != Some(DownloadState::Done) {
                assert_ne!(
                    w.downloads.progress().await.unwrap().hold,
                    Some(Hold::Folder)
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        go.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(3), w.until(1, DownloadState::Done))
            .await
            .unwrap();
        assert_eq!(w.state(5).await, Some(DownloadState::Paused));
        assert!(w.downloads.progress().await.unwrap().hold.is_none());
        assert_eq!(w.site.sent("a1"), (0..10).collect::<Vec<_>>());
    });
}

#[test]
fn a_lost_source_does_not_stop_a_move_from_other_sources() {
    let drive = drive();
    let w = World::new();
    w.set(|s| s.downloads.folder = Some(documents::ROOT.into()));
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[1, 2, 3]), false).await.unwrap();
        for n in 1..=3 {
            w.until(n, DownloadState::Done).await;
        }
        w.sql("UPDATE chapter SET location='/documents/lost/Card/book.cbz' WHERE id=2");
        drive.lock().unwrap().away_root = Some("/documents/lost/Card".into());
        w.set(|s| s.downloads.folder = None);
        let moved = w
            .downloads
            .relocate(&Target::Chapters(chapters(&[1, 2, 3])), None, &ctl(), None)
            .await
            .unwrap();
        assert_eq!(
            (moved.moved, moved.failed.len(), moved.failed[0].0),
            (2, 1, ChapterId(2))
        );
        assert!(w.chapter(2).0 && w.chapter(2).2.is_some());
        assert!(w.files(1) > 0 && w.files(3) > 0);
        w.sql("UPDATE chapter SET progress=3 WHERE id=2");
        let (bytes, deleted, away) = w.downloads.delete_available(chapters(&[2])).await.unwrap();
        assert_eq!((bytes, deleted, away.len()), (0, 0, 1));
        assert!(w.chapter(2).0);
        let missing = PathBuf::from(w.chapter(2).2.unwrap());
        drive
            .lock()
            .unwrap()
            .items
            .insert(missing.clone(), Some(b"still there".to_vec()));
        assert_eq!(w.downloads.forget_unavailable(away).await.unwrap(), 1);
        assert!(!w.chapter(2).0 && w.chapter(2).2.is_none());
        assert_eq!(
            drive.lock().unwrap().items[&missing].as_deref(),
            Some(b"still there".as_slice())
        );
        let progress =
            w.db.read(|db| {
                Ok(
                    db.query_row("SELECT progress FROM chapter WHERE id=2", [], |r| {
                        r.get::<_, i64>(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(progress, 3);
    });
}

#[test]
fn documents_wait_when_away_and_keep_whole_chapters_across_moves() {
    let drive = drive();
    let w = World::new();
    let root = PathBuf::from(documents::ROOT);
    let chapter = ChapterId(5);
    w.set(|s| s.downloads.folder = Some(root.clone()));
    drive.lock().unwrap().absent = true;
    w.downloads.start();
    w.run(async {
        w.downloads.now(vec![chapter], false).await.unwrap();
        let downloads = &w.downloads;
        let wait_for = |hold| async move {
            while downloads.progress().await.unwrap().hold != Some(hold) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        wait_for(Hold::Folder).await;
        {
            let mut provider = drive.lock().unwrap();
            provider.absent = false;
            provider.free = Some(1024);
        }
        w.downloads.nudge();
        wait_for(Hold::Space).await;
        assert_eq!(w.site.requests.load(Ordering::SeqCst), 0);
        {
            let mut provider = drive.lock().unwrap();
            provider.free = None;
            provider.slow = true;
        }
        w.downloads.nudge();
        w.until(5, DownloadState::Done).await;
        let outside = w.downloads.chapter_place(chapter).await.unwrap();
        assert!(outside.starts_with(&root) && outside.extension().unwrap() == "cbz");
        let PageData::Bytes(page) = w.downloads.page(chapter, 1, &ctl()).await.unwrap() else {
            panic!()
        };
        assert_eq!(page, picture("b1", 1));
        let opened = drive.lock().unwrap().opens;
        let PageData::Bytes(page) = w.downloads.page(chapter, 2, &ctl()).await.unwrap() else {
            panic!()
        };
        assert_eq!(page, picture("b1", 2));
        assert_eq!(drive.lock().unwrap().opens, opened);
        drive.lock().unwrap().absent = true;
        assert_eq!(
            w.downloads
                .verify(chapter, &ctl())
                .await
                .unwrap_err()
                .message_key(),
            "error-download-place"
        );
        assert!(w.downloads.delete(&[chapter]).await.is_err());
        assert!(w.chapter(5).0);
        drive.lock().unwrap().absent = false;
        w.set(|s| s.downloads.folder = None);
        // Losing a NORMAL-mode WAL commit after unlinking the archive leaves no book.
        w.sql(
            "CREATE TEMP TRIGGER durable_move BEFORE UPDATE OF location ON chapter
            WHEN old.location IS NOT NULL AND new.location IS NULL
            AND (SELECT synchronous FROM pragma_synchronous)<2
            BEGIN SELECT raise(ABORT, 'unsafe move'); END",
        );
        let back = w
            .downloads
            .relocate(&Target::All, Some(root.clone()), &ctl(), None)
            .await
            .unwrap();
        assert_eq!(back.moved, 1);
        assert!(!sumiya_files::exists(&outside).unwrap());
        assert_eq!(
            std::fs::read(w.paths.page(chapter, 1)).unwrap(),
            picture("b1", 1)
        );
        w.set(|s| s.downloads.folder = Some(root.clone()));
        drive.lock().unwrap().truncate = true;
        let failed = w
            .downloads
            .relocate(&Target::All, None, &ctl(), None)
            .await
            .unwrap();
        assert_eq!(failed.failed[0].0, chapter);
        assert!(w.chapter(5).2.is_none());
        assert_eq!(w.files(5), 3);
        drive.lock().unwrap().truncate = false;
        let interrupted = ctl();
        let cancel = interrupted.cancel.clone();
        drive.lock().unwrap().on_rename = Some(Box::new(move || cancel.cancel()));
        assert_eq!(
            w.downloads
                .relocate(&Target::All, None, &interrupted, None)
                .await
                .unwrap()
                .moved,
            1
        );
        assert_eq!(w.files(5), 0);
        assert!(
            w.downloads
                .verify(chapter, &ctl())
                .await
                .unwrap()
                .is_sound()
        );
        let provider = sumiya_files::documents(&outside).unwrap();
        w.sql("DROP TRIGGER durable_move");
        // Kill or disconnect during the two renames. A check, not just startup,
        // must be able to put the chapter back.
        w.db.set("downloads/repair/5", &outside).unwrap();
        let pending = sumiya_files::Pending::bytes(&outside, b"replacement").unwrap();
        drive.lock().unwrap().interrupted = true;
        assert!(pending.replace().is_err());
        drive.lock().unwrap().absent = false;
        drive.lock().unwrap().interrupted = false;
        assert!(provider.meta(&outside).is_err());
        assert!(
            w.downloads
                .verify(chapter, &ctl())
                .await
                .unwrap()
                .is_sound()
        );
        // A provider can finish after the timeout, even after a first recovery pass.
        drive.lock().unwrap().delay_rename = true;
        assert!(w.downloads.delete(&[chapter]).await.is_err());
        w.downloads.reconcile().await.unwrap();
        let (source, staged) = drive.lock().unwrap().pending.take().unwrap();
        provider.rename(&source, &staged).unwrap();
        assert!(
            w.downloads
                .verify(chapter, &ctl())
                .await
                .unwrap()
                .is_sound()
        );
        assert!(sumiya_files::exists(&outside).unwrap());
        assert!(!sumiya_files::exists(&staged).unwrap());
        w.set(|s| s.downloads.folder = None);
        w.downloads.delete(&[chapter]).await.unwrap();
        assert!(!sumiya_files::exists(&outside).unwrap());
        tokio::time::timeout(Duration::from_secs(1), w.downloads.retired_folder())
            .await
            .unwrap();
        w.downloads.now(chapters(&[1, 2]), false).await.unwrap();
        w.until(1, DownloadState::Done).await;
        w.until(2, DownloadState::Done).await;
        w.set(|s| s.downloads.folder = Some(root.clone()));
        let moving = ctl();
        let stop = moving.cancel.clone();
        let after_first = Arc::new(move |done, _| {
            if done == 1 {
                stop.cancel();
            }
        });
        let result = w
            .downloads
            .relocate(&Target::All, None, &moving, Some(after_first))
            .await;
        assert!(result.unwrap_err().is_cancelled());
        let left = [w.chapter(1).2, w.chapter(2).2];
        assert_eq!(left.iter().flatten().count(), 1);
        assert_eq!(w.downloads.remaining_move().await.unwrap().0, 1);
        let resumed = w
            .downloads
            .relocate(&Target::All, None, &ctl(), None)
            .await
            .unwrap();
        assert_eq!((resumed.skipped, resumed.moved), (1, 1));
        assert_eq!(w.downloads.remaining_move().await.unwrap(), (0, 0));
        for id in chapters(&[1, 2]) {
            assert!(w.downloads.verify(id, &ctl()).await.unwrap().is_sound());
        }
        // Ten chapters, with just the middle book removed through the file manager.
        w.sql(
            "INSERT INTO chapter(id,manga,url,title,position,pages,offline,location)
            SELECT 50+value, 1, 'extra'||value, 'Extra '||value, 50+value, 10, 1,
            '/documents/b8ec/Drive/Extra '||value||'.cbz' FROM json_each('[1,2,3,4,5,6,7,8,9,10]')",
        );
        let copy = w.downloads.chapter_place(ChapterId(1)).await.unwrap();
        {
            let mut d = drive.lock().unwrap();
            let bytes = d.items[&copy].clone();
            for n in 1..=10 {
                if n != 5 {
                    d.items
                        .insert(root.join(format!("Extra {n}.cbz")), bytes.clone());
                }
            }
        }
        w.set(|s| s.downloads.folder = None);
        let ids = (51..=60).map(ChapterId).collect();
        let report = w
            .downloads
            .relocate(&Target::Chapters(ids), Some(root.clone()), &ctl(), None)
            .await
            .unwrap();
        assert_eq!(
            (report.moved, report.failed.len(), report.failed[0].0),
            (9, 1, ChapterId(55))
        );
        assert_eq!(
            w.downloads
                .verify(ChapterId(55), &ctl())
                .await
                .unwrap()
                .missing,
            (0..10).collect::<Vec<_>>()
        );
        assert_eq!(
            w.downloads
                .page(ChapterId(55), 0, &ctl())
                .await
                .unwrap_err()
                .message_key(),
            "error-book-missing"
        );
        w.downloads.delete(&[ChapterId(55)]).await.unwrap();
        assert!(!w.chapter(55).0 && w.chapter(55).2.is_none());
        // An upload timeout on an available drive consumes an attempt. A missing
        // drive instead pauses the queue, as at the beginning of this test.
        w.set(|s| s.downloads.folder = Some(root.clone()));
        drive.lock().unwrap().delay_rename = true;
        w.downloads.now(chapters(&[3]), false).await.unwrap();
        loop {
            let jobs = w.downloads.list().await.unwrap();
            let job = jobs.iter().find(|job| job.chapter == ChapterId(3)).unwrap();
            if job.attempts > 0 || w.downloads.progress().await.unwrap().hold.is_some() {
                assert_eq!((job.state, job.attempts), (DownloadState::Queued, 1));
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
}

#[test]
fn a_chapter_from_queue_to_disk() {
    let w = World::new();
    let events = w.exec.bus().subscribe(None);
    w.downloads.start();
    w.run(async {
        w.downloads
            .enqueue(Pick::Title(MangaId(1)), Place::Bottom, false)
            .await
            .unwrap();
        w.downloads.now(chapters(&[5]), false).await.unwrap();
        for id in 1..=5 {
            w.until(id, DownloadState::Done).await;
        }
    });
    let (offline, bytes, location, pages) = w.chapter(1);
    assert_eq!((offline, location, pages), (true, None, Some(10)));
    let expected: usize = (0..10).map(|n| picture("a1", n).len()).sum();
    assert_eq!(bytes as usize, expected);
    assert_eq!(
        std::fs::read(w.paths.page(ChapterId(1), 3)).unwrap(),
        picture("a1", 3)
    );
    // Every page travelled once, one request at a time for each source.
    assert_eq!(w.site.sent("a1"), (0..10).collect::<Vec<_>>());
    assert_eq!(w.site.busy.lock().unwrap()[&SourceId(41)].1, 1);
    let all = events.drain();
    assert!(all.iter().any(
        |e| matches!(e, Event::Download(p) if p.state == DownloadState::Done && p.completed == 10)
    ));
    assert!(
        all.iter()
            .any(|e| *e == Event::Chapters(MangaId(2), chapters(&[5])))
    );
    let usage = w.run(w.downloads.usage()).unwrap();
    assert_eq!((usage.chapters, usage.titles[0].manga), (5, MangaId(1)));
    assert_eq!(
        (usage.sources[0].name.as_str(), usage.sources[0].chapters),
        ("Fonte", 4)
    );
    assert!(usage.free.is_some_and(|f| f > 0));
}

#[test]
fn an_interruption_keeps_the_pages() {
    let w = World::new();
    *w.site.delay.lock().unwrap() = Duration::from_millis(60);
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[1]), false).await.unwrap();
        while w.files(1) < 4 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        w.downloads
            .control(Target::All, Control::Pause)
            .await
            .unwrap();
        w.until(1, DownloadState::Paused).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    });
    let kept = w.files(1);
    assert!((4..9).contains(&kept), "{kept}");
    assert!(!w.chapter(1).0);
    let before = w.site.sent("a1").len();
    w.run(async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(w.site.sent("a1").len(), before);
        *w.site.delay.lock().unwrap() = Duration::ZERO;
        w.downloads
            .control(Target::All, Control::Resume)
            .await
            .unwrap();
        w.until(1, DownloadState::Done).await;
    });
    // Pages already here were not asked for again.
    let sent = w.site.sent("a1");
    for page in 0..kept as u32 {
        assert_eq!(
            sent.iter().filter(|p| **p == page).count(),
            1,
            "page {page}"
        );
    }
    assert!(w.chapter(1).0);
}

#[test]
fn errors_retry_and_broken_pages_are_refused() {
    let w = World::new();
    {
        let mut trouble = w.site.trouble.lock().unwrap();
        trouble.insert(("a1".into(), 9), Trouble::Cut(1));
        // A picture published broken: the same bytes every time.
        trouble.insert(("a2".into(), 0), Trouble::Cut(99));
        trouble.insert(("b1".into(), 1), Trouble::Error(ErrorKind::NotFound, 1));
    }
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[1, 2, 5]), false).await.unwrap();
        w.until(5, DownloadState::Failed).await;
        let rows = w.downloads.list().await.unwrap();
        let failed = rows.iter().find(|r| r.chapter.0 == 5).unwrap();
        assert!(
            failed
                .error
                .as_deref()
                .unwrap()
                .starts_with("error-not-found\n")
        );
        // Waits five seconds before the second attempt.
        w.until(1, DownloadState::Done).await;
        w.until(2, DownloadState::Done).await;
    });
    assert_eq!(
        std::fs::read(w.paths.page(ChapterId(1), 9)).unwrap(),
        picture("a1", 9)
    );
    let health = w.run(w.downloads.verify(ChapterId(2), &ctl())).unwrap();
    assert_eq!((health.pages, health.damaged), (10, vec![0]));
}

#[test]
fn verify_and_repair() {
    let w = World::new();
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[1]), false).await.unwrap();
        w.until(1, DownloadState::Done).await;
        assert!(
            w.downloads
                .verify(ChapterId(1), &ctl())
                .await
                .unwrap()
                .is_sound()
        );
        std::fs::remove_file(w.paths.page(ChapterId(1), 2)).unwrap();
        std::fs::write(w.paths.page(ChapterId(1), 3), b"not a picture").unwrap();
        std::fs::write(w.paths.page(ChapterId(1), 7), &picture("a1", 7)[..300]).unwrap();
        let mut cut = picture("a1", 8);
        cut.pop();
        std::fs::write(w.paths.page(ChapterId(1), 8), cut).unwrap();
        w.site.forget();
        let found = w.downloads.repair(ChapterId(1), &ctl()).await.unwrap();
        assert_eq!((found.missing, found.damaged), (vec![2], vec![3, 7, 8]));
        assert!(
            w.downloads
                .verify(ChapterId(1), &ctl())
                .await
                .unwrap()
                .is_sound()
        );
    });
    assert_eq!(w.site.sent("a1"), [2, 3, 7, 8]);
}

#[test]
fn failed_repair_keeps_originals_even_after_a_page_arrived() {
    let w = World::new();
    let chapter = ChapterId(5);
    w.sql("UPDATE chapter SET pages=3,offline=1 WHERE id=5");
    std::fs::create_dir_all(w.paths.chapter(chapter)).unwrap();
    let mut cut = picture("b1", 0);
    cut.truncate(cut.len() - 3);
    std::fs::write(w.paths.page(chapter, 0), &cut).unwrap();
    std::fs::write(w.paths.page(chapter, 1), picture("b1", 1)).unwrap();
    std::fs::write(w.paths.page(chapter, 2), b"last").unwrap();
    w.site
        .trouble
        .lock()
        .unwrap()
        .insert(("b1".into(), 2), Trouble::Error(ErrorKind::NotFound, 1));
    let error = w.run(w.downloads.repair(chapter, &ctl())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(w.site.sent("b1"), [0]);
    assert_eq!(std::fs::read(w.paths.page(chapter, 0)).unwrap(), cut);
    assert_eq!(std::fs::read(w.paths.page(chapter, 2)).unwrap(), b"last");
    // A repeat of the very same truncation is never a successful repair.
    w.site
        .trouble
        .lock()
        .unwrap()
        .insert(("b1".into(), 0), Trouble::Cut(2));
    for _ in 0..2 {
        let error = w.run(w.downloads.repair(chapter, &ctl())).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Corrupt);
        assert_eq!(std::fs::read(w.paths.page(chapter, 0)).unwrap(), cut);
    }
    w.site.forget();
    w.set(|s| s.network.offline = true);
    let error = w.run(w.downloads.repair(chapter, &ctl())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Offline);
    assert!(w.site.sent("b1").is_empty());
}

#[test]
fn folder_repair_preserves_other_files_and_ignores_stale_work() {
    let w = World::new();
    let chapter = ChapterId(5);
    let folder = w.dir.path().join("books");
    w.set(|s| {
        s.downloads.folder = Some(folder);
        s.downloads.as_cbz = false;
    });
    w.downloads.start();
    w.run(async {
        w.downloads.now(vec![chapter], false).await.unwrap();
        w.until(5, DownloadState::Done).await;
        let dir = PathBuf::from(w.chapter(5).2.unwrap());
        std::fs::remove_file(dir.join("0002.png")).unwrap();
        std::fs::write(dir.join("0002.jpg"), b"cut").unwrap();
        for name in ["notes.txt", "0001.draft.png", "0099.png"] {
            std::fs::write(dir.join(name), b"mine").unwrap();
        }
        // A previous attempt left a readable, but different, page in the profile.
        std::fs::create_dir_all(w.paths.chapter(chapter)).unwrap();
        std::fs::write(w.paths.page(chapter, 1), picture("old", 1)).unwrap();
        w.site.forget();
        let found = w.downloads.repair(chapter, &ctl()).await.unwrap();
        assert!(found.missing.is_empty());
        assert_eq!(found.damaged, [1]);
        assert_eq!(w.site.sent("b1"), [1]);
        assert!(!dir.join("0002.jpg").exists());
        assert_eq!(
            std::fs::read(dir.join("0002.png")).unwrap(),
            picture("b1", 1)
        );
        assert!(
            w.downloads
                .verify(chapter, &ctl())
                .await
                .unwrap()
                .is_sound()
        );
        assert_eq!(
            w.downloads
                .page(chapter, 2, &ctl())
                .await
                .unwrap()
                .read()
                .unwrap(),
            picture("b1", 2)
        );
        w.downloads.delete(&[chapter]).await.unwrap();
        for name in ["notes.txt", "0001.draft.png", "0099.png"] {
            assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"mine");
        }
    });
}

#[test]
fn repaired_cbz_replaces_the_open_copy() {
    let w = World::new();
    let chapter = ChapterId(5);
    let path = w.dir.path().join("old.cbz");
    let mut cut = picture("b1", 1);
    cut.truncate(cut.len() / 2);
    let pages = [picture("b1", 0), cut.clone(), picture("b1", 2)].map(|p| Ok(p.into()));
    sumiya_reader::write_cbz(&path, pages, None, false, &ctl()).unwrap();
    w.db.write(|tx| {
        tx.execute(
            "UPDATE chapter SET offline=1,pages=3,location=? WHERE id=5",
            [path.to_string_lossy().as_ref()],
        )?;
        Ok(())
    })
    .unwrap();
    w.run(async {
        let before = w.downloads.page(chapter, 1, &ctl()).await.unwrap();
        assert_eq!(before.read().unwrap(), cut);
        let found = w.downloads.repair(chapter, &ctl()).await.unwrap();
        assert_eq!(found.damaged, [1]);
        assert_eq!(w.site.sent("b1"), [1]);
        for n in 0..3 {
            let after = w.downloads.page(chapter, n, &ctl()).await.unwrap();
            assert_eq!(after.read().unwrap(), picture("b1", n));
        }
    });
}

#[test]
fn a_move_does_not_discard_extra_pictures_from_a_cbz() {
    let w = World::new();
    let path = w.dir.path().join("edited.cbz");
    let pages = [picture("b1", 0), picture("extra", 0)].map(|p| Ok(p.into()));
    sumiya_reader::write_cbz(&path, pages, None, false, &ctl()).unwrap();
    w.db.write(|tx| {
        tx.execute(
            "UPDATE chapter SET offline=1,pages=1,location=? WHERE id=5",
            [path.to_string_lossy().as_ref()],
        )?;
        Ok(())
    })
    .unwrap();
    let report = w
        .run(w.downloads.relocate(&Target::All, None, &ctl(), None))
        .unwrap();
    assert_eq!(report.failed[0].1.kind(), ErrorKind::Conflict);
    assert_eq!(w.chapter(5).2.unwrap(), path.to_string_lossy());
    assert_eq!(
        Book::open(&path).unwrap().page(1, &ctl()).unwrap(),
        picture("extra", 0)
    );
}

#[test]
fn a_cut_page_cannot_be_exported_or_moved() {
    let w = World::new();
    let chapter = ChapterId(5);
    w.sql("UPDATE chapter SET pages=1,offline=1 WHERE id=5");
    std::fs::create_dir_all(w.paths.chapter(chapter)).unwrap();
    let mut cut = picture("b1", 0);
    cut.pop();
    std::fs::write(w.paths.page(chapter, 0), &cut).unwrap();
    let file = w.dir.path().join("export.cbz");
    let out = w.dir.path().join("external");
    w.run(async {
        let error = w
            .downloads
            .export_chapter(chapter, file.clone(), None, &ctl())
            .await
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Corrupt);
        assert!(!file.exists());
        for as_cbz in [true, false] {
            w.set(|s| {
                s.downloads.folder = Some(out.clone());
                s.downloads.as_cbz = as_cbz;
            });
            let report = w
                .downloads
                .relocate(&Target::All, None, &ctl(), None)
                .await
                .unwrap();
            assert_eq!(report.moved, 0);
            assert_eq!(report.failed[0].1.kind(), ErrorKind::Corrupt);
            assert_eq!(w.chapter(5).2, None);
            assert_eq!(std::fs::read(w.paths.page(chapter, 0)).unwrap(), cut);
        }
    });
}

#[test]
fn the_reader_gets_pages_and_shares_them_with_the_queue() {
    let w = World::new();
    *w.site.delay.lock().unwrap() = Duration::from_millis(30);
    w.run(async {
        let lease = w.downloads.open(ChapterId(1));
        let (a, b) = (ctl(), Ctl::new(Priority::Adjacent));
        let start = std::time::Instant::now();
        let (first, second) = tokio::join!(w.downloads.page(ChapterId(1), 0, &a), async {
            while w.site.requests.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            w.downloads.page(ChapterId(1), 1, &b).await
        });
        // The second waited for the request the first had started.
        assert_eq!(w.site.requests.load(Ordering::SeqCst), 1);
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(first.unwrap().read().unwrap(), picture("a1", 0));
        assert_eq!(second.unwrap().read().unwrap(), picture("a1", 1));
        // The rest of the group arrives by itself.
        while w.files(1) < 4 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Forwards again, then a jump back: the page wanted comes first.
        w.downloads.page(ChapterId(1), 8, &a).await.unwrap();
        w.site.forget();
        w.downloads.page(ChapterId(1), 6, &a).await.unwrap();
        // Page 9 may still be on its way behind page 8.
        let first = w.site.sent("a1").into_iter().find(|p| *p != 9);
        assert_eq!(first, Some(6));
        assert_eq!(w.downloads.length(ChapterId(1), &a).await.unwrap(), 10);
        let e = w.downloads.page(ChapterId(1), 10, &a).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::NotFound);
        drop(lease);
        // Reading online saves nothing for good, but counts what it keeps.
        while w.downloads.online_usage().await.unwrap().0 == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!w.chapter(1).0);
        // Offline: what is here still opens, the rest says why not.
        tokio::time::sleep(Duration::from_millis(200)).await;
        w.set(|s| s.network.offline = true);
        assert!(w.downloads.page(ChapterId(1), 0, &a).await.is_ok());
        let e = w.downloads.page(ChapterId(2), 0, &a).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Offline);
        w.set(|s| s.network.offline = false);
        // The queue asks only for what reading has not brought.
        let here = w.files(1);
        w.site.forget();
        w.downloads.start();
        w.downloads.now(chapters(&[1]), false).await.unwrap();
        w.until(1, DownloadState::Done).await;
        assert_eq!(w.site.sent("a1").len(), 10 - here);
        assert_eq!(w.downloads.online_usage().await.unwrap(), (0, 0));
    });
}

#[test]
fn closing_a_chapter_stops_what_was_asked_ahead() {
    let w = World::new();
    *w.site.delay.lock().unwrap() = Duration::from_millis(80);
    w.run(async {
        let lease = w.downloads.open(ChapterId(1));
        w.downloads.page(ChapterId(1), 0, &ctl()).await.unwrap();
        drop(lease);
        tokio::time::sleep(Duration::from_millis(500)).await;
    });
    assert!(w.site.sent("a1").len() <= 2, "{:?}", w.site.sent("a1"));
}

#[test]
fn a_replaced_chapter_does_not_mix_with_the_old_one() {
    let w = World::new();
    w.run(async {
        w.downloads.page(ChapterId(1), 0, &ctl()).await.unwrap();
        while w.files(1) < 4 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        w.site.pages.lock().unwrap().insert("a1".into(), 6);
        w.downloads.page(ChapterId(1), 5, &ctl()).await.unwrap();
        assert_eq!(w.chapter(1).3, Some(6));
        w.downloads.start();
        w.downloads.now(chapters(&[1]), false).await.unwrap();
        w.until(1, DownloadState::Done).await;
    });
    assert_eq!(w.files(1), 6);
}

#[test]
fn trimming_spares_what_is_open_or_queued() {
    let w = World::new();
    w.run(async {
        for id in 1..=4 {
            w.downloads.page(ChapterId(id), 0, &ctl()).await.unwrap();
        }
        while w.downloads.online_usage().await.unwrap().0 < 4 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        w.sql("UPDATE cache_entry SET used=100-key;");
        w.downloads
            .enqueue(Pick::Chapters(chapters(&[4])), Place::Bottom, false)
            .await
            .unwrap();
        let _open = w.downloads.open(ChapterId(3));
        w.downloads.trim_online(0).await.unwrap();
    });
    assert_eq!((w.files(1), w.files(2)), (0, 0));
    assert!(w.files(3) > 0 && w.files(4) > 0);
}

#[test]
fn chapters_in_the_readers_own_folder() {
    let w = World::new();
    // Windows may give the temporary folder by its short name, and files are kept under the
    // long one.
    let root = w.dir.path().canonicalize().unwrap();
    let root = root.to_string_lossy();
    let folder = PathBuf::from(root.trim_start_matches(r"\\?\")).join("I miei manga");
    w.set(|s| {
        s.downloads.folder = Some(folder.clone());
        s.downloads.as_cbz = true;
        s.downloads.name_pattern = "{source}/{title}/{chapter}".into();
    });
    w.downloads.start();
    let c = ChapterId(1);
    w.run(async {
        w.downloads.now(chapters(&[1]), false).await.unwrap();
        w.until(1, DownloadState::Done).await;
        let path = PathBuf::from(w.chapter(1).2.unwrap());
        assert_eq!(
            path,
            folder
                .join("Fonte")
                .join("Alfa꞉ uno")
                .join("Capitolo 1.cbz")
        );
        // The profile keeps no second copy.
        assert_eq!(w.files(1), 0);
        let book = Book::open(&path).unwrap();
        assert_eq!(book.len(), 10);
        let info = book.info().unwrap();
        assert_eq!(
            (info.series.as_deref(), info.number.as_deref(), info.volume),
            (Some("Alfa: uno"), Some("1"), Some(1))
        );
        assert_eq!(
            (info.writer.as_deref(), &info.genres[..]),
            (Some("Rossi"), &["Azione".to_owned()][..])
        );
        drop(book);
        let page = w.downloads.page(c, 4, &ctl()).await.unwrap();
        assert!(matches!(&page, PageData::Bytes(raw) if *raw == picture("a1", 4)));

        // The same chapter as a folder of pictures.
        w.set(|s| s.downloads.as_cbz = false);
        let report = w
            .downloads
            .relocate(&Target::All, Some(folder.clone()), &ctl(), None)
            .await
            .unwrap();
        assert_eq!(
            (report.moved, report.skipped, report.failed.len()),
            (1, 0, 0)
        );
        assert!(!path.exists());
        let place = PathBuf::from(w.chapter(1).2.unwrap());
        assert!(place.join("0005.png").is_file() && place.join("ComicInfo.xml").is_file());
        assert!(w.downloads.verify(c, &ctl()).await.unwrap().is_sound());

        // A page lost and one damaged come back into the same folder.
        std::fs::remove_file(place.join("0003.png")).unwrap();
        std::fs::write(place.join("0007.png"), b"xx").unwrap();
        w.site.forget();
        let found = w.downloads.repair(c, &ctl()).await.unwrap();
        assert_eq!((found.missing, found.damaged), (vec![2], vec![6]));
        assert_eq!(w.site.sent("a1"), [2, 6]);
        assert!(w.downloads.verify(c, &ctl()).await.unwrap().is_sound());
        assert_eq!(w.chapter(1).2.unwrap(), place.to_string_lossy());

        // Back into the profile, then gone. Files that are not ours stay.
        std::fs::write(place.parent().unwrap().join("appunti.txt"), b"miei").unwrap();
        w.set(|s| s.downloads.folder = None);
        w.downloads
            .relocate(
                &Target::Title(MangaId(1)),
                Some(folder.clone()),
                &ctl(),
                None,
            )
            .await
            .unwrap();
        assert!(!place.exists() && place.parent().unwrap().join("appunti.txt").exists());
        assert_eq!((w.files(1), w.chapter(1).2), (10, None));
        assert!(w.downloads.verify(c, &ctl()).await.unwrap().is_sound());
        let freed = w.downloads.delete(&chapters(&[1])).await.unwrap();
        assert!(freed > 0);
        assert_eq!((w.files(1), w.chapter(1).0), (0, false));
    });
}

#[cfg(unix)]
#[test]
fn a_move_stays_successful_when_the_old_copy_cannot_be_removed() {
    let w = World::new();
    let original = w.dir.path().join("original");
    std::fs::create_dir(&original).unwrap();
    std::fs::write(original.join("0001.png"), picture("b1", 0)).unwrap();
    let link = w.dir.path().join("book");
    std::os::unix::fs::symlink(&original, &link).unwrap();
    w.db.write(|tx| {
        tx.execute(
            "UPDATE chapter SET offline=1,pages=1,location=? WHERE id=5",
            [link.to_string_lossy().as_ref()],
        )?;
        Ok(())
    })
    .unwrap();
    let report = w
        .run(w.downloads.relocate(&Target::All, None, &ctl(), None))
        .unwrap();
    assert_eq!((report.moved, report.failed.len()), (1, 0));
    assert!(w.chapter(5).2.is_none());
    assert!(original.join("0001.png").exists());
    assert!(
        w.run(w.downloads.verify(ChapterId(5), &ctl()))
            .unwrap()
            .is_sound()
    );
}

#[test]
fn one_obstructed_series_does_not_stop_a_desktop_move() {
    let w = World::new();
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[1, 5]), false).await.unwrap();
        w.until(1, DownloadState::Done).await;
        w.until(5, DownloadState::Done).await;
        let folder = w.dir.path().join("library");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("Alfa꞉ uno"), b"mine").unwrap();
        w.set(|s| {
            s.downloads.folder = Some(folder.clone());
            s.downloads.name_pattern = "{title}/{chapter}".into();
            s.downloads.as_cbz = true;
        });
        let report = w
            .downloads
            .relocate(&Target::Chapters(chapters(&[1, 5])), None, &ctl(), None)
            .await
            .unwrap();
        assert_eq!((report.failed[0].0, report.moved), (ChapterId(1), 1));
        assert!(w.chapter(1).2.is_none() && w.chapter(5).2.is_some());
        assert_eq!(std::fs::read(folder.join("Alfa꞉ uno")).unwrap(), b"mine");
    });
}

#[test]
fn moving_saved_chapters_removes_only_empty_folders_below_the_old_root() {
    let w = World::new();
    let old = w.dir.path().join("old");
    w.set(|s| {
        s.downloads.folder = Some(old.clone());
        s.downloads.name_pattern = "{source}/{title}/{chapter}".into();
        s.downloads.as_cbz = true;
    });
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[5]), false).await.unwrap();
        w.until(5, DownloadState::Done).await;
        w.set(|s| s.downloads.folder = Some(w.dir.path().join("new")));
        let report = w
            .downloads
            .relocate(&Target::All, Some(old.clone()), &ctl(), None)
            .await
            .unwrap();
        assert_eq!(report.moved, 1);
        assert!(std::fs::read_dir(old).unwrap().next().is_none());
        assert!(
            w.downloads
                .verify(ChapterId(5), &ctl())
                .await
                .unwrap()
                .is_sound()
        );
    });
}

#[test]
fn two_chapters_with_one_name_and_a_missing_disk() {
    let w = World::new();
    let folder = w.dir.path().join("out");
    w.sql("UPDATE chapter SET title='Extra' WHERE id IN (1,2);");
    w.set(|s| {
        s.downloads.folder = Some(folder.clone());
        s.downloads.as_cbz = true;
    });
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[1, 2]), false).await.unwrap();
        w.until(1, DownloadState::Done).await;
        w.until(2, DownloadState::Done).await;
        assert!(folder.join("Alfa꞉ uno/Extra.cbz").is_file());
        assert!(folder.join("Alfa꞉ uno/Extra (2).cbz").is_file());
        std::fs::rename(&folder, w.dir.path().join("unplugged")).unwrap();
        let e = w.downloads.page(ChapterId(1), 0, &ctl()).await.unwrap_err();
        assert_eq!(e.message_key(), "error-download-place");
        // The chapter is gone from here, and can be fetched again.
        let found = w.downloads.repair(ChapterId(1), &ctl()).await.unwrap();
        assert_eq!(found.missing.len(), 10);
        assert!(w.downloads.page(ChapterId(1), 0, &ctl()).await.is_ok());
    });
}

#[test]
fn exports() {
    let w = World::new();
    w.downloads.start();
    let out = w.dir.path().join("export");
    w.run(async {
        w.downloads
            .now(chapters(&[1, 2, 3, 5]), false)
            .await
            .unwrap();
        for id in [1, 2, 3, 5] {
            w.until(id, DownloadState::Done).await;
        }
        let job = |targets, per_volume, pages| Export {
            targets,
            folder: out.clone(),
            per_volume,
            pages,
        };
        let steps = Arc::new(AtomicU32::new(0));
        let count = steps.clone();
        let report = w
            .downloads
            .export(
                job(vec![Target::Title(MangaId(1))], true, None),
                &ctl(),
                Some(Arc::new(move |done, _| count.store(done, Ordering::SeqCst))),
            )
            .await
            .unwrap();
        assert_eq!((report.files.len(), report.failed.len()), (2, 0));
        assert_eq!(steps.load(Ordering::SeqCst), 2);
        let first = Book::open(&report.files[0]).unwrap();
        assert!(report.files[0].ends_with("Alfa꞉ uno v01.cbz"));
        assert_eq!(first.len(), 20);
        assert_eq!(first.page(10, &ctl()).unwrap(), picture("a2", 0));
        let marks: Vec<_> = first
            .info()
            .unwrap()
            .pages
            .iter()
            .filter(|p| !p.bookmark.is_empty())
            .map(|p| (p.image, p.bookmark.clone()))
            .collect();
        assert_eq!(
            marks,
            [(0, "Capitolo 1".to_owned()), (10, "Capitolo 2".to_owned())]
        );
        drop(first);

        // Enhanced pages come from the caller. An existing file is never replaced.
        let supplier: sumiya_downloads::PageSupplier = Arc::new(|page: PageId, _| {
            Box::pin(async move { Ok(PageData::Bytes(picture("grande", page.index).into())) })
        });
        for name in ["Chapter 1.cbz", "Chapter 1 (2).cbz"] {
            let report = w
                .downloads
                .export(
                    job(
                        vec![Target::Chapters(chapters(&[5, 4]))],
                        false,
                        Some(supplier.clone()),
                    ),
                    &ctl(),
                    None,
                )
                .await
                .unwrap();
            assert_eq!(report.skipped, 1);
            assert!(report.files[0].ends_with(name), "{:?}", report.files);
            let book = Book::open(&report.files[0]).unwrap();
            assert_eq!(book.page(2, &ctl()).unwrap(), picture("grande", 2));
        }
        // One lost page fails the file instead of leaving a hole in it.
        std::fs::remove_file(w.paths.page(ChapterId(3), 5)).unwrap();
        w.set(|s| s.network.offline = true);
        let one = w.dir.path().join("three.cbz");
        let e = w
            .downloads
            .export_chapter(ChapterId(3), one.clone(), None, &ctl())
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Offline);
        assert!(!one.exists());
    });
}

fn make_old(path: &Path) {
    let mut open = std::fs::File::options();
    open.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        open.access_mode(0x100).custom_flags(0x0200_0000);
    }
    open.open(path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
        .unwrap();
}

#[test]
fn a_new_download_of_an_old_read_chapter_survives_expiry_after_clearing_the_queue() {
    let w = World::new();
    w.sql(
        "UPDATE chapter SET finished=1,modified=1000 WHERE id IN (1,2,3);
           UPDATE chapter SET visited=1 WHERE id=2;",
    );
    // No new page is needed for the first chapter. Its cached files are old.
    let cached = w.paths.chapter(ChapterId(1));
    std::fs::create_dir_all(&cached).unwrap();
    std::fs::write(cached.join("0.img"), picture("a1", 0)).unwrap();
    make_old(&cached);
    w.sql("UPDATE chapter SET pages=1 WHERE id=1;");
    w.downloads.start();
    w.run(async {
        for id in 1..=3 {
            w.set(|s| {
                s.downloads.folder = (id != 1).then(|| w.dir.path().join("books"));
                s.downloads.as_cbz = id == 2;
            });
            w.downloads.now(chapters(&[id]), false).await.unwrap();
            w.until(id, DownloadState::Done).await;
        }
        w.downloads
            .control(Target::All, Control::ClearDone)
            .await
            .unwrap();
        assert_eq!(w.downloads.expire(7).await.unwrap(), 0);
        for id in 1..=3 {
            let path = w.downloads.chapter_place(ChapterId(id)).await.unwrap();
            assert!(path.exists() && w.chapter(id).0);
            make_old(&path);
        }
        assert_eq!(w.downloads.expire(7).await.unwrap(), 3);
    });
}

#[test]
fn deletion_and_expiry_keep_a_blocked_book_and_notify_about_the_others() {
    for expire in [false, true] {
        let w = World::new();
        let blocked = w.dir.path().join("locked.cbz");
        let other = w.dir.path().join("other.cbz");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(&other, b"saved").unwrap();
        make_old(&other);
        w.db.write(|tx| {
            for (id, path) in [(1, &blocked), (2, &other)] {
                tx.execute(
                    "UPDATE chapter SET pages=1,offline=1,finished=1,visited=1,bytes=5,location=? WHERE id=?",
                    sumiya_database::params![path.to_string_lossy(), id],
                )?;
                tx.execute("INSERT INTO download(chapter,state) VALUES(?,'done')", [id])?;
            }
            Ok(())
        }).unwrap();
        let events = w.exec.bus().subscribe(None);
        if expire {
            w.run(w.downloads.expire(7)).unwrap_err();
        } else {
            w.run(w.downloads.delete(&chapters(&[1, 2]))).unwrap_err();
        }
        assert_eq!(
            w.chapter(1),
            (
                true,
                5,
                Some(blocked.to_string_lossy().into_owned()),
                Some(1)
            )
        );
        assert_eq!(w.run(w.state(1)), Some(DownloadState::Done));
        assert!(!w.chapter(2).0 && !other.exists());
        let changes = events.drain();
        assert!(changes.iter().any(|e| matches!(e, Event::Queue)));
        assert!(
            changes
                .iter()
                .any(|e| matches!(e, Event::Chapters(MangaId(1), ids) if ids == &[ChapterId(2)]))
        );
    }
}

#[test]
fn expiry_is_opt_in_and_respects_marks() {
    let w = World::new();
    w.sql(
        "UPDATE chapter SET pages=1,offline=1,finished=1,visited=1 WHERE id IN (1,2,3);
         UPDATE chapter SET bookmark=1 WHERE id=2; INSERT INTO page_mark(chapter,page) VALUES(3,0);
         UPDATE chapter SET pages=1,offline=1,finished=1,modified=1000 WHERE id=4;
         UPDATE chapter SET pages=1,offline=1,finished=1 WHERE id=5;
         UPDATE chapter SET modified=0 WHERE id=5;
         INSERT INTO manga(id,package,source,url,title) VALUES(9,'unbound/7',7,'u','U');
         INSERT INTO chapter(id,manga,url,position,pages,offline,finished,visited) VALUES(9,9,'u',0,1,1,1,1);",
    );
    for id in [1, 2, 3, 4, 5, 9] {
        let dir = w.paths.chapter(ChapterId(id));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("0.img"), picture("x", 0)).unwrap();
        std::fs::write(dir.join("note"), b"keep").unwrap();
        make_old(&dir);
    }
    w.run(async {
        w.downloads.after_finish(&[MangaId(1)]).await.unwrap();
        assert_eq!(w.files(1), 2);
        w.set(|s| s.downloads.remove_read_days = Some(7));
        w.downloads.after_finish(&[]).await.unwrap();
        assert_eq!(w.files(1), 2);
        w.downloads
            .after_finish(&[MangaId(1), MangaId(9)])
            .await
            .unwrap();
    });
    // The page is gone, whatever else was in the folder is not ours to delete.
    assert_eq!(w.files(1), 1);
    assert!(w.paths.chapter(ChapterId(1)).join("note").exists());
    // A bookmark, a marked page, a source that is no longer installed.
    assert_eq!((w.files(2), w.files(3), w.files(9)), (2, 2, 2));
    assert_eq!((w.files(4), w.files(5)), (1, 2));
    assert_eq!(w.run(w.downloads.expire(7)).unwrap(), 0);
}

#[test]
fn automatic_downloads() {
    let w = World::new();
    w.run(async {
        // Nothing is asked for unless the settings say so and the title is being read.
        assert_eq!(
            w.downloads
                .after_update(MangaId(1), chapters(&[4]))
                .await
                .unwrap(),
            0
        );
        w.set(|s| s.downloads.new_chapters = true);
        assert_eq!(
            w.downloads
                .after_update(MangaId(1), chapters(&[4]))
                .await
                .unwrap(),
            0
        );
        w.sql("UPDATE chapter SET finished=1,visited=9 WHERE id=1;");
        assert_eq!(w.downloads.reading_titles().await.unwrap(), [MangaId(1)]);
        assert_eq!(
            w.downloads
                .after_update(MangaId(1), chapters(&[4]))
                .await
                .unwrap(),
            1
        );
        w.set(|s| s.downloads.keep_ahead = 2);
        assert_eq!(w.downloads.after_finish(&[MangaId(1)]).await.unwrap(), 2);
        assert_eq!(w.downloads.after_finish(&[MangaId(1)]).await.unwrap(), 0);
        w.sql("UPDATE manga SET state=2 WHERE id=2;");
        assert_eq!(
            w.downloads
                .after_finish(&[MangaId(1), MangaId(2)])
                .await
                .unwrap(),
            1
        );
        assert_eq!(w.state(5).await, Some(DownloadState::Queued));
        // What the reader paused stays paused.
        w.downloads
            .control(Target::All, Control::Pause)
            .await
            .unwrap();
        assert_eq!(w.downloads.keep_ahead(MangaId(1)).await.unwrap(), 0);
        w.sql("UPDATE manga SET state=5 WHERE id=1; DELETE FROM download;");
        assert_eq!(w.downloads.reading_titles().await.unwrap(), [MangaId(2)]);
        assert_eq!(w.downloads.keep_ahead(MangaId(1)).await.unwrap(), 0);
    });
}

#[test]
fn a_hidden_window_leaves_only_the_queue_on_the_network() {
    let w = World::new();
    w.downloads.apply_hold(None, true);
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[1]), false).await.unwrap();
        let hidden = w.downloads.page(ChapterId(2), 0, &ctl()).await.unwrap_err();
        assert!(hidden.is_cancelled());
        w.until(1, DownloadState::Done).await;
        assert_eq!(w.site.sent("a1"), (0..10).collect::<Vec<_>>());
        assert!(w.site.sent("a2").is_empty());
        w.downloads.apply_hold(None, false);
        w.downloads.page(ChapterId(2), 0, &ctl()).await.unwrap();
        assert_eq!(w.site.sent("a2").first(), Some(&0));
    });
}

#[test]
fn a_reader_joining_a_queued_chapter_is_interrupted_not_missing() {
    let w = World::new();
    *w.site.delay.lock().unwrap() = Duration::from_secs(60);
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[1]), false).await.unwrap();
        while w.site.requests.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        w.downloads.apply_hold(None, true);
        let hidden = w.downloads.page(ChapterId(1), 0, &ctl()).await.unwrap_err();
        assert!(hidden.is_cancelled());
        assert_eq!(w.state(1).await, Some(DownloadState::Active));
        w.set(|s| s.network.offline = true);
        let hidden = w.downloads.page(ChapterId(2), 0, &ctl()).await.unwrap_err();
        assert!(hidden.is_cancelled());
    });
}

#[test]
fn holds_and_limits() {
    let w = World::new();
    w.downloads.start();
    w.run(async {
        w.downloads.hold(Some(Hold::Battery));
        w.downloads.now(chapters(&[5]), false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(w.state(5).await, Some(DownloadState::Queued));
        assert_eq!(
            w.downloads.progress().await.unwrap().hold,
            Some(Hold::Battery)
        );
        // "Start anyway".
        w.downloads.force();
        w.until(5, DownloadState::Done).await;
        w.downloads.hold(None);

        // Offline stops what is running and gives it back unharmed.
        *w.site.delay.lock().unwrap() = Duration::from_millis(50);
        w.downloads.now(chapters(&[1]), false).await.unwrap();
        while w.files(1) < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let live = w.downloads.progress().await.unwrap();
        assert_eq!(
            (live.chapters.len(), live.all.active, live.all.pages),
            (1, 1, 10)
        );
        w.set(|s| s.network.offline = true);
        w.until(1, DownloadState::Queued).await;
        assert_eq!(w.downloads.list().await.unwrap()[0].attempts, 0);
        w.set(|s| s.network.offline = false);
        w.until(1, DownloadState::Done).await;

        // Two seconds of allowance for everything: the second half has to wait.
        *w.site.delay.lock().unwrap() = Duration::ZERO;
        let bytes: usize = (0..10).map(|n| picture("a2", n).len()).sum();
        w.set(|s| s.downloads.bandwidth = (bytes / 1024 / 2) as u32);
        let start = std::time::Instant::now();
        w.downloads.now(chapters(&[2]), false).await.unwrap();
        w.until(2, DownloadState::Done).await;
        assert!(
            start.elapsed() > Duration::from_millis(900),
            "{:?}",
            start.elapsed()
        );
    });
}

#[test]
fn missing_or_failed_enhancement_still_leaves_the_original_chapter() {
    struct Broken;
    #[async_trait::async_trait]
    impl PageProcessor for Broken {
        async fn process(&self, _: PageId, _: PathBuf, _: &Ctl) -> Result<()> {
            Err(Error::new(ErrorKind::Gpu, "card unavailable"))
        }
    }
    let w = World::new();
    w.downloads.start();
    w.run(async {
        for chapter in [5, 1] {
            w.downloads.now(chapters(&[chapter]), true).await.unwrap();
            w.until(chapter, DownloadState::Done).await;
            assert!(
                w.downloads
                    .verify(ChapterId(chapter), &ctl())
                    .await
                    .unwrap()
                    .is_sound()
            );
            w.downloads.set_processor(Some(Arc::new(Broken)));
        }
    });
}

#[test]
fn enhancement_follows_the_download() {
    struct Count(AtomicU32);
    #[async_trait::async_trait]
    impl PageProcessor for Count {
        async fn process(&self, page: PageId, file: PathBuf, _: &Ctl) -> Result<()> {
            assert!(file.ends_with(format!("{}.img", page.index)));
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }
    let w = World::new();
    let count = Arc::new(Count(AtomicU32::new(0)));
    w.downloads.set_processor(Some(count.clone()));
    w.downloads.start();
    w.run(async {
        w.downloads.now(chapters(&[5]), true).await.unwrap();
        w.until(5, DownloadState::Done).await;
    });
    assert_eq!(count.0.load(Ordering::SeqCst), 3);
}

/// A page worth making smaller: soft shapes with some grain, as a PNG.
fn grainy(page: u32) -> Vec<u8> {
    let mut seed = page + 7;
    let mut out = std::io::Cursor::new(Vec::new());
    image::GrayImage::from_fn(200, 300, |x, y| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let wave = ((x as f32 * 0.05).sin() + (y as f32 * 0.04).cos()) * 50. + 128.;
        image::Luma([wave as u8 + (seed >> 29) as u8])
    })
    .write_to(&mut out, image::ImageFormat::Png)
    .unwrap();
    out.into_inner()
}

#[test]
fn pages_are_saved_in_the_chosen_format() {
    use sumiya_core::PageFormat;
    use sumiya_reader::{DecodeOptions, ImageFormat, decode};
    for (format, kind, outside) in [
        (PageFormat::Jpeg, ImageFormat::Jpeg, false),
        (PageFormat::Webp, ImageFormat::Webp, true),
        (PageFormat::Avif, ImageFormat::Avif, true),
        (PageFormat::Jxl, ImageFormat::Jxl, false),
        (PageFormat::Original, ImageFormat::Png, false),
    ] {
        let w = World::new();
        let folder = w.dir.path().join("books");
        w.set(|s| {
            s.downloads.format = format;
            s.downloads.as_cbz = true;
            s.downloads.folder = outside.then(|| folder.clone());
        });
        // Two pages are here from reading, the third comes from the site.
        let dir = w.paths.chapter(ChapterId(5));
        std::fs::create_dir_all(&dir).unwrap();
        for n in 0..2 {
            std::fs::write(dir.join(format!("{n}.img")), grainy(n)).unwrap();
        }
        w.sql("UPDATE chapter SET pages=3 WHERE id=5;");
        w.downloads.start();
        w.run(async {
            w.downloads.now(chapters(&[5]), false).await.unwrap();
            w.until(5, DownloadState::Done).await;
            let mut sum = 0;
            for n in 0..3 {
                let page = w.downloads.page(ChapterId(5), n, &ctl()).await.unwrap();
                let raw = match page {
                    PageData::File(path) => std::fs::read(path).unwrap(),
                    PageData::Bytes(raw) => raw.to_vec(),
                };
                sum += raw.len();
                let (sent, size) = if n < 2 {
                    assert_eq!(ImageFormat::sniff(&raw), Some(kind));
                    (grainy(n), (200, 300))
                } else {
                    (picture("b1", n), (40, 60))
                };
                assert!(raw.len() <= sent.len());
                assert!(raw == sent || format != PageFormat::Original);
                let shown = decode(&raw, &DecodeOptions::default()).unwrap();
                assert_eq!(shown.size(), size, "{format:?}");
            }
            assert_eq!(w.site.sent("b1"), [2]);
            let (offline, bytes, location, _) = w.chapter(5);
            assert!(offline && location.is_some() == outside);
            assert!(outside || bytes as usize == sum);
            let health = w.downloads.verify(ChapterId(5), &ctl()).await.unwrap();
            assert!(health.is_sound(), "{format:?}");
        });
    }
}

#[test]
fn saved_chapters_are_compressed_where_they_are() {
    use sumiya_core::PageFormat;
    use sumiya_reader::{DecodeOptions, ImageFormat, decode};
    let id = ChapterId(5);
    for (outside, as_cbz) in [(false, false), (true, false), (true, true)] {
        let w = World::new();
        let folder = w.dir.path().join("books");
        w.set(|s| {
            s.downloads.as_cbz = as_cbz;
            s.downloads.folder = outside.then(|| folder.clone());
        });
        let dir = w.paths.chapter(id);
        std::fs::create_dir_all(&dir).unwrap();
        for n in 0..3 {
            std::fs::write(dir.join(format!("{n}.img")), grainy(n)).unwrap();
        }
        w.sql("UPDATE chapter SET pages=3 WHERE id=5;");
        w.downloads.start();
        w.run(async {
            let page = async |n| match w.downloads.page(id, n, &ctl()).await.unwrap() {
                PageData::File(path) => std::fs::read(path).unwrap(),
                PageData::Bytes(raw) => raw.to_vec(),
            };
            w.downloads.now(chapters(&[5]), false).await.unwrap();
            w.until(5, DownloadState::Done).await;
            let before = w.chapter(5);
            assert_eq!(w.downloads.compress_saved(id, &ctl()).await.unwrap(), 0);
            w.set(|s| s.downloads.format = PageFormat::Webp);

            // Stopped, or without one of its pages, the chapter stays as it was.
            let stopped = ctl();
            stopped.cancel.cancel();
            let error = w.downloads.compress_saved(id, &stopped).await.unwrap_err();
            assert!(error.is_cancelled());
            if !outside {
                let away = w.dir.path().join("away");
                std::fs::rename(dir.join("1.img"), &away).unwrap();
                assert!(w.downloads.compress_saved(id, &ctl()).await.is_err());
                std::fs::rename(&away, dir.join("1.img")).unwrap();
            }
            for n in 0..3 {
                assert!(page(n).await == grainy(n));
            }
            assert_eq!(w.chapter(5), before);

            let freed = w.downloads.compress_saved(id, &ctl()).await.unwrap();
            let after = w.chapter(5);
            assert!(freed > 0 && after.1 < before.1);
            assert!(as_cbz || (before.1 - after.1) as u64 == freed);
            assert_eq!((after.0, &after.2, after.3), (true, &before.2, Some(3)));
            for n in 0..3 {
                let raw = page(n).await;
                assert_eq!(ImageFormat::sniff(&raw), Some(ImageFormat::Webp));
                let shown = decode(&raw, &DecodeOptions::default()).unwrap();
                assert_eq!(shown.size(), (200, 300));
            }
            assert!(w.downloads.verify(id, &ctl()).await.unwrap().is_sound());
            // Three pages and their description, without the old ones beside them.
            if outside && !as_cbz {
                let place = PathBuf::from(after.2.unwrap());
                assert_eq!(std::fs::read_dir(place).unwrap().count(), 4);
            }
            assert_eq!(w.downloads.compress_saved(id, &ctl()).await.unwrap(), 0);
        });
        assert!(
            std::fs::read_dir(w.paths.temp())
                .unwrap()
                .flatten()
                .all(|e| { !e.file_name().to_string_lossy().starts_with("pages-") })
        );
    }
}

#[test]
fn leftovers_are_counted_or_removed() {
    let w = World::new();
    for (id, pages) in [(1, 2), (2, 1), (77, 1)] {
        let dir = w.paths.chapter(ChapterId(id));
        std::fs::create_dir_all(&dir).unwrap();
        for n in 0..pages {
            std::fs::write(dir.join(format!("{n}.img")), picture("x", n)).unwrap();
        }
    }
    w.sql("UPDATE chapter SET offline=1,pages=1 WHERE id=2;");
    let tmp = w.paths.temp();
    let external = w.dir.path().join("saved");
    let book = external.join(".sumiya-123456.part");
    std::fs::create_dir_all(&book).unwrap();
    std::fs::write(book.join("0001.png"), b"keep").unwrap();
    std::fs::create_dir_all(&tmp).unwrap();
    w.db.write(|tx| {
        tx.execute(
            "UPDATE chapter SET offline=1,pages=1,location=? WHERE id=3",
            [external.join("book.cbz").to_string_lossy().as_ref()],
        )?;
        tx.execute(
            "UPDATE chapter SET offline=1,pages=1,location=? WHERE id=4",
            [book.to_string_lossy().as_ref()],
        )?;
        Ok(())
    })
    .unwrap();
    let stale = [
        w.paths.chapter(ChapterId(1)).join(".sumiya-abc123"),
        external.join(".sumiya-def456.part"),
        external.join(".sumiya-qrs899.part"),
        tmp.join("pages-123"),
        tmp.join(".tmp456"),
    ];
    let fresh = external.join(".sumiya-abcdef.part");
    let other = external.join(".sumiya-not-mine.part");
    for file in [&fresh, &other, &stale[2], &stale[4]] {
        std::fs::write(file, b"file").unwrap();
    }
    for folder in [&stale[0], &stale[1], &stale[3]] {
        std::fs::create_dir(folder).unwrap();
        std::fs::write(folder.join("0.img"), b"page").unwrap();
    }
    std::fs::write(stale[1].join("0001.png"), b"page").unwrap();
    for path in stale.iter().chain([&other, &book]) {
        make_old(path);
    }
    w.run(async {
        w.downloads.reconcile().await.unwrap();
        assert!(stale.iter().all(|p| !p.exists()));
        assert!(fresh.exists() && other.exists());
        assert!(book.join("0001.png").exists());
        assert_eq!(w.downloads.online_usage().await.unwrap().0, 1);
    });
    assert_eq!(w.chapter(2).1 as usize, picture("x", 0).len());
    assert_eq!((w.files(1), w.files(77)), (2, 0));
}
