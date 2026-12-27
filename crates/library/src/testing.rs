//! What the tests of this crate share.
use crate::{FieldEdit, Library, Mark, row};
use std::time::{Duration, Instant};
use sumiya_core::{
    ContentKind, Event, MangaId, PackageName, Paths, Publication, ReadingState, Settings,
    SourceChapter, SourceDetails, SourceHealth, SourceId, SourceInfo, SourceManga,
};
use sumiya_database::{Database, params};
use sumiya_exec::{Exec, ExecConfig, Subscription};

pub struct Fixture {
    pub lib: Library,
    pub exec: Exec,
    events: Subscription,
    _dir: tempfile::TempDir,
}

pub fn info(id: i64, language: &str) -> SourceInfo {
    SourceInfo {
        id: SourceId(id),
        package: PackageName(format!("pkg{id}")),
        name: format!("Source {id}"),
        language: language.into(),
        version: 1,
        configurable: false,
        latest: true,
        favorite: false,
        enabled: true,
        order: 0,
        health: SourceHealth::default(),
    }
}
pub fn item(url: &str, title: &str) -> SourceManga {
    SourceManga {
        url: url.into(),
        title: title.into(),
        ..SourceManga::default()
    }
}
pub fn chapter(url: &str, title: &str, number: f64) -> SourceChapter {
    SourceChapter {
        url: url.into(),
        title: title.into(),
        number,
        ..SourceChapter::default()
    }
}

impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::single(dir.path());
        let db = Database::open(&paths.database()).unwrap();
        let exec = Exec::new(ExecConfig {
            async_threads: 2,
            cpu_threads: 2,
            disk_threads: 2,
        })
        .unwrap();
        db.write(|tx| {
            tx.execute("INSERT INTO repo(id,url,fingerprint,validators,catalog) VALUES(1,'https://example.org','f','{}','{}')", [])?;
            for (id, language) in [(7, "en"), (8, "it"), (9, "ja")] {
                let s = info(id, language);
                tx.execute(
                    "INSERT INTO install(package,repo,version,hash,classes,sources) VALUES(?,1,1,'h','c','[]')",
                    [s.package.as_str()],
                )?;
                tx.execute(
                    "INSERT INTO source(id,package,name,language) VALUES(?,?,?,?)",
                    params![id, s.package.as_str(), s.name, language],
                )?;
            }
            Ok(())
        })
        .unwrap();
        let events = exec.bus().subscribe(None);
        Self {
            lib: Library::new(db, exec.clone(), paths),
            exec,
            events,
            _dir: dir,
        }
    }
    /// What was announced since the last call.
    pub fn events(&self) -> Vec<Event> {
        self.events.drain()
    }
    pub fn settings(&self, change: impl FnOnce(&mut Settings)) {
        let mut s = self.lib.database().settings().unwrap();
        change(&mut s);
        self.lib.database().save_settings(&s).unwrap();
        self.exec.emit(Event::Settings);
    }
    /// The first matching write rolls back; later ones can go through.
    pub fn fail_once(&self, action: &str) {
        use std::sync::atomic::{AtomicBool, Ordering};
        use sumiya_database::rusqlite::functions::FunctionFlags;
        self.lib
            .database()
            .write(|tx| {
                let first = AtomicBool::new(true);
                tx.create_scalar_function("first_try", 0, FunctionFlags::SQLITE_UTF8, move |_| {
                    Ok(first.swap(false, Ordering::Relaxed))
                })?;
                tx.execute_batch(&format!(
                    "CREATE TEMP TRIGGER fail_once BEFORE {action}
                     WHEN first_try() BEGIN SELECT raise(ABORT,'busy'); END"
                ))?;
                Ok(())
            })
            .unwrap();
    }
    pub fn wait(&self, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(20), "took too long");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    pub fn all(&self) -> Vec<MangaId> {
        self.lib
            .database()
            .read(|db| {
                row::collect(db, "SELECT id FROM manga ORDER BY id", [], |r| {
                    r.get(0).map(MangaId)
                })
            })
            .unwrap()
    }

    /// A title of the library with these chapter numbers, newest first.
    pub fn title(&self, chapters: &[&str]) -> MangaId {
        self.title_at("/t", "T", chapters)
    }
    pub fn title_at(&self, url: &str, title: &str, chapters: &[&str]) -> MangaId {
        self.title_of(7, url, title, chapters)
    }
    pub fn title_of(&self, source: i64, url: &str, title: &str, chapters: &[&str]) -> MangaId {
        let language = match source {
            8 => "it",
            9 => "ja",
            _ => "en",
        };
        let id = self
            .lib
            .upsert_listing(&info(source, language), &[item(url, title)])
            .unwrap()[0];
        let details = SourceDetails {
            manga: item(url, title),
            chapters: chapters
                .iter()
                .map(|n| chapter(&format!("/{n}"), &format!("Ch. {n}"), n.parse().unwrap()))
                .collect(),
        };
        self.lib.upsert_details(id, &details).unwrap();
        self.lib.set_favorite(&[id], true).unwrap();
        id
    }

    /// Titles that differ in every way a filter can ask about.
    pub fn varied(&self, count: usize) {
        const GENRES: [&str; 5] = ["Drama", "Action", "Slice of Life", "Horror", "Comedy"];
        const PEOPLE: [&str; 4] = ["Anna Uno", "Bo Due", "Città Tre", "anna uno"];
        let gift = self.lib.create_tag("Gift", None).unwrap();
        for n in 0..count {
            let numbers: Vec<String> = (1..=n % 7).rev().map(|c| c.to_string()).collect();
            let numbers: Vec<&str> = numbers.iter().map(String::as_str).collect();
            let title = format!(
                "{} {n}",
                ["The Good Road", "Città", "Drama Club", "Zero"][n % 4]
            );
            let id = self.title_of(7 + (n % 3) as i64, &format!("/v{n}"), &title, &numbers);
            let some = |every: usize| n % every == 0;
            let edits = vec![
                FieldEdit::Genres(
                    GENRES
                        .iter()
                        .enumerate()
                        .filter(|(g, _)| (n >> g) & 1 == 1)
                        .map(|(_, g)| (*g).into())
                        .collect(),
                ),
                FieldEdit::Author(
                    some(3).then(|| format!("{}, {}", PEOPLE[n % 4], PEOPLE[(n + 1) % 4])),
                ),
                FieldEdit::Artist(some(4).then(|| PEOPLE[n % 3].into())),
                FieldEdit::Publication(Publication::from_code((n % 7) as i64)),
                FieldEdit::Kind(ContentKind::from_code((n % 5) as i64)),
                FieldEdit::Language(
                    [None, Some("en"), Some("pt-BR"), Some("pt"), Some("it")][n % 5]
                        .map(str::to_owned),
                ),
                FieldEdit::Year((!some(3)).then(|| 2008 + (n % 5) as i32)),
            ];
            self.lib.edit(id, edits).unwrap();
            self.lib
                .set_state(&[id], ReadingState::from_code((n % 6) as i64))
                .unwrap();
            self.lib
                .set_rating(&[id], (!some(4)).then_some((n % 9) as u8 + 1))
                .unwrap();
            self.lib.set_pinned(&[id], some(11)).unwrap();
            self.lib.set_favorite(&[id], !some(6)).unwrap();
            self.lib.set_tag(&[id], gift, some(5)).unwrap();
            self.lib
                .set_category(&[id], ["Weekend", "Daily"][n % 2], some(3))
                .unwrap();
            if some(7) {
                self.lib.set_notes(id, "Good one").unwrap();
            }
            let c = self.lib.chapters(id).unwrap();
            let read: Vec<_> = c.iter().skip(n % 4).map(|c| c.id).collect();
            self.lib.mark(&read, Mark::Read).unwrap();
            self.lib
                .mark(&read[..read.len().min(n % 3)], Mark::Bookmark)
                .unwrap();
            self.lib
                .database()
                .write(|tx| {
                    let day = 86_400 * (n % 9) as i64;
                    if some(2) {
                        row::execute(
                            tx,
                            "UPDATE chapter SET visited=unixepoch()-?,offline=1,scanlator=? WHERE manga=? AND position=0",
                            &[&day, &format!("Group {}", n % 3), &id.0],
                        )?;
                    }
                    if some(5) {
                        row::execute(tx, "INSERT INTO tracking(manga,service,remote) VALUES(?,'anilist','1')", &[&id.0])?;
                    }
                    if some(9) {
                        row::execute(tx, "UPDATE manga SET source=0,package='local' WHERE id=?", &[&id.0])?;
                    }
                    row::execute(tx, "UPDATE manga SET added=added-? WHERE id=?", &[&day, &id.0])?;
                    row::execute(tx, "UPDATE manga_stat SET latest=latest-? WHERE manga=?", &[&day, &id.0])
                })
                .unwrap();
        }
    }
}
