//! Real JVM processes with an extension written for these tests.
mod common;

use common::*;
use std::{
    path::Path,
    process::Command,
    sync::Mutex,
    time::{Duration, Instant},
};
use sumiya_core::{
    ErrorKind, Feed, Field, FieldControl, FieldValue, PageArrival, Priority, SourceChapter,
    SourceManga,
};
use sumiya_jvm::{Artifact, Candidate, Isolation, Pool, WorkerState, retry_after};

fn search(query: &str) -> Feed {
    Feed::Search {
        query: query.into(),
        filters: Vec::new(),
    }
}
async fn first_title(pool: &Pool, at: &Artifact, feed: &Feed) -> sumiya_core::Result<String> {
    let page = pool.list(at, SITE, feed, 1, &now()).await?;
    Ok(page.items[0].title.clone())
}
fn process(pool: &Pool) -> u32 {
    pool.status()
        .workers
        .iter()
        .find_map(|w| w.process)
        .unwrap()
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn one_process_keeps_its_state_and_its_distance() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::Container);
    let at = artifact(dir.path(), "fixture.state");
    exec.block_on(async {
        let sources = pool.open(&at, &now()).await.unwrap();
        assert_eq!(sources.len(), 2);
        assert_eq!(
            (sources[1].language.as_str(), sources[1].latest),
            ("it", false)
        );
        assert_eq!(
            first_title(&pool, &at, &Feed::Popular).await.unwrap(),
            "Call 1"
        );
        assert_eq!(
            first_title(&pool, &at, &Feed::Popular).await.unwrap(),
            "Call 2"
        );
        let page = pool
            .list(&at, SITE, &Feed::Popular, 3, &now())
            .await
            .unwrap();
        assert!(!page.more);
        assert_eq!(page.items[0].genres, ["Action", "Comedy"]);

        let e = pool
            .list(&at, SITE, &Feed::Latest, 1, &now())
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Unsupported);
        let e = first_title(&pool, &at, &search("access"))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Unsupported);
        let e = first_title(&pool, &at, &search("say")).await.unwrap_err();
        assert_eq!(e.message_key(), "error-source-message");
        assert_eq!(e.args()[0].1, "Sign in on the site first");
        let e = first_title(&pool, &at, &search("parse")).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Corrupt);

        let manga = SourceManga {
            url: "/a".into(),
            title: "A title".into(),
            ..SourceManga::default()
        };
        let found = pool.details(&at, SITE, &manga, &now()).await.unwrap();
        assert_eq!(
            (found.manga.url.as_str(), found.manga.title.as_str()),
            ("/a", "A title")
        );
        assert_eq!(found.manga.description.as_deref(), Some("About A title"));
        assert_eq!(found.chapters[0].number, 10.1);

        // What the confinement keeps away.
        assert_eq!(pool.status().isolation, Isolation::Container);
        let private = dir.path().join("private.txt");
        std::fs::write(&private, "diary").unwrap();
        let read = search(&format!("read {}", private.display()));
        assert_eq!(
            first_title(&pool, &at, &read).await.unwrap(),
            "AccessDeniedException"
        );
        let own = pool.data_folder(&at.package).join("worker.want");
        let read = search(&format!("read {}", own.display()));
        assert!(
            first_title(&pool, &at, &read)
                .await
                .unwrap()
                .starts_with("read ")
        );
        assert_eq!(
            first_title(&pool, &at, &search("child")).await.unwrap(),
            "refused"
        );
        // An embedded browser is refused at once, not after a timeout.
        let start = Instant::now();
        let e = first_title(&pool, &at, &search("browser"))
            .await
            .unwrap_err();
        assert_eq!(e.message_key(), "error-source-browser", "{e:#}");
        assert!(start.elapsed() < Duration::from_secs(8));
        // The thread that failed still serves others.
        let e = first_title(&pool, &at, &search("browser"))
            .await
            .unwrap_err();
        assert_eq!(e.message_key(), "error-source-browser");
        // Checking the installed components announces Ready without replacing them.
        let before = process(&pool);
        assert!(!pool.set_runtime(Some(runtime())).await);
        assert_eq!(process(&pool), before);
        assert_eq!(pool.status().workers[0].restarts, 0);
    });
    let id = process(&pool);
    assert!(exec.shutdown(Duration::from_secs(10)));
    assert!(!common::is_alive(id));
    let exec = common::exec();
    let later = common::pool(&exec, dir.path(), Isolation::Container);
    exec.block_on(later.forget_containers()).unwrap();
    assert!(exec.shutdown(Duration::from_secs(10)));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn a_link_in_an_extension_folder_cannot_overwrite_a_private_file() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::Container);
    let at = artifact(dir.path(), "fixture.link");
    let own = pool.data_folder(&at.package);
    let private = dir.path().join("private");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(&private, "private").unwrap();
    std::os::unix::fs::symlink(&private, own.join("access.container")).unwrap();
    exec.block_on(pool.open(&at, &now())).unwrap();
    assert_eq!(std::fs::read_to_string(private).unwrap(), "private");
    assert!(exec.shutdown(Duration::from_secs(10)));
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn android_scripts_share_global_functions_and_variables_without_inheriting_strict_mode() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut path = runtime().classpath;
    path.insert(0, dir.path().to_owned());
    let path = std::env::join_paths(path).unwrap();
    output(
        jdk("javac")
            .args(["-proc:none", "-cp"])
            .arg(&path)
            .arg("-d")
            .arg(dir.path())
            .args(
                [
                    "sumiya/Away.java",
                    "sumiya/Client.java",
                    "sumiya/Wire.java",
                    "app/cash/quickjs/QuickJs.java",
                ]
                .map(|file| folder.join("java/android").join(file)),
            )
            .arg(folder.join("tests/fixture/Scripts.java")),
    );
    output(jdk("java").arg("-cp").arg(path).arg("sumiya.Scripts"));
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn android_restores_cookies_for_domains_with_dots() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut path = runtime().classpath;
    path.insert(0, dir.path().to_owned());
    let path = std::env::join_paths(path).unwrap();
    output(
        jdk("javac")
            .args(["-proc:none", "-cp"])
            .arg(&path)
            .arg("-d")
            .arg(dir.path())
            .args(
                ["CookieContext.java", "Preferences.java", "Away.java"]
                    .map(|file| folder.join("java/android/sumiya").join(file)),
            )
            .arg(folder.join("tests/fixture/Cookies.java")),
    );
    for action in ["save", "load"] {
        output(
            jdk("java")
                .arg("-cp")
                .arg(&path)
                .arg("sumiya.Cookies")
                .arg(dir.path().join("store.json"))
                .arg(action),
        );
    }
}

