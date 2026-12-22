//! Both services end to end against a local server.
mod common;
use common::{Shared, anilist, myanimelist, pairs, serve};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use sumiya_core::{
    Ctl, ErrorKind, Event, MangaId, Priority, ReadingState, Result, SecretStore, Settings,
};
use sumiya_database::Database;
use sumiya_exec::{Exec, ExecConfig};
use sumiya_tracking::{
    ConflictField, Endpoints, Keep, PageTexts, ScoreScale, Service, Tracking, tracker,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Not a cipher: enough to see that nothing is stored in clear.
struct Flip;
impl SecretStore for Flip {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
        Ok(plain.iter().map(|b| !b).collect())
    }
    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        self.seal(sealed)
    }
}

struct World {
    _dir: tempfile::TempDir,
    exec: Exec,
    db: Database,
    settings: Arc<Mutex<Settings>>,
    tracking: Tracking,
    al: Shared,
    mal: Shared,
    port: u16,
}
impl Drop for World {
    fn drop(&mut self) {
        self.exec.shutdown(Duration::from_secs(5));
    }
}
fn ctl() -> Ctl {
    Ctl::new(Priority::Visible)
}
fn texts() -> PageTexts {
    PageTexts {
        title: "Sumiya".into(),
        done: "Fatto".into(),
        failed: "Niente".into(),
    }
}
const ONE: MangaId = MangaId(1);

impl World {
    /// Title 1 is Berserk with ten numbered chapters, title 2 is unknown to anyone.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        db.write(|tx| {
            tx.execute_batch(
                "INSERT INTO manga(id,package,source,url,title,favorite,author) VALUES
                    (1,'a',41,'a','ベルセルク',1,'Kentarou Miura'),(2,'a',41,'b','Racconti mai visti',1,NULL);
                 INSERT INTO manga_alias(manga,title) VALUES(1,'Berserk');
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<10)
                    INSERT INTO chapter(manga,url,title,position,number,volume) SELECT 1,'c'||i,'',10-i,i,1+(i-1)/5 FROM n;",
            )?;
            Ok(())
        })
        .unwrap();
        let exec = Exec::new(ExecConfig {
            async_threads: 2,
            cpu_threads: 1,
            disk_threads: 2,
        })
        .unwrap();
        let (al, mal) = (Shared::default(), Shared::default());
        let (al_at, mal_at) = exec.block_on(async {
            (
                serve(al.clone(), anilist).await,
                serve(mal.clone(), myanimelist).await,
            )
        });
        let at = |base: &str, api: &str| Endpoints {
            authorise: format!("{base}/authorize"),
            token: format!("{base}/token"),
            api: format!("{base}{api}"),
            pin: Some(format!("{base}/pin")),
        };
        let mut start = Settings::default();
        for (name, id) in [("anilist", "al-client"), ("myanimelist", "mal-client")] {
            start.tracking.clients.insert(name.into(), id.into());
        }
        let settings = Arc::new(Mutex::new(start));
        let shared = settings.clone();
        // A free port, found by asking for one and giving it back.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let tracking = Tracking::with(
            exec.clone(),
            db.clone(),
            Arc::new(Flip),
            Arc::new(move || Arc::new(shared.lock().unwrap().clone())),
            vec![
                tracker(Service::AniList, at(&al_at, "/")).unwrap(),
                tracker(Service::MyAnimeList, at(&mal_at, "/v2")).unwrap(),
            ],
            port,
        );
        Self {
            _dir: dir,
            exec,
            db,
            settings,
            tracking,
            al,
            mal,
            port,
        }
    }
    fn run<T>(&self, work: impl Future<Output = T>) -> T {
        self.exec.block_on(async {
            tokio::time::timeout(Duration::from_secs(30), work)
                .await
                .expect("took too long")
        })
    }
    fn sql(&self, text: &str) {
        self.db
            .write(|tx| {
                tx.execute_batch(text)?;
                Ok(())
            })
            .unwrap();
    }
    fn number(&self, text: &str) -> i64 {
        self.db
            .read(|c| Ok(c.query_row(text, [], |r| r.get(0))?))
            .unwrap()
    }
    fn read_to(&self, n: u32) {
        self.sql(&format!(
            "UPDATE chapter SET finished=1,visited=1700000000 WHERE manga=1 AND number<={n};"
        ));
    }
    /// What the browser would do after the reader said yes.
    async fn browser(port: u16, request: String) -> String {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        s.write_all(request.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }
    async fn anilist_in(&self) {
        self.al.lock().unwrap().valid = vec!["al-token".into()];
        self.tracking
            .begin_paste(Service::AniList, &|_| Ok(()))
            .await
            .unwrap();
        self.tracking
            .finish_paste(
                Service::AniList,
                "#access_token=al-token&expires_in=31536000",
                &ctl(),
            )
            .await
            .unwrap();
    }
    async fn mal_in(&self) {
        let site = self.mal.clone();
        self.tracking
            .begin_paste(Service::MyAnimeList, &move |url| {
                let query = pairs(url.split_once('?').unwrap().1);
                site.lock().unwrap().challenge = Some(query["code_challenge"].clone());
                Ok(())
            })
            .await
            .unwrap();
        self.tracking
            .finish_paste(
                Service::MyAnimeList,
                "http://127.0.0.1:1/myanimelist?code=codice",
                &ctl(),
            )
            .await
            .unwrap();
    }
}

