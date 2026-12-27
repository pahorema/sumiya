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
                tracker(Service::AniList, at(&al_at, "/"), Arc::default()).unwrap(),
                tracker(Service::MyAnimeList, at(&mal_at, "/v2"), Arc::default()).unwrap(),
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
fn starting_another_sign_in_releases_the_browser_port() {
    let w = World::new();
    w.run(async {
        let opened = Arc::new(tokio::sync::Notify::new());
        let signal = opened.clone();
        let first = move |_: &str| {
            signal.notify_one();
            Ok(())
        };
        let request = ctl();
        let stop = request.cancel.clone();
        let second = move |_: &str| {
            stop.cancel();
            Ok(())
        };
        let next = async {
            opened.notified().await;
            w.tracking
                .sign_in(Service::MyAnimeList, &second, &texts(), &request)
                .await
        };
        let first_request = ctl();
        let words = texts();
        let (old, new) = tokio::join!(
            w.tracking
                .sign_in(Service::AniList, &first, &words, &first_request),
            next
        );
        assert!(old.unwrap_err().is_cancelled());
        assert!(new.unwrap_err().is_cancelled());
    });
}

#[test]
fn an_unopenable_token_expires_the_account_but_a_locked_vault_does_not() {
    struct Closed(ErrorKind);
    impl SecretStore for Closed {
        fn seal(&self, _: &[u8]) -> Result<Vec<u8>> {
            unreachable!()
        }
        fn open(&self, _: &[u8]) -> Result<Vec<u8>> {
            Err(sumiya_core::Error::new(self.0, "locked"))
        }
    }
    let w = World::new();
    w.run(async {
        w.anilist_in().await;
        for kind in [ErrorKind::Busy, ErrorKind::Auth] {
            let tracking = Tracking::new(
                w.exec.clone(),
                w.db.clone(),
                Arc::new(Closed(kind)),
                Arc::new(Default::default),
                Arc::default(),
            )
            .unwrap();
            let e = tracking.pull(Service::AniList, &ctl()).await.unwrap_err();
            assert_eq!(e.kind(), kind);
            assert_eq!(
                tracking.accounts().await.unwrap()[0].expired,
                kind == ErrorKind::Auth
            );
        }
    });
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

        // Reconnecting the same account releases the failed change immediately.
        w.mal_in().await;
        let sent = w.tracking.flush(&ctl()).await.unwrap();
        assert_eq!((sent.sent, sent.waiting), (1, 0));
        assert_eq!(w.mal.lock().unwrap().list[&2]["num_chapters_read"], 3);
    });
}

#[test]
fn closing_a_page_does_not_lose_a_renewed_login() {
    let w = World::new();
    w.run(async {
        w.mal_in().await;
        let (arrived, applied) = tokio::sync::oneshot::channel();
        let (resume, wait) = tokio::sync::oneshot::channel();
        {
            let mut site = w.mal.lock().unwrap();
            site.valid.clear();
            site.hold_token = Some((arrived, wait));
        }
        let request = ctl();
        let close = async {
            applied.await.unwrap();
            request.cancel.cancel();
        };
        let service = Service::MyAnimeList;
        let (first, ()) = tokio::join!(w.tracking.pull(service, &request), close);
        assert!(first.unwrap_err().is_cancelled());
        resume.send(()).unwrap();
        w.tracking.pull(service, &ctl()).await.unwrap();
        let saved = sumiya_database::Secrets::new(w.db.clone(), Arc::new(Flip))
            .get("track/myanimelist")
            .unwrap()
            .unwrap();
        assert!(saved.contains("refresh-2"));
        assert_eq!(w.mal.lock().unwrap().issued, 2);
    });
}

#[test]
fn another_account_does_not_inherit_the_previous_list_or_queue() {
    let w = World::new();
    w.run(async {
        let al = Service::AniList;
        w.anilist_in().await;
        w.read_to(3);
        w.sql("UPDATE manga SET state=2,rating=50 WHERE id=1");
        w.tracking.link(ONE, al, "30002", &ctl()).await.unwrap();
        w.tracking.pull(al, &ctl()).await.unwrap();
        w.read_to(7);
        w.tracking.changed(ONE).await.unwrap();
        assert_eq!(w.tracking.accounts().await.unwrap()[0].waiting, 1);
        w.al.lock().unwrap().next.push(common::ok(json!({
            "data":{"Viewer":{"id":8,"name":"altra","mediaListOptions":{"scoreFormat":"POINT_10"}}}
        })));
        w.anilist_in().await;
        let account = w.tracking.accounts().await.unwrap().remove(0);
        assert_eq!(
            (account.user.as_str(), account.waiting, account.synced),
            ("8", 0, None)
        );
        let link = w.tracking.links(ONE).await.unwrap().remove(0);
        assert_eq!(link.remote, "30002");
        assert_eq!(link.entry, sumiya_tracking::Entry::default());
        assert_eq!(w.tracking.flush(&ctl()).await.unwrap().sent, 0);
        assert_eq!(w.al.lock().unwrap().list[&30002]["progress"], 3);
    });
}