#[test]
fn runtime_availability_changes_only_when_the_components_are_checked() {
    use sumiya_jvm::{JvmRuntime, PoolConfig};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let runtime = JvmRuntime::new(dir, vec![dir.join("classes")]);
    std::fs::create_dir_all(runtime.jvm_dll.parent().unwrap()).unwrap();
    std::fs::write(&runtime.jvm_dll, []).unwrap();
    std::fs::create_dir(&runtime.classpath[0]).unwrap();
    let exec = exec();
    let pool = Pool::new(
        &exec,
        Some(runtime.clone()),
        PoolConfig {
            program: "none".into(),
            args: Vec::new(),
            cache: dir.into(),
            homes: dir.into(),
            limits: limits(Isolation::Container),
        },
    );
    std::fs::remove_file(&runtime.jvm_dll).unwrap();
    assert!(pool.is_available());
    assert!(exec.block_on(pool.set_runtime(Some(runtime))));
    assert!(!pool.is_available());
    assert!(exec.shutdown(Duration::from_secs(5)));
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn a_new_runtime_gets_its_own_class_archive() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let at = artifact(dir.path(), "fixture.archive");
    let pool = Pool::new(
        &exec,
        Some(runtime()),
        sumiya_jvm::PoolConfig {
            program: env!("CARGO_BIN_EXE_jvm-worker").into(),
            args: Vec::new(),
            cache: dir.path().join("cache"),
            homes: dir.path().join("homes"),
            limits: limits(Isolation::Container),
        },
    );
    exec.block_on(async {
        let archived = async || {
            pool.open(&at, &now()).await.unwrap();
            tokio::time::timeout(Duration::from_secs(30), async {
                while !pool.status().archived {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await
            .unwrap();
        };
        archived().await;
        let mut other = runtime();
        other.classpath.push(at.jar.clone());
        assert!(pool.set_runtime(Some(other)).await);
        assert!(!pool.status().archived);
        archived().await;
    });
    assert!(exec.shutdown(Duration::from_secs(10)));
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn a_manual_check_outlives_the_worker_that_received_it() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::Container);
    let at = artifact(dir.path(), "fixture.cookies");
    exec.block_on(async {
        pool.preferences(
            &at,
            SITE,
            vec![("address".into(), text("https://www.example.org"))],
            &now(),
        )
        .await
        .unwrap();
        let origin = pool.origin(&at, SITE, None, &now()).await.unwrap();
        let cookies = vec![sumiya_jvm::WebCookie {
            name: "check".into(),
            value: "passed".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            expires: None,
        }];
        assert_eq!(
            pool.import_cookies(&at, SITE, &origin, cookies, &now())
                .await
                .unwrap(),
            1
        );
        pool.retire(&at.package).await;
        assert_eq!(
            first_title(&pool, &at, &search("cookies")).await.unwrap(),
            "[check=passed]"
        );
        assert_eq!(
            first_title(&pool, &at, &search("renew")).await.unwrap(),
            "[check=renewed]"
        );
        pool.retire(&at.package).await;
        assert_eq!(
            first_title(&pool, &at, &search("cookies")).await.unwrap(),
            "[check=renewed]"
        );
    });
    assert!(exec.shutdown(Duration::from_secs(10)));
}

fn field<'a>(fields: &'a [Field], title: &str) -> &'a Field {
    fields
        .iter()
        .find(|f| f.title == title)
        .unwrap_or_else(|| panic!("{title}: {fields:?}"))
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn filters_and_preferences() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::Container);
    let at = artifact(dir.path(), "fixture.controls");
    exec.block_on(async {
        let fields = pool.filters(&at, SITE, &now()).await.unwrap();
        assert_eq!(fields[0].control, FieldControl::Label);
        let action = field(&fields, "Genre / Action");
        assert_eq!(action.control, FieldControl::Tri { value: 0 });
        assert!(matches!(&field(&fields, "Order").control, FieldControl::Select { value: 0, choices } if choices.len() == 4));
        // The next list has a new filter in front: everything moved by one place.
        let feed = Feed::Search {
            query: String::new(),
            filters: vec![
                (action.key.clone(), FieldValue::Select(2)),
                (field(&fields, "Kind").key.clone(), FieldValue::Select(1)),
                (field(&fields, "Order").key.clone(), FieldValue::Select(3)),
                (field(&fields, "Genre / Adult").key.clone(), FieldValue::Toggle(true)),
            ],
        };
        let state = pool.list(&at, SITE, &feed, 1, &now()).await.unwrap();
        let state: Vec<_> = state.items.iter().map(|m| m.title.as_str())
            .filter(|t| !t.starts_with("Filters") && !t.starts_with('=')).collect();
        assert_eq!(state, ["Late=false", "Kind=1", "Action=2", "Romance=0", "Adult=true", "Order=1false"]);
        let wrong = Feed::Search {
            query: String::new(),
            filters: vec![(action.key.clone(), FieldValue::Select(3))],
        };
        let e = pool.list(&at, SITE, &wrong, 1, &now()).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Invalid);

        let fields = pool.preferences(&at, SITE, Vec::new(), &now()).await.unwrap();
        assert_eq!(field(&fields, "Quality").summary.as_deref(), Some("Shows Low"));
        assert_eq!(field(&fields, "Skip / Second").control, FieldControl::Toggle { value: true });
        assert_eq!(field(&fields, "A note").control, FieldControl::Label);
        let edits = vec![
            ("pw".into(), text("hunter22")),
            ("quality".into(), FieldValue::Select(1)),
            ("skip#a".into(), FieldValue::Toggle(true)),
            // The extension refuses to turn this off.
            ("strict".into(), FieldValue::Toggle(false)),
        ];
        pool.preferences(&at, SITE, edits, &now()).await.unwrap();
        let before = process(&pool);
        pool.retire(&at.package).await;
        let fields = pool.preferences(&at, SITE, Vec::new(), &now()).await.unwrap();
        assert_ne!(process(&pool), before);
        let password = field(&fields, "Password");
        assert_eq!(
            password.control,
            FieldControl::Text { value: String::new(), secret: true, saved: true }
        );
        assert_eq!(password.summary, None);
        assert_eq!(field(&fields, "Quality").summary.as_deref(), Some("Shows High"));
        assert_eq!(field(&fields, "Skip / First").control, FieldControl::Toggle { value: true });
        assert_eq!(field(&fields, "Strict").control, FieldControl::Toggle { value: true });
        let e = pool.preferences(&at, SITE, vec![("nope".into(), text("x"))], &now()).await;
        assert_eq!(e.unwrap_err().kind(), ErrorKind::Invalid);
        pool.forget(&at.package).await.unwrap();
        assert!(!pool.data_folder(&at.package).exists());
    });
    exec.block_on(pool.forget_containers()).unwrap();
    assert!(exec.shutdown(Duration::from_secs(10)));
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn stopping_and_losing_a_process() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::Container);
    let at = artifact(dir.path(), "fixture.crash");
    exec.block_on(async {
        first_title(&pool, &at, &Feed::Popular).await.unwrap();
        let id = process(&pool);
        // Cancelled, and out of time.
        let ctl = now();
        let cancel = ctl.cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            cancel.cancel();
        });
        let start = Instant::now();
        let e = pool
            .list(&at, SITE, &search("sleep"), 1, &ctl)
            .await
            .unwrap_err();
        assert!(e.is_cancelled() && start.elapsed() < Duration::from_secs(1));
        let short = now().timeout(Duration::from_millis(300));
        let e = pool
            .list(&at, SITE, &search("sleep"), 1, &short)
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Timeout);
        assert_eq!(
            first_title(&pool, &at, &Feed::Popular).await.unwrap(),
            "Call 2"
        );
        assert_eq!(process(&pool), id);

        // Ended from outside, while a request is running: asked again by itself.
        let ask = tokio::spawn({
            let (pool, at) = (pool.clone(), at.clone());
            async move {
                let short = now().timeout(Duration::from_secs(4));
                pool.list(&at, SITE, &search("sleep"), 1, &short).await
            }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        common::end(id);
        assert_eq!(ask.await.unwrap().unwrap_err().kind(), ErrorKind::Timeout);
        assert_ne!(process(&pool), id);
        let status = pool.status();
        assert_eq!(
            (status.workers[0].restarts, status.workers[0].state),
            (1, WorkerState::Idle)
        );

        // It ends itself, twice: reported, and later requests still work.
        let e = first_title(&pool, &at, &search("exit")).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Worker);
        assert_eq!(
            first_title(&pool, &at, &Feed::Popular).await.unwrap(),
            "Call 1"
        );
        let e = first_title(&pool, &at, &search("memory"))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Worker, "{e:#}");
        assert!(pool.status().workers[0].restarts >= 5);
    });
    exec.block_on(pool.forget_containers()).unwrap();
    assert!(exec.shutdown(Duration::from_secs(10)));
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn retiring_a_busy_worker_does_not_restart_it() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::Container);
    let at = artifact(dir.path(), "fixture.retire");
    exec.block_on(async {
        pool.open(&at, &now()).await.unwrap();
        let feed = search("sleep");
        let ctl = now();
        let mut waiting = std::pin::pin!(pool.list(&at, SITE, &feed, 1, &ctl));
        tokio::select! {
            biased;
            _ = &mut waiting => panic!("the sleeping request returned"),
            () = std::future::ready(()) => {}
        }
        pool.retire(&at.package).await;
        let answer = tokio::time::timeout(Duration::from_secs(2), waiting)
            .await
            .unwrap();
        assert!(answer.unwrap_err().is_cancelled());
        assert!(pool.status().workers.is_empty());
        pool.forget_containers().await.unwrap();
    });
    assert!(exec.shutdown(Duration::from_secs(10)));
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn a_site_pause_follows_api_calls_and_picture_redirects_but_not_other_requests() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::LowIntegrity);
    let at = artifact(dir.path(), "fixture.pauses");
    let server = server();
    let address = server.address.replace("127.0.0.1", "www.example.org");
    exec.block_on(async {
        pool.preferences(&at, SITE, vec![("address".into(), text(&address))], &now())
            .await
            .unwrap();
        for query in ["coroutine", "observable", "without a response", "unrelated"] {
            let error = first_title(&pool, &at, &search(query)).await.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::RateLimited, "{query}: {error:?}");
            if matches!(query, "coroutine" | "observable") {
                assert!(
                    retry_after(&error).is_some_and(|t| t.as_secs() > 70),
                    "{query}: {error:?}"
                );
            } else {
                assert!(retry_after(&error).is_none(), "{query}: {error:?}");
            }
        }
        let chapter = SourceChapter {
            url: "/redirect".into(),
            title: "Redirect".into(),
            ..SourceChapter::default()
        };
        let error = pool
            .pages(&at, SITE, &chapter, 0, 1, dir.path(), &|_| {}, &now())
            .await
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::RateLimited);
        assert!(
            retry_after(&error).is_some_and(|t| t.as_secs() > 70),
            "{error:?}"
        );
    });
    assert!(exec.shutdown(Duration::from_secs(10)));
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn pages_arrive_as_files() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::Container);
    // The test server is on this computer, out of reach of a container.
    let at = Artifact {
        this_computer: true,
        ..artifact(dir.path(), "fixture.pages")
    };
    let server = server();
    let out = dir.path().join("chapter");
    std::fs::create_dir(&out).unwrap();
    exec.block_on(async {
        let edits = vec![("address".into(), text(&server.address))];
        pool.preferences(&at, SITE, edits, &now()).await.unwrap();
        assert_eq!(pool.status().workers[0].isolation, Isolation::LowIntegrity);
        let chapter = SourceChapter {
            url: "/chapter".into(),
            title: "One".into(),
            ..SourceChapter::default()
        };
        let seen = Mutex::new(Vec::new());
        let note = |a: PageArrival| {
            if let PageArrival::Page { index, .. } = a {
                assert!(out.join(format!("{index}.img")).is_file());
            }
            seen.lock().unwrap().push(a);
        };
        let count = pool
            .pages(&at, SITE, &chapter, 0, 1, &out, &note, &now())
            .await
            .unwrap();
        assert_eq!(count, 12);
        assert_eq!(std::fs::read(out.join("0.img")).unwrap(), image(0));
        let count = pool
            .pages(&at, SITE, &chapter, 1, 100, &out, &note, &now())
            .await
            .unwrap();
        assert_eq!(count, 12);
        for n in 0..12 {
            assert_eq!(
                std::fs::read(out.join(format!("{n}.img"))).unwrap(),
                image(n)
            );
        }
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 12);
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen[0], PageArrival::Count(12));
        assert_eq!(
            seen.iter()
                .filter(|a| matches!(a, PageArrival::Page { .. }))
                .count(),
            12
        );
        // The list of pages was asked once for both requests.
        assert!(
            server
                .asked
                .lock()
                .unwrap()
                .iter()
                .all(|p| p.ends_with("?list=1"))
        );

        let cover = pool
            .cover(&at, SITE, &format!("{}/image/3", server.address), &now())
            .await;
        assert_eq!(cover.unwrap(), image(3));
        let e = pool
            .cover(&at, SITE, &format!("{}/status/404", server.address), &now())
            .await;
        assert_eq!(e.unwrap_err().kind(), ErrorKind::NotFound);
        let limited = SourceChapter {
            url: "/status/429".into(),
            ..chapter.clone()
        };
        let e = pool
            .pages(&at, SITE, &limited, 0, 1, &out, &|_| {}, &now())
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::RateLimited);
        assert!(retry_after(&e).unwrap() > Duration::from_secs(70), "{e:?}");
        let e = first_title(&pool, &at, &search("status 429"))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::RateLimited);
        assert!(retry_after(&e).unwrap() > Duration::from_secs(70), "{e:?}");
        let e = first_title(&pool, &at, &search("status 429?bare"))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::RateLimited);
        assert!(retry_after(&e).is_none());
        let e = first_title(&pool, &at, &search("status 429?date"))
            .await
            .unwrap_err();
        assert!((86_390..=86_400).contains(&retry_after(&e).unwrap().as_secs()));
        let e = first_title(&pool, &at, &search("status 403"))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Challenge);
        assert!(e.args()[0].1.starts_with(&server.address));
        let e = first_title(&pool, &at, &search("status 500"))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Network);
        // Revoking access to this computer must replace the less confined worker,
        // even though the extension itself did not change.
        let shut = Artifact {
            this_computer: false,
            ..at.clone()
        };
        let before = server.asked.lock().unwrap().len();
        let start = Instant::now();
        let e = pool
            .cover(&shut, SITE, &format!("{}/image/3", server.address), &now())
            .await;
        let e = e.unwrap_err();
        println!(
            "this computer, from a container: {e} after {:?}",
            start.elapsed()
        );
        assert_eq!(e.message_key(), "error-source-this-computer");
        assert_eq!(server.asked.lock().unwrap().len(), before);
        assert_eq!(pool.status().workers[0].isolation, Isolation::Container);
    });
    exec.block_on(pool.forget_containers()).unwrap();
    assert!(exec.shutdown(Duration::from_secs(10)));
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn shared_folders_and_altered_files() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let mine = pool(&exec, dir.path(), Isolation::LowIntegrity);
    let theirs = pool(&exec, dir.path(), Isolation::LowIntegrity);
    let at = artifact(dir.path(), "fixture.shared");
    exec.block_on(async {
        assert_eq!(
            first_title(&mine, &at, &Feed::Popular).await.unwrap(),
            "Call 1"
        );
        // The other window waits until this worker has nothing to do, then gets the folder.
        let start = Instant::now();
        assert_eq!(
            first_title(&theirs, &at, &Feed::Popular).await.unwrap(),
            "Call 1"
        );
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{:?}",
            start.elapsed()
        );
        assert!(mine.status().workers.is_empty());
        assert_eq!(
            first_title(&mine, &at, &Feed::Popular).await.unwrap(),
            "Call 1"
        );

        // Removing the data in another window must first stop the current owner.
        let owner = process(&mine);
        theirs.forget(&at.package).await.unwrap();
        assert!(!is_alive(owner));
        assert!(!mine.data_folder(&at.package).exists());
        mine.open(&at, &now()).await.unwrap();

        // On Windows nobody can change the file of a running extension. A changed one does not
        // start, on any system.
        if cfg!(windows) {
            assert!(std::fs::write(&at.jar, b"other").is_err());
        }
        mine.retire(&at.package).await;
        let mut bytes = std::fs::read(&at.jar).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&at.jar, bytes).unwrap();
        let e = mine.open(&at, &now()).await.unwrap_err();
        assert_eq!(
            (e.kind(), e.message_key()),
            (ErrorKind::Integrity, "error-extension-altered")
        );
        let broken = Artifact {
            classes: "fixture.Missing".into(),
            ..artifact(dir.path(), "fixture.shared")
        };
        assert_eq!(
            mine.open(&broken, &now()).await.unwrap_err().kind(),
            ErrorKind::Load
        );
    });
    assert!(exec.shutdown(Duration::from_secs(10)));
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn automatic_warm_up_leaves_existing_workers_alone() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::Container);
    let at = artifact(dir.path(), "fixture.warm");
    let other = artifact(dir.path(), "fixture.other");
    let mut limits = limits(Isolation::Container);
    limits.workers = 0;
    pool.configure(limits);
    let (done, warmed) = std::sync::mpsc::channel();
    std::thread::spawn({
        let (pool, at) = (pool.clone(), at.clone());
        move || {
            pool.warm(&at);
            done.send(()).unwrap();
        }
    });
    warmed.recv_timeout(Duration::from_secs(5)).unwrap();
    exec.block_on(async {
        // Warming a second extension when the only place is reserved must not
        // displace the first one.
        limits.workers = 1;
        pool.configure(limits);
        pool.warm(&other);
        tokio::time::timeout(Duration::from_secs(10), async {
            while !pool
                .status()
                .workers
                .iter()
                .any(|w| w.package == at.package.as_str() && w.state == WorkerState::Idle)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let id = process(&pool);
        pool.retire(&other.package).await;
        assert_eq!(
            first_title(&pool, &at, &Feed::Popular).await.unwrap(),
            "Call 1"
        );
        assert_eq!(process(&pool), id);

        // A successful warm-up must not hide a changed entry point in the same JAR.
        let wrong = Artifact {
            classes: "fixture.Missing".into(),
            ..at.clone()
        };
        let e = pool.open(&wrong, &now()).await.unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Load);
        pool.forget_containers().await.unwrap();
    });
    assert!(exec.shutdown(Duration::from_secs(10)));
}