#[test]
fn signing_in_to_anilist_through_the_listener() {
    let w = World::new();
    w.al.lock().unwrap().valid = vec!["al-token".into()];
    let port = w.port;
    let open = move |url: &str| {
        let query = pairs(url.split_once('?').unwrap().1);
        assert_eq!(
            (query["client_id"].as_str(), query["response_type"].as_str()),
            ("al-client", "token")
        );
        let state = query["state"].clone();
        tokio::spawn(async move {
            // The page that relays the fragment, then what its script sends.
            let host = format!("127.0.0.1:{port}");
            let page = World::browser(
                port,
                format!("GET /anilist HTTP/1.1\r\nHost: {host}\r\n\r\n"),
            )
            .await;
            assert!(page.contains("<script nonce="));
            let body = format!(
                "access_token=al-token&token_type=Bearer&expires_in=31536000&state={state}"
            );
            World::browser(port, format!(
                "POST /anilist HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )).await;
        });
        Ok(())
    };
    let account = w
        .run(
            w.tracking
                .sign_in(Service::AniList, &open, &texts(), &ctl()),
        )
        .unwrap();
    assert_eq!(
        (account.name.as_str(), account.scale),
        ("lettore", ScoreScale::Ten)
    );
    let raw: Vec<u8> =
        w.db.read(|c| {
            Ok(c.query_row(
                "SELECT value FROM secret WHERE name='track/anilist'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert!(!raw.windows(8).any(|p| p == b"al-token"));
    w.run(async {
        w.tracking.sign_out(Service::AniList).await.unwrap();
        assert!(w.tracking.accounts().await.unwrap().is_empty());
    });
    assert_eq!(w.number("SELECT count(*) FROM secret"), 0);
}

#[test]
fn signing_in_to_anilist_with_a_secret_and_a_pasted_code() {
    let w = World::new();
    w.run(async {
        w.tracking
            .set_client_secret(Service::AniList, Some("segreto".into()))
            .await
            .unwrap();
        w.tracking
            .begin_paste(Service::AniList, &|url| {
                assert!(url.contains("response_type=code"));
                Ok(())
            })
            .await
            .unwrap();
        let account = w
            .tracking
            .finish_paste(Service::AniList, "def50200abcdef", &ctl())
            .await
            .unwrap();
        assert_eq!(account.user, "7");
    });
    let form = w.al.lock().unwrap().requests[0].form();
    assert!(form["redirect_uri"].ends_with("/pin"));
}

#[test]
fn signing_in_to_myanimelist_with_pkce() {
    let w = World::new();
    let port = w.port;
    let site = w.mal.clone();
    let open = move |url: &str| {
        let query = pairs(url.split_once('?').unwrap().1);
        assert_eq!(query["code_challenge_method"], "plain");
        assert!((43..=128).contains(&query["code_challenge"].len()));
        assert_eq!(
            query["redirect_uri"],
            format!("http://127.0.0.1:{port}/myanimelist")
        );
        site.lock().unwrap().challenge = Some(query["code_challenge"].clone());
        let state = query["state"].clone();
        tokio::spawn(async move {
            World::browser(port, format!(
                "GET /myanimelist?code=codice&state={state} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
            )).await;
        });
        Ok(())
    };
    let account = w
        .run(
            w.tracking
                .sign_in(Service::MyAnimeList, &open, &texts(), &ctl()),
        )
        .unwrap();
    assert_eq!(
        (account.name.as_str(), account.scale),
        ("lettrice", ScoreScale::Ten)
    );
}

#[test]
fn a_login_is_renewed_once_and_missed_when_it_cannot_be() {
    let w = World::new();
    w.run(async {
        w.mal_in().await;
        w.tracking
            .link(ONE, Service::MyAnimeList, "2", &ctl())
            .await
            .unwrap();
        // The service forgets the token: two requests at once renew it only once.
        w.mal.lock().unwrap().valid.clear();
        let (a, b) = (ctl(), ctl());
        let (x, y) = tokio::join!(
            w.tracking.link(ONE, Service::MyAnimeList, "2", &a),
            w.tracking.link(MangaId(2), Service::MyAnimeList, "13", &b)
        );
        x.unwrap();
        y.unwrap();
        assert_eq!(w.mal.lock().unwrap().issued, 2);

        // Renewal refused: the reader is told once, and nothing is lost.
        let events = w.exec.bus().subscribe(None);
        {
            let mut site = w.mal.lock().unwrap();
            site.valid.clear();
            site.issued = 77;
        }
        w.read_to(3);
        w.tracking.changed(ONE).await.unwrap();
        let report = w.tracking.flush(&ctl()).await.unwrap();
        assert_eq!((report.sent, report.waiting), (0, 1));
        w.tracking.flush(&ctl()).await.unwrap();
        let account = w.tracking.accounts().await.unwrap().remove(0);
        assert!(account.expired);
        let notices = events
            .drain()
            .into_iter()
            .filter(|e| matches!(e, Event::Notice(n) if n.key == "error-tracking-login"))
            .count();
        assert_eq!(notices, 1);
    });
}

#[test]
fn reading_reaches_the_service() {
    let w = World::new();
    w.run(async {
        w.anilist_in().await;
        let found = w
            .tracking
            .suggest(ONE, Service::AniList, &ctl())
            .await
            .unwrap();
        assert_eq!(found[0].title.id, "30002");
        assert!(found[0].confidence > 0.95);
        assert!(
            w.tracking
                .suggest(MangaId(2), Service::AniList, &ctl())
                .await
                .unwrap()
                .is_empty()
        );

        w.read_to(5);
        w.sql("UPDATE manga SET rating=73 WHERE id=1;");
        let link = w
            .tracking
            .link(ONE, Service::AniList, "30002", &ctl())
            .await
            .unwrap();
        assert_eq!(
            (link.entry.progress, link.entry.volumes, link.entry.state),
            (5, 1, ReadingState::Reading)
        );
        {
            let site = w.al.lock().unwrap();
            let e = &site.list[&30002];
            assert_eq!(
                (&e["status"], &e["score"], &e["startedAt"]["year"]),
                (&json!("CURRENT"), &json!(73), &json!(2023))
            );
        }
        // The service rounds the score to the reader's scale: not a change.
        w.al.lock().unwrap().list.get_mut(&30002).unwrap()["score"] = json!(70);
        w.tracking.pull(Service::AniList, &ctl()).await.unwrap();
        assert_eq!(w.number("SELECT rating FROM manga WHERE id=1"), 73);

        // Several changes while offline leave as one.
        w.settings.lock().unwrap().network.offline = true;
        w.read_to(6);
        w.tracking.changed(ONE).await.unwrap();
        w.read_to(8);
        w.sql("UPDATE manga SET state=4 WHERE id=1;");
        w.tracking.changed(ONE).await.unwrap();
        assert_eq!(
            w.tracking.flush(&ctl()).await.unwrap_err().kind(),
            ErrorKind::Offline
        );
        let waiting = w.tracking.links(ONE).await.unwrap()[0]
            .waiting
            .clone()
            .unwrap();
        assert_eq!(
            (waiting.progress, waiting.state),
            (Some(8), Some(ReadingState::Paused))
        );
        w.settings.lock().unwrap().network.offline = false;
        let before = w.al.lock().unwrap().requests.len();
        let report = w.tracking.flush(&ctl()).await.unwrap();
        assert_eq!((report.sent, report.waiting), (1, 0));
        let site = w.al.lock().unwrap();
        // One look and one change.
        assert_eq!(site.requests.len() - before, 2);
        assert_eq!(
            (&site.list[&30002]["progress"], &site.list[&30002]["status"]),
            (&json!(8), &json!("PAUSED"))
        );
    });
}

#[test]
fn incognito_and_settings_decide_what_leaves() {
    let w = World::new();
    w.run(async {
        w.anilist_in().await;
        w.tracking
            .link(ONE, Service::AniList, "30002", &ctl())
            .await
            .unwrap();
        w.settings.lock().unwrap().privacy.incognito = true;
        w.read_to(4);
        w.tracking.changed(ONE).await.unwrap();
        assert_eq!(w.number("SELECT count(*) FROM track_queue"), 0);
        {
            let mut s = w.settings.lock().unwrap();
            s.privacy.incognito = false;
            s.tracking.progress = false;
            s.tracking.dates = false;
        }
        w.tracking.changed(ONE).await.unwrap();
        assert_eq!(w.number("SELECT count(*) FROM track_queue"), 0);
        w.sql("UPDATE manga SET rating=90 WHERE id=1;");
        w.tracking.changed(ONE).await.unwrap();
        w.tracking.flush(&ctl()).await.unwrap();
        // Undone before it left: nothing to send.
        w.sql("UPDATE manga SET rating=20 WHERE id=1;");
        w.tracking.changed(ONE).await.unwrap();
        w.sql("UPDATE manga SET rating=90 WHERE id=1;");
        w.tracking.changed(ONE).await.unwrap();
        assert_eq!(w.number("SELECT count(*) FROM track_queue"), 0);
    });
    let site = w.al.lock().unwrap();
    assert_eq!(
        (&site.list[&30002]["progress"], &site.list[&30002]["score"]),
        (&json!(0), &json!(90))
    );
}

#[test]
fn too_many_requests() {
    let w = World::new();
    w.run(async {
        w.anilist_in().await;
        w.tracking
            .link(ONE, Service::AniList, "30002", &ctl())
            .await
            .unwrap();
        w.read_to(2);
        w.tracking.changed(ONE).await.unwrap();
        let mut refusal = common::status(
            429,
            json!({"data":null,"errors":[{"message":"Too Many Requests.","status":429}]}),
        );
        refusal.headers.push(("Retry-After", "40".into()));
        w.al.lock().unwrap().next.push(refusal);
        let report = w.tracking.flush(&ctl()).await.unwrap();
        assert_eq!((report.failed, report.waiting), (1, 1));
        let link = w.tracking.links(ONE).await.unwrap().remove(0);
        assert!(link.error.unwrap().starts_with("error-rate-limited\n"));
        // While the pause lasts nothing is even tried.
        let before = w.al.lock().unwrap().requests.len();
        w.tracking.reconnected().await.unwrap();
        w.tracking.flush(&ctl()).await.unwrap();
        assert_eq!(w.al.lock().unwrap().requests.len(), before);
        assert_eq!(w.number("SELECT attempts FROM track_queue"), 2);
        assert!(w.number("SELECT ready-unixepoch() FROM track_queue") > 60);
    });
}

#[test]
fn both_sides_changed() {
    let w = World::new();
    w.run(async {
        w.anilist_in().await;
        w.sql("UPDATE manga SET state=2,rating=50 WHERE id=1;");
        w.read_to(3);
        w.tracking
            .link(ONE, Service::AniList, "30002", &ctl())
            .await
            .unwrap();
        // On the site: further ahead, dropped, another score. Here: completed, 90.
        {
            let mut site = w.al.lock().unwrap();
            let e = site.list.get_mut(&30002).unwrap();
            (e["progress"], e["status"], e["score"]) = (json!(7), json!("DROPPED"), json!(20));
        }
        w.read_to(4);
        w.sql("UPDATE manga SET state=3,rating=90 WHERE id=1;");
        w.tracking.changed(ONE).await.unwrap();
        w.tracking.flush(&ctl()).await.unwrap();
        // The furthest progress wins; the rest is for the reader to settle.
        assert_eq!(w.number("SELECT count(*) FROM chapter WHERE finished"), 7);
        let open = w.tracking.conflicts().await.unwrap();
        assert_eq!(open.len(), 2);
        assert_eq!(
            (open[0].link, open[0].title.as_str()),
            (Some((ONE, Service::AniList)), "ベルセルク")
        );
        assert_eq!(
            (open[0].field, open[0].here, open[0].there),
            (ConflictField::State, 3, 5)
        );
        // Exchanges in the meantime touch neither side of an open question.
        w.tracking.pull(Service::AniList, &ctl()).await.unwrap();
        assert_eq!(w.al.lock().unwrap().list[&30002]["status"], "DROPPED");
        assert_eq!(w.number("SELECT state FROM manga WHERE id=1"), 3);

        w.tracking
            .resolve(ONE, Service::AniList, ConflictField::State, Keep::Here)
            .await
            .unwrap();
        w.tracking
            .resolve(ONE, Service::AniList, ConflictField::Score, Keep::There)
            .await
            .unwrap();
        w.tracking.flush(&ctl()).await.unwrap();
        assert!(w.tracking.conflicts().await.unwrap().is_empty());
        assert_eq!(w.number("SELECT rating FROM manga WHERE id=1"), 20);
        let site = w.al.lock().unwrap();
        assert_eq!(
            (&site.list[&30002]["status"], &site.list[&30002]["score"]),
            (&json!("COMPLETED"), &json!(20))
        );
    });
}

#[test]
fn importing_a_list() {
    let w = World::new();
    {
        let entry = |id: i64, status: &str, progress: u32, score: u8| {
            (
                id,
                json!({"id":id*10,"mediaId":id,"status":status,"score":score,"progress":progress,"progressVolumes":0,"private":false}),
            )
        };
        w.al.lock().unwrap().list = [
            entry(30002, "CURRENT", 6, 80),
            entry(30013, "PLANNING", 0, 0),
            entry(30656, "COMPLETED", 327, 100),
        ]
        .into();
    }
    w.run(async {
        w.anilist_in().await;
        let report = w.tracking.import(Service::AniList, &ctl()).await.unwrap();
        assert_eq!((report.linked, report.created, report.failed), (1, 2, 0));
        // Recognised by its other name, and brought up to date.
        assert_eq!(
            w.number("SELECT count(*) FROM chapter WHERE manga=1 AND finished"),
            6
        );
        assert_eq!(w.number("SELECT rating FROM manga WHERE id=1"), 80);
        let again = w.tracking.import(Service::AniList, &ctl()).await.unwrap();
        assert_eq!((again.known, again.created), (3, 0));
    });
    let row: (String, i64, i64, String, String) =
        w.db.read(|c| {
            Ok(c.query_row(
                "SELECT package,state,rating,description,author FROM manga WHERE title='Vagabond'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?)
        })
        .unwrap();
    assert_eq!(
        row,
        (
            "unbound/anilist".into(),
            3,
            100,
            "Una storia.\nFine".into(),
            "Kentarou Miura".into()
        )
    );
    assert_eq!(
        w.number("SELECT count(*) FROM manga_fts WHERE manga_fts MATCH 'vagabond'"),
        1
    );
    assert_eq!(w.number("SELECT CAST(progress AS INTEGER) FROM tracking t JOIN manga m ON m.id=t.manga WHERE m.title='Vagabond'"), 327);

    // The other service knows the same works: AniList told us their numbers there.
    w.mal.lock().unwrap().list = [(
        2,
        json!({"status":"on_hold","score":7,"num_chapters_read":2}),
    )]
    .into();
    w.run(async {
        w.mal_in().await;
        let report = w
            .tracking
            .import(Service::MyAnimeList, &ctl())
            .await
            .unwrap();
        assert_eq!((report.linked, report.created), (1, 0));
        assert_eq!(w.tracking.links(ONE).await.unwrap().len(), 2);
    });
    // MyAnimeList hears about the further progress.
    assert_eq!(w.mal.lock().unwrap().list[&2]["num_chapters_read"], 6);
}

#[test]
fn the_queue_leaves_by_itself_and_survives_a_restart() {
    let w = World::new();
    w.run(async {
        w.anilist_in().await;
        w.tracking
            .link(ONE, Service::AniList, "30002", &ctl())
            .await
            .unwrap();
        w.read_to(9);
        w.tracking.changed(ONE).await.unwrap();
    });
    assert_eq!(w.number("SELECT count(*) FROM track_queue"), 1);
    w.tracking.start();
    w.run(async {
        while w.al.lock().unwrap().list[&30002]["progress"] != 9 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
}

/// Searches the real AniList, which needs no account. Run by hand.
#[test]
#[ignore = "needs the network"]
fn the_real_anilist_understands_the_questions() {
    let exec = Exec::new(ExecConfig::default()).unwrap();
    let al = tracker(Service::AniList, Endpoints::official(Service::AniList)).unwrap();
    let client = sumiya_tracking::Client {
        id: String::new(),
        secret: None,
    };
    exec.block_on(async {
        let found = al.search(None, &client, "Vagabond", &ctl()).await.unwrap();
        let first = &found[0];
        println!("{first:#?}");
        assert!(
            first.title.contains("Vagabond")
                && first.myanimelist.is_some()
                && !first.authors.is_empty()
        );
        // A title with its entry is public, except for whose entry it is.
        let one = al.entry("", &first.id, &ctl()).await.unwrap();
        assert!(one.entry.is_none() && one.title.id == first.id);
        // Without a login these are refused, but only after they were understood.
        for e in [
            al.user("", &ctl()).await.map(|_| ()).unwrap_err(),
            al.library("", "0", 0, &ctl())
                .await
                .map(|_| ())
                .unwrap_err(),
            al.update(
                "",
                &first.id,
                &sumiya_tracking::Change {
                    state: Some(ReadingState::Reading),
                    progress: Some(1),
                    volumes: Some(1),
                    score: Some(50),
                    started: Some(sumiya_core::Day(20_000)),
                    finished: Some(sumiya_core::Day(20_001)),
                },
                &ctl(),
            )
            .await
            .map(|_| ())
            .unwrap_err(),
        ] {
            println!("{e:#}");
        }
    });
}