#[test]
fn disconnect_forgets_private_entries_and_pending_sign_ins_but_not_links() {
    let w = World::new();
    w.run(async {
        let al = Service::AniList;
        w.anilist_in().await;
        w.read_to(4);
        w.tracking.link(ONE, al, "30002", &ctl()).await.unwrap();
        w.tracking.begin_paste(al, &|_| Ok(())).await.unwrap();
        w.tracking.sign_out(al).await.unwrap();
        let link = w.tracking.links(ONE).await.unwrap().remove(0);
        assert_eq!(link.remote, "30002");
        assert_eq!(link.entry, sumiya_tracking::Entry::default());
        let late = w
            .tracking
            .finish_paste(al, "#access_token=al-token&expires_in=31536000", &ctl())
            .await;
        assert_eq!(late.unwrap_err().kind(), ErrorKind::Invalid);
        assert!(w.tracking.accounts().await.unwrap().is_empty());
    });
}

#[test]
fn a_shorter_source_does_not_rewind_the_service() {
    let w = World::new();
    w.run(async {
        w.anilist_in().await;
        w.al.lock().unwrap().list.insert(30002, json!({
            "id":300020,"mediaId":30002,"status":"CURRENT","progress":12,"progressVolumes":2
        }));
        w.tracking.link(ONE, Service::AniList, "30002", &ctl()).await.unwrap();
        assert_eq!(w.number("SELECT count(*) FROM chapter WHERE finished"), 10);
        w.tracking.changed(ONE).await.unwrap();
        assert!(w.tracking.links(ONE).await.unwrap()[0].waiting.is_none());
        w.tracking.pull(Service::AniList, &ctl()).await.unwrap();
        assert_eq!(w.al.lock().unwrap().list[&30002]["progress"], 12);

        // Once the chapter is here, deliberately marking it unread still works.
        w.sql("INSERT INTO chapter(manga,url,title,position,number,finished) VALUES(1,'c12','',-1,12,1);
               UPDATE chapter SET finished=0 WHERE number>5");
        w.tracking.changed(ONE).await.unwrap();
        w.tracking.flush(&ctl()).await.unwrap();
        assert_eq!(w.al.lock().unwrap().list[&30002]["progress"], 5);
    });
}

#[test]
fn correcting_progress_on_the_site_also_works_with_a_shorter_source() {
    let w = World::new();
    w.run(async {
        w.mal_in().await;
        let service = Service::MyAnimeList;
        w.mal
            .lock()
            .unwrap()
            .list
            .insert(2, json!({"status":"reading","num_chapters_read":12}));
        w.tracking.link(ONE, service, "2", &ctl()).await.unwrap();
        w.mal.lock().unwrap().list.get_mut(&2).unwrap()["num_chapters_read"] = json!(5);
        for _ in 0..2 {
            w.tracking.pull(service, &ctl()).await.unwrap();
            assert_eq!(w.mal.lock().unwrap().list[&2]["num_chapters_read"], 5);
            assert_eq!(w.number("SELECT count(*) FROM chapter WHERE finished"), 10);
        }
    });
}

#[test]
fn signing_out_does_not_wait_for_a_busy_queue_or_hold_up_the_other_service() {
    let w = World::new();
    w.run(async {
        let (mal, al) = (Service::MyAnimeList, Service::AniList);
        w.mal_in().await;
        w.anilist_in().await;
        w.tracking.link(ONE, mal, "2", &ctl()).await.unwrap();
        w.tracking
            .link(MangaId(2), mal, "13", &ctl())
            .await
            .unwrap();
        w.tracking.link(ONE, al, "30002", &ctl()).await.unwrap();
        w.read_to(5);
        w.sql("UPDATE manga SET rating=90 WHERE id=2;");
        w.tracking.changed(ONE).await.unwrap();
        w.tracking.changed(MangaId(2)).await.unwrap();
        let (arrived, applied) = tokio::sync::oneshot::channel();
        let (resume, wait) = tokio::sync::oneshot::channel();
        w.mal.lock().unwrap().hold_patch = Some((arrived, wait));
        let request = Ctl::new(Priority::Background);
        let other = async {
            applied.await.unwrap();
            let sent = w.tracking.flush_service(al, &ctl()).await.unwrap();
            assert_eq!(sent.sent, 1);
            assert_eq!(w.al.lock().unwrap().list[&30002]["progress"], 5);
            w.tracking.sign_out(mal).await.unwrap();
            let _ = resume.send(());
        };
        let (result, ()) = tokio::join!(w.tracking.flush_service(mal, &request), other);
        assert!(result.unwrap_err().is_cancelled());
        assert_eq!(w.number("SELECT count(*) FROM track_queue"), 0);
        assert_eq!(w.tracking.accounts().await.unwrap()[0].service, al);
        assert_eq!(
            w.tracking.links(MangaId(2)).await.unwrap()[0].entry.score,
            None
        );
    });
}

#[test]
fn stopping_an_import_while_the_queue_is_busy_does_not_wait_for_the_service() {
    let w = World::new();
    w.run(async {
        w.mal_in().await;
        let service = Service::MyAnimeList;
        w.tracking.link(ONE, service, "2", &ctl()).await.unwrap();
        w.read_to(5);
        w.tracking.changed(ONE).await.unwrap();
        let (arrived, applied) = tokio::sync::oneshot::channel();
        let (resume, wait) = tokio::sync::oneshot::channel();
        w.mal.lock().unwrap().hold_patch = Some((arrived, wait));
        let queue = Ctl::new(Priority::Background);
        let stop =
            async {
                applied.await.unwrap();
                let events = w.exec.bus().subscribe(None);
                let request = Ctl::new(Priority::Background);
                let import = w.tracking.import(service, &request);
                tokio::pin!(import);
                tokio::select! {
                    biased;
                    result = &mut import => panic!("unexpected import: {result:?}"),
                    () = std::future::ready(()) => {}
                }
                assert!(events.drain().iter().any(
                    |e| matches!(e, Event::Notice(n) if n.key == "tracking-waiting-for-queue")
                ));
                request.cancel.cancel();
                assert!(import.await.unwrap_err().is_cancelled());
                resume.send(()).unwrap();
            };
        let (sent, ()) = tokio::join!(w.tracking.flush_service(service, &queue), stop);
        assert_eq!(sent.unwrap().sent, 1);
        assert_eq!(w.tracking.import(service, &ctl()).await.unwrap().known, 1);
    });
}

#[test]
fn disconnect_does_not_wait_for_a_token_renewal() {
    let w = World::new();
    w.run(async {
        w.mal_in().await;
        let (arrived, applied) = tokio::sync::oneshot::channel();
        let (resume, wait) = tokio::sync::oneshot::channel();
        {
            let mut site = w.mal.lock().unwrap();
            site.valid.clear();
            site.hold_token = Some((arrived, wait));
        }
        let service = Service::MyAnimeList;
        let request = ctl();
        let exit = async {
            applied.await.unwrap();
            w.tracking.sign_out(service).await.unwrap();
            let _ = resume.send(());
        };
        let (result, ()) = tokio::join!(w.tracking.pull(service, &request), exit);
        assert!(result.unwrap_err().is_cancelled());
        assert!(w.tracking.accounts().await.unwrap().is_empty());
        assert_eq!(
            w.number("SELECT count(*) FROM secret WHERE name='track/myanimelist'"),
            0
        );
    });
}

#[test]
fn a_reply_for_another_title_cannot_redirect_a_link() {
    let w = World::new();
    w.run(async {
        w.anilist_in().await;
        w.mal_in().await;
        w.read_to(5);
        w.al.lock().unwrap().next.push(common::ok(json!({
            "data":{"Media":{"id":30013,"title":{"romaji":"One Piece"}}}
        })));
        w.mal
            .lock()
            .unwrap()
            .next
            .push(common::ok(json!({"id":13,"title":"One Piece"})));
        for (service, id) in [(Service::AniList, "30002"), (Service::MyAnimeList, "2")] {
            let error = w.tracking.link(ONE, service, id, &ctl()).await.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Corrupt);
        }
        assert!(w.tracking.links(ONE).await.unwrap().is_empty());
        assert!(w.al.lock().unwrap().list.is_empty());
        assert!(w.mal.lock().unwrap().list.is_empty());
    });
}