#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn room_for_few_processes() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::Container);
    let mut limits = limits(Isolation::Container);
    limits.workers = 2;
    pool.configure(limits);
    let all: Vec<_> = (0..4)
        .map(|n| artifact(dir.path(), &format!("fixture.room{n}")))
        .collect();
    exec.block_on(async {
        for at in &all {
            first_title(&pool, at, &Feed::Popular).await.unwrap();
            assert!(
                pool.status()
                    .workers
                    .iter()
                    .filter(|w| w.process.is_some())
                    .count()
                    <= 2
            );
        }
        // The two used last are still there.
        assert_eq!(
            first_title(&pool, &all[3], &Feed::Popular).await.unwrap(),
            "Call 2"
        );
        assert_eq!(
            first_title(&pool, &all[2], &Feed::Popular).await.unwrap(),
            "Call 2"
        );
        // Both busy: a background request waits, the page on screen does not.
        let busy: Vec<_> = all[2..]
            .iter()
            .cloned()
            .map(|at| {
                let pool = pool.clone();
                tokio::spawn(async move {
                    let short = now().timeout(Duration::from_secs(3));
                    pool.list(&at, SITE, &search("sleep"), 1, &short).await
                })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let start = Instant::now();
        first_title(&pool, &all[0], &Feed::Popular).await.unwrap();
        assert!(start.elapsed() < Duration::from_millis(2500));
        let later = sumiya_core::Ctl::new(Priority::Background);
        let asleep = pool.list(&all[1], SITE, &Feed::Popular, 1, &later).await;
        assert!(asleep.is_ok());
        for task in busy {
            assert_eq!(task.await.unwrap().unwrap_err().kind(), ErrorKind::Timeout);
        }
        limits.idle = Duration::from_millis(100);
        pool.configure(limits);
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(pool.status().workers.is_empty());
    });
    exec.block_on(pool.forget_containers()).unwrap();
    assert!(exec.shutdown(Duration::from_secs(10)));
    assert!(Path::new(dir.path()).exists());
}

/// The way of a package that comes as Android code only: nothing of it runs, and what reads
/// it is confined too.
#[test]
#[ignore = "needs the Java runtime in runtime/"]
fn packages_are_checked_and_converted() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::Container);
    let stage = pool.staging().unwrap();
    let (apk, key) = common::package(stage.path(), "fixture.small", 7);
    let candidate = Candidate {
        package: "fixture.small".into(),
        version: 7,
        key,
        apk,
        jar: None,
    };
    exec.block_on(async {
        let found = pool.verify(&candidate, &now()).await.unwrap();
        assert!(found.converted);
        assert_eq!(found.classes, "fixture.Small");
        let jar = std::fs::File::open(&found.jar).unwrap();
        let mut jar = zip::ZipArchive::new(jar).unwrap();
        assert!(jar.by_name("fixture/Small.class").unwrap().size() > 100);

        let refused = async |candidate: Candidate| {
            let e = pool.verify(&candidate, &now()).await.unwrap_err();
            let kinds = [ErrorKind::Integrity, ErrorKind::Corrupt];
            assert!(kinds.contains(&e.kind()), "{e:#}");
        };
        refused(Candidate {
            version: 8,
            ..candidate.clone()
        })
        .await;
        refused(Candidate {
            key: "00".repeat(32),
            ..candidate.clone()
        })
        .await;
        let mut bytes = std::fs::read(&candidate.apk).unwrap();
        bytes[60] ^= 1;
        std::fs::write(&candidate.apk, bytes).unwrap();
        refused(candidate).await;
    });
    exec.block_on(pool.forget_containers()).unwrap();
    assert!(exec.shutdown(Duration::from_secs(10)));
}

