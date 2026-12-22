//! A small library for the tests of this crate.
use crate::App;
use sumiya_core::{
    MangaId, PackageName, Paths, Result, SourceChapter, SourceDetails, SourceHealth, SourceId,
    SourceInfo, SourceManga,
};

pub struct Bench {
    pub app: App,
    pub titles: Vec<MangaId>,
    _dir: tempfile::TempDir,
}
impl Bench {
    /// `count` titles of the library with six chapters each, the newest first.
    pub fn new(count: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(Paths::single(dir.path())).unwrap();
        let source = SourceInfo {
            id: SourceId(7),
            package: PackageName("pkg".into()),
            name: "Source".into(),
            language: "en".into(),
            version: 1,
            configurable: false,
            latest: true,
            favorite: false,
            enabled: true,
            order: 0,
            health: SourceHealth::default(),
        };
        app.database()
            .write(|tx| {
                tx.execute("INSERT INTO repo(id,url,fingerprint,validators,catalog) VALUES(1,'https://example.org','f','{}','{}')", [])?;
                tx.execute("INSERT INTO install(package,repo,version,hash,classes,sources) VALUES('pkg',1,1,'h','c','[]')", [])?;
                tx.execute("INSERT INTO source(id,package,name,language) VALUES(7,'pkg','Source','en')", [])?;
                Ok(())
            })
            .unwrap();
        let library = app.library();
        let titles: Vec<MangaId> = (0..count)
            .map(|n| {
                let manga = SourceManga {
                    url: format!("/{n}"),
                    title: format!("Title {n}"),
                    author: Some(format!("Author {}", n % 3)),
                    ..SourceManga::default()
                };
                let id = library
                    .upsert_listing(&source, std::slice::from_ref(&manga))
                    .unwrap()[0];
                let chapters = (1..=6)
                    .rev()
                    .map(|c| SourceChapter {
                        url: format!("/{n}/{c}"),
                        title: format!("Ch. {c}"),
                        number: f64::from(c),
                        ..SourceChapter::default()
                    })
                    .collect();
                library
                    .upsert_details(id, &SourceDetails { manga, chapters })
                    .unwrap();
                id
            })
            .collect();
        library.set_favorite(&titles, true).unwrap();
        Self {
            app,
            titles,
            _dir: dir,
        }
    }
    pub fn run<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        self.app.exec().block_on(work)
    }
}