#[test]
fn an_unconfirmed_first_update_remains_queued() {
    let w = World::new();
    w.run(async {
        w.mal_in().await;
        w.read_to(6);
        w.mal.lock().unwrap().next.extend([
            common::ok(json!({"id":2,"title":"Berserk"})),
            common::ok(json!({"status":"reading","num_chapters_read":2})),
        ]);
        let link = w
            .tracking
            .link(ONE, Service::MyAnimeList, "2", &ctl())
            .await;
        assert_eq!(link.unwrap_err().kind(), ErrorKind::Corrupt);
        let link = w.tracking.links(ONE).await.unwrap().remove(0);
        assert_eq!(link.waiting.unwrap().progress, Some(6));
        assert!(link.synced.is_none());
        let sent = w.tracking.flush(&ctl()).await.unwrap();
        assert_eq!((sent.sent, sent.waiting), (1, 0));
        assert_eq!(w.mal.lock().unwrap().list[&2]["num_chapters_read"], 6);
    });
}

#[test]
fn an_acknowledgement_does_not_overwrite_newer_edits_or_lose_an_undo() {
    let w = World::new();
    w.run(async {
        w.mal_in().await;
        w.sql("UPDATE manga SET state=2,rating=50 WHERE id=1");
        w.tracking
            .link(ONE, Service::MyAnimeList, "2", &ctl())
            .await
            .unwrap();
        w.sql("UPDATE manga SET rating=90 WHERE id=1");
        w.tracking.changed(ONE).await.unwrap();
        let (arrived, applied) = tokio::sync::oneshot::channel();
        let (resume, wait) = tokio::sync::oneshot::channel();
        {
            let mut site = w.mal.lock().unwrap();
            site.list.get_mut(&2).unwrap()["status"] = json!("dropped");
            site.hold_patch = Some((arrived, wait));
        }
        let edit = async {
            applied.await.unwrap();
            // The server accepted 90, but our last confirmed rating is still 50.
            w.sql("UPDATE manga SET state=4,rating=50 WHERE id=1");
            w.tracking.changed(ONE).await.unwrap();
            resume.send(()).unwrap();
        };
        let request = ctl();
        let (first, ()) = tokio::join!(w.tracking.flush(&request), edit);
        assert_eq!(first.unwrap().waiting, 1);
        assert_eq!(w.number("SELECT state FROM manga WHERE id=1"), 4);
        let conflict = w.tracking.conflicts().await.unwrap().remove(0);
        assert_eq!(
            (conflict.field, conflict.here, conflict.there),
            (ConflictField::State, 4, 5)
        );
        let link = w.tracking.links(ONE).await.unwrap().remove(0);
        assert_eq!(
            (link.entry.score, link.waiting.unwrap().score),
            (Some(90), Some(50))
        );
        assert_eq!(w.tracking.flush(&ctl()).await.unwrap().waiting, 0);
        assert_eq!(w.mal.lock().unwrap().list[&2]["score"], 5);
    });
}