/// Stop all threads of a process without ending it.
fn freeze(id: u32) {
    if !cfg!(windows) {
        let done = Command::new("kill")
            .args(["-STOP", &id.to_string()])
            .status();
        assert!(done.unwrap().success());
        return;
    }
    let script = format!(
        "Add-Type -Namespace W -Name N -MemberDefinition '[DllImport(\"ntdll.dll\")] public static extern int NtSuspendProcess(System.IntPtr p);'; [W.N]::NtSuspendProcess((Get-Process -Id {id}).Handle)"
    );
    let done = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
}

#[test]
#[ignore = "needs the Java runtime in runtime/, takes 45 seconds"]
fn a_frozen_process_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let exec = exec();
    let pool = pool(&exec, dir.path(), Isolation::Container);
    let at = artifact(dir.path(), "fixture.frozen");
    exec.block_on(async {
        first_title(&pool, &at, &Feed::Popular).await.unwrap();
        let id = process(&pool);
        freeze(id);
        let start = Instant::now();
        let long = now().timeout(Duration::from_secs(90));
        let page = pool
            .list(&at, SITE, &Feed::Popular, 1, &long)
            .await
            .unwrap();
        println!("answered by another process after {:?}", start.elapsed());
        assert_eq!(page.items[0].title, "Call 1");
        assert_ne!(process(&pool), id);
        assert!(start.elapsed() < Duration::from_secs(45));
    });
    exec.block_on(pool.forget_containers()).unwrap();
    assert!(exec.shutdown(Duration::from_secs(10)));
}
