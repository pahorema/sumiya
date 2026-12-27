//! A profile, and a stand-in for the catalogue on this computer.
#![allow(dead_code)]
use serde_json::Value;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use sumiya_core::{
    Ctl, MangaId, PackageName, Paths, Priority, Settings, SourceChapter, SourceDetails,
    SourceHealth, SourceId, SourceInfo, SourceManga,
};
use sumiya_database::Database;
use sumiya_exec::{Exec, ExecConfig};
use sumiya_library::Library;
use sumiya_metadata::AniList;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Status, extra headers, body.
pub type Reply = (u16, &'static str, String);

pub struct Server {
    pub asked: Arc<AtomicUsize>,
    pub bodies: Arc<Mutex<Vec<Value>>>,
    pub address: String,
}
impl Server {
    pub fn start(exec: &Exec, reply: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> Self {
        let listener = exec
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let address = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let asked = Arc::new(AtomicUsize::new(0));
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let (count, seen) = (asked.clone(), bodies.clone());
        exec.spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut raw = Vec::new();
                let mut part = [0; 4096];
                let body = loop {
                    let n = socket.read(&mut part).await.unwrap_or(0);
                    raw.extend_from_slice(&part[..n]);
                    let text = String::from_utf8_lossy(&raw).into_owned();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let length: usize = head
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ")?.parse().ok())
                            .unwrap_or(0);
                        if body.len() >= length {
                            break body.to_owned();
                        }
                    }
                    if n == 0 {
                        break String::new();
                    }
                };
                count.fetch_add(1, Ordering::SeqCst);
                let body: Value = serde_json::from_str(&body).unwrap_or_default();
                seen.lock().unwrap().push(body.clone());
                let (status, headers, body) = reply(&body);
                let answer = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        });
        Self {
            asked,
            bodies,
            address,
        }
    }
    pub fn count(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

pub struct Profile {
    pub exec: Exec,
    pub db: Database,
    pub lib: Library,
    pub current: Arc<Mutex<Arc<Settings>>>,
    pub closed: Arc<Mutex<Option<std::time::Instant>>>,
    _dir: tempfile::TempDir,
}
impl Profile {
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
        Self {
            lib: Library::new(db.clone(), exec.clone(), paths),
            current: Arc::default(),
            closed: Arc::default(),
            db,
            exec,
            _dir: dir,
        }
    }
    pub fn catalogue(&self, server: &Server) -> AniList {
        let current = self.current.clone();
        AniList::at(
            &server.address,
            self.db.clone(),
            self.exec.clone(),
            Arc::new(move || current.lock().unwrap().clone()),
            self.closed.clone(),
        )
        .unwrap()
    }
    pub fn settings(&self, change: impl FnOnce(&mut Settings)) {
        change(Arc::make_mut(&mut self.current.lock().unwrap()));
    }
    pub fn title(&self, source: i64, title: &str, author: Option<&str>) -> MangaId {
        let info = source_info(source, "en");
        let item = SourceManga {
            url: format!("/{title}"),
            title: title.into(),
            author: author.map(str::to_owned),
            ..SourceManga::default()
        };
        let id = self
            .lib
            .upsert_listing(&info, std::slice::from_ref(&item))
            .unwrap()[0];
        let chapters = vec![SourceChapter {
            url: "/1".into(),
            title: "Ch. 1".into(),
            number: 1.,
            ..SourceChapter::default()
        }];
        self.lib
            .upsert_details(
                id,
                &SourceDetails {
                    manga: item,
                    chapters,
                },
            )
            .unwrap();
        self.lib.set_favorite(&[id], true).unwrap();
        id
    }
}
pub fn source_info(id: i64, language: &str) -> SourceInfo {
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
        order: id,
        health: SourceHealth::default(),
    }
}
pub fn ctl() -> Ctl {
    Ctl::new(Priority::Visible)
}