#[test]
fn scheduled_refresh_respects_each_services_own_delay() {
    let w = World::new();
    w.run(async {
        w.anilist_in().await;
        w.mal_in().await;
        w.tracking
            .link(ONE, Service::MyAnimeList, "2", &ctl())
            .await
            .unwrap();
        w.settings.lock().unwrap().tracking.interval_minutes = 60;
        w.read_to(3);
        w.tracking.changed(ONE).await.unwrap();
        let mut refusal = common::status(429, json!({"errors":[{"status":429}]}));
        refusal.headers.push(("Retry-After", "90".into()));
        w.al.lock().unwrap().next.push(refusal);
        w.tracking.start();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let accounts = w.tracking.accounts().await.unwrap();
                if accounts
                    .iter()
                    .any(|a| a.service == Service::MyAnimeList && a.synced.is_some())
                {
                    assert!(
                        accounts
                            .iter()
                            .any(|a| a.service == Service::AniList && a.synced.is_none())
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        // The second account was pulled, but its queue was not yet due.
        assert_eq!(w.mal.lock().unwrap().list[&2]["num_chapters_read"], 0);
        assert!(w.tracking.links(ONE).await.unwrap()[0].waiting.is_some());
        // An explicit exchange, on the other hand, should acknowledge it.
        w.tracking.pull(Service::MyAnimeList, &ctl()).await.unwrap();
        assert_eq!(w.mal.lock().unwrap().list[&2]["num_chapters_read"], 3);
        assert!(w.tracking.links(ONE).await.unwrap()[0].waiting.is_none());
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
fn a_correction_on_the_service_survives_until_more_is_read_here() {
    let w = World::new();
    w.run(async {
        w.mal_in().await;
        w.read_to(7);
        let service = Service::MyAnimeList;
        w.tracking.link(ONE, service, "2", &ctl()).await.unwrap();
        w.mal.lock().unwrap().list.get_mut(&2).unwrap()["num_chapters_read"] = json!(3);
        for _ in 0..2 {
            w.tracking.pull(service, &ctl()).await.unwrap();
            w.tracking.changed(ONE).await.unwrap();
            assert_eq!(w.tracking.flush(&ctl()).await.unwrap().sent, 0);
            assert_eq!(w.mal.lock().unwrap().list[&2]["num_chapters_read"], 3);
            assert_eq!(w.number("SELECT count(*) FROM chapter WHERE finished"), 7);
        }
        w.read_to(8);
        w.tracking.changed(ONE).await.unwrap();
        assert_eq!(w.tracking.flush(&ctl()).await.unwrap().sent, 1);
        assert_eq!(w.mal.lock().unwrap().list[&2]["num_chapters_read"], 8);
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
fn two_editions_do_not_rewind_the_same_entry() {
    let w = World::new();
    w.run(async {
        w.mal_in().await;
        w.sql(
            "INSERT INTO tracking(manga,service,remote,progress,synced) VALUES
               (1,'myanimelist','2',5,1),(2,'myanimelist','2',5,1);
               INSERT INTO chapter(manga,url,title,position,number,finished)
               VALUES(2,'other','',0,6,1);",
        );
        w.read_to(8);
        w.mal
            .lock()
            .unwrap()
            .list
            .insert(2, json!({"status":"reading","num_chapters_read":5}));
        assert_eq!(
            w.tracking.pull(Service::MyAnimeList, &ctl()).await.unwrap(),
            2
        );
        assert_eq!(w.mal.lock().unwrap().list[&2]["num_chapters_read"], 8);
    });
}

#[test]
fn a_novel_does_not_take_over_the_manga_of_the_same_name() {
    let w = World::new();
    w.run(async {
        w.anilist_in().await;
        w.al.lock().unwrap().next.push(common::ok(json!({
            "data":{"MediaListCollection":{"hasNextChunk":false,"lists":[{"entries":[{
                "id":123,"mediaId":7,"status":"CURRENT","progress":6,
                "media":{"id":7,"format":"NOVEL","title":{"romaji":"Berserk"}}
            }]}]}}
        })));
        let report = w.tracking.import(Service::AniList, &ctl()).await.unwrap();
        assert_eq!((report.created, report.linked), (1, 0));
        assert_eq!(w.number("SELECT count(*) FROM chapter WHERE finished"), 0);
        assert_eq!(
            w.number("SELECT kind FROM manga WHERE title='Berserk'"),
            sumiya_core::ContentKind::Novel.code()
        );
    });
}

#[test]
fn a_partial_import_announces_committed_titles() {
    let w = World::new();
    w.run(async {
        w.mal_in().await;
        w.read_to(6);
        w.mal.lock().unwrap().next.extend([
            common::ok(json!({"data":[
                {"node":{"id":13,"title":"One Piece"},"list_status":{"status":"reading"}},
                {"node":{"id":2,"title":"Berserk"},"list_status":{"status":"reading"}}
            ],"paging":{}})),
            common::status(503, json!({"error":"unavailable"})),
        ]);
        let events = w.exec.bus().subscribe(None);
        assert!(
            w.tracking
                .import(Service::MyAnimeList, &ctl())
                .await
                .is_err()
        );
        assert_eq!(
            w.number("SELECT count(*) FROM manga WHERE title='One Piece'"),
            1
        );
        assert!(events.drain().contains(&Event::Library));
    });
}

#[test]
fn importing_a_list_does_not_inherit_the_preferences_of_a_deleted_title() {
    let w = World::new();
    w.sql("INSERT INTO setting VALUES('book/2','{\"rtl\":true}'); DELETE FROM manga WHERE id=2;");
    w.run(async {
        w.mal_in().await;
        w.mal
            .lock()
            .unwrap()
            .list
            .insert(13, json!({"status":"reading"}));
        w.tracking
            .import(Service::MyAnimeList, &ctl())
            .await
            .unwrap();
    });
    assert!(w.number("SELECT id FROM manga WHERE title='One Piece'") > 2);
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
    let al = tracker(
        Service::AniList,
        Endpoints::official(Service::AniList),
        Arc::default(),
    )
    .unwrap();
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
