//! The whole way with a real repository and real sites. Profiles are temporary; the
//! fingerprint is the one in docs/BUILD.md.
use std::{
    path::Path,
    process::Command,
    sync::Mutex,
    time::{Duration, Instant},
};
use sumiya_core::{
    ContentHash, ErrorKind, Event, Feed, FieldControl, FieldValue, PageArrival, Result,
    SourceChapter, SourceGateway, SourceId, SourceManga,
};
use sumiya_database::params;
use sumiya_extensions::{CatalogQuery, Extensions, Phase, Removal, WebTexts};
use sumiya_jvm::{Artifact, Candidate};

mod common;
use common::*;

async fn popular(x: &Extensions, source: SourceId) -> Result<Vec<SourceManga>> {
    Ok(x.list(source, &Feed::Popular, 1, &now()).await?.items)
}
/// Bring pages and make sure each is a picture.
async fn pages(
    x: &Extensions,
    source: SourceId,
    chapter: &SourceChapter,
    first: u32,
    limit: u32,
    dir: &Path,
) -> u32 {
    std::fs::create_dir_all(dir).unwrap();
    let seen = Mutex::new(Vec::new());
    let note = |a| seen.lock().unwrap().push(a);
    let count = x
        .pages(source, chapter, first, limit, dir, &note, &now())
        .await
        .unwrap();
    let seen = seen.into_inner().unwrap();
    assert!(seen.contains(&PageArrival::Count(count)));
    for index in first..count.min(first + limit) {
        assert!(
            seen.iter()
                .any(|a| matches!(a, PageArrival::Page { index: i, .. } if *i == index))
        );
        let file = dir.join(format!("{index}.img"));
        let size = image::ImageReader::open(&file)
            .unwrap()
            .with_guessed_format()
            .unwrap()
            .into_dimensions();
        assert!(size.unwrap().0 > 50, "{}", file.display());
    }
    count
}

#[test]
#[ignore = "Keiyoushi's repository and Pepper&Carrot, needs the runtime"]
fn pepper_from_the_repository_to_the_page_and_away() {
    let p = Profile::new();
    let x = &p.extensions;
    p.exec.block_on(async {
        let seen = x.preview(INDEX, &now()).await.unwrap();
        assert_eq!(seen.fingerprint, KEY);
        assert!(seen.extensions > 1000 && seen.known.is_none());
        assert!(x.repositories().unwrap().is_empty());
        let e = x
            .add_repository(INDEX, &"0".repeat(64), &now())
            .await
            .unwrap_err();
        assert_eq!(e.message_key(), "error-repository-key");
        let repo = x.add_repository(INDEX, KEY, &now()).await.unwrap();
        assert_eq!(repo.extensions, seen.extensions);
        // The second time the server only says that nothing changed.
        let start = Instant::now();
        x.refresh(repo.id, &now()).await.unwrap();
        println!("refresh without news: {:?}", start.elapsed());
        let query = CatalogQuery {
            text: "pepper carrot".into(),
            languages: vec!["it".into()],
            ..CatalogQuery::default()
        };
        let start = Instant::now();
        let found = x.available(&query).unwrap();
        println!("first search of the catalogue: {:?}", start.elapsed());
        let start = Instant::now();
        assert_eq!(x.available(&query).unwrap(), found);
        println!("next search of the catalogue: {:?}", start.elapsed());
        assert_eq!(found[0].package, package("all.peppercarrot"));

        let phases = Mutex::new(Vec::new());
        let start = Instant::now();
        let one = x
            .install(
                repo.id,
                &found[0].package,
                &|p| phases.lock().unwrap().push(p),
                &now(),
            )
            .await
            .unwrap();
        println!("installation: {:?}", start.elapsed());
        let phases = phases.into_inner().unwrap();
        assert!(matches!(phases[0], Phase::Downloading { .. }));
        assert_eq!(
            phases[phases.len() - 2..],
            [Phase::Verifying, Phase::Loading]
        );
        assert!(one.code_bytes > 10_000 && one.previous.is_none() && one.update.is_none());
        let source = one.sources[0].id;
        let e = x.remove_repository(repo.id).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Conflict);

        let book = popular(x, source)
            .await
            .unwrap()
            .into_iter()
            .find(|m| m.url == "en")
            .unwrap();
        let start = Instant::now();
        popular(x, source).await.unwrap();
        assert!(start.elapsed() < Duration::from_millis(20), "remembered");
        let details = x.details(source, &book, &now()).await.unwrap();
        assert!(!details.manga.title.is_empty());
        let chapter = details.chapters.last().unwrap();
        let dir = p.paths.temp().join("one");
        let count = pages(x, source, chapter, 0, 1, &dir).await;
        assert!(count > 1);
        assert_eq!(pages(x, source, chapter, 1, 100, &dir).await, count);
        let cover = x
            .cover(source, book.cover.as_deref().unwrap(), &now())
            .await
            .unwrap();
        assert!(image::guess_format(&cover).is_ok());

        // A file changed behind our back is not run; installing again repairs it.
        x.pool().retire(&one.package).await;
        let jar = std::fs::read_dir(p.paths.extensions())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let good = std::fs::read(&jar).unwrap();
        std::fs::write(&jar, b"corrupt").unwrap();
        x.forget_answers(None);
        let e = popular(x, source).await.unwrap_err();
        assert_eq!(
            (e.kind(), e.message_key()),
            (ErrorKind::Integrity, "error-extension-altered")
        );
        x.install(repo.id, &one.package, &|_| {}, &now())
            .await
            .unwrap();
        assert_eq!(std::fs::read(&jar).unwrap(), good);
        assert!(!popular(x, source).await.unwrap().is_empty());

        // Choices and health.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let info = x.source(source).unwrap();
        assert!(info.health.successes >= 4 && info.health.latency_ms.is_some());
        assert_eq!(
            info.health.last_error.as_deref(),
            None,
            "our own file is not the site's fault"
        );
        x.set_favorite(source, true).unwrap();
        x.set_enabled(&one.package, false, &now()).await.unwrap();
        assert!(x.sources().unwrap().is_empty());
        x.forget_answers(None);
        let e = popular(x, source).await.unwrap_err();
        assert_eq!(e.message_key(), "error-extension-disabled");
        x.set_enabled(&one.package, true, &now()).await.unwrap();
        assert!(x.sources().unwrap()[0].favorite);
        let mut settings = p.db.settings().unwrap();
        settings.network.offline = true;
        x.configure(&settings);
        assert_eq!(
            popular(x, source).await.unwrap_err().kind(),
            ErrorKind::Offline
        );
        settings.network.offline = false;
        x.configure(&settings);

        // Gone, but what the reader had stays.
        p.db.write(|tx| {
            tx.execute(
                "INSERT INTO manga(package,source,url,title,favorite) VALUES(?,?,?,?,1)",
                params![one.package.as_str(), source.get(), book.url, book.title],
            )?;
            Ok(())
        })
        .unwrap();
        x.uninstall(&one.package, Removal::Everything, &now())
            .await
            .unwrap();
        assert!(!jar.exists() && x.installed().unwrap().is_empty());
        assert!(!x.pool().data_folder(&one.package).exists());
        let titles: i64 =
            p.db.read(|db| Ok(db.query_row("SELECT count(*) FROM manga", [], |r| r.get(0))?))
                .unwrap();
        assert_eq!(titles, 1);
        assert_eq!(
            popular(x, source).await.unwrap_err().message_key(),
            "error-source-missing"
        );
        x.remove_repository(repo.id).unwrap();
        assert!(p.events.drain().contains(&Event::Extensions));
    });
    p.end();
}

#[test]
#[ignore = "Keiyoushi's repository and Pepper&Carrot, needs the runtime"]
fn going_back_to_the_version_before() {
    let p = Profile::new();
    let x = &p.extensions;
    p.exec.block_on(async {
        let source = p.install("all.peppercarrot").await[0];
        let name = package("all.peppercarrot");
        let before = x.installed().unwrap().remove(0);
        // An update whose entry point does not exist, with the real file.
        let break_it = || {
            p.db.write(|tx| {
                tx.execute_batch(
                    "INSERT INTO predecessor(package,repo,version,hash,classes,sources)
                        SELECT package,repo,version,hash,classes,sources FROM install;
                     UPDATE install SET version=version+1,classes='missing.Entrypoint';",
                )?;
                Ok(())
            })
            .unwrap();
        };
        break_it();
        assert_eq!(
            x.installed().unwrap()[0].previous.as_ref().unwrap().version,
            before.version
        );
        x.pool().retire(&name).await;
        assert!(!popular(x, source).await.unwrap().is_empty());
        let after = x.installed().unwrap().remove(0);
        assert_eq!((after.version, after.previous), (before.version, None));
        assert_eq!(
            p.db.get::<i64>(&format!("extension/skip/{name}")).unwrap(),
            Some(before.version + 1)
        );
        assert!(
            p.events
                .drain()
                .iter()
                .any(|e| matches!(e, Event::Notice(n) if n.key == "notice-extension-restored"))
        );

        // The same by hand, and an error when there is nothing to go back to.
        p.db.write(|tx| {
            tx.execute_batch(
                "INSERT INTO predecessor(package,repo,version,hash,classes,sources)
                    SELECT package,repo,version-5,hash,classes,sources FROM install;",
            )?;
            Ok(())
        })
        .unwrap();
        let back = x.roll_back(&name, &now()).await.unwrap();
        assert_eq!(back.version, before.version - 5);
        assert!(back.update.is_some());
        assert_eq!(x.updates().unwrap(), 1);
        assert_eq!(
            x.roll_back(&name, &now()).await.unwrap_err().kind(),
            ErrorKind::NotFound
        );
        // Not again by itself, but when the reader asks.
        let mut settings = p.db.settings().unwrap();
        settings.updates.extensions = true;
        x.configure(&settings);
        x.update_automatically(&now()).await.unwrap();
        assert_eq!(x.installed().unwrap()[0].version, before.version - 5);
        let done = x.update_all(&now()).await.unwrap();
        assert_eq!(done[0].1.as_ref().unwrap().version, before.version);
        x.set_pinned(&name, true, &now()).await.unwrap();
        assert_eq!(x.updates().unwrap(), 0);
    });
    p.end();
}

#[test]
#[ignore = "Keiyoushi's repository and Webtoons, needs the runtime"]
fn webtoons_with_filters_and_a_lost_process() {
    let p = Profile::new();
    let x = &p.extensions;
    p.exec.block_on(async {
        p.install("all.webtoons").await;
        let source = p.source("en");
        let filters = x.filters(source, &now()).await.unwrap();
        let kind = filters.iter().find(|f| f.title == "Type").unwrap();
        let FieldControl::Select { choices, .. } = &kind.control else {
            panic!("{kind:?}")
        };
        let canvas = choices.iter().position(|c| c == "Canvas").unwrap() as i64;
        let feed = Feed::Search {
            query: "Pepper Prowler".into(),
            filters: vec![(kind.key.clone(), FieldValue::Select(canvas))],
        };
        let found = x.list(source, &feed, 1, &now()).await.unwrap();
        let book = found
            .items
            .iter()
            .find(|m| m.title == "Pepper Prowler")
            .unwrap();
        let details = x.details(source, book, &now()).await.unwrap();
        let chapter = details.chapters.last().unwrap();
        assert!(pages(x, source, chapter, 0, 1, &p.paths.temp().join("web")).await > 0);

        // Cookies of a manual check reach the extension, if they are for its site.
        x.browser(
            env!("CARGO_BIN_EXE_extension-host").into(),
            vec!["--agree".into()],
        );
        let texts = WebTexts {
            title: String::new(),
            question: String::new(),
        };
        let page = Some("https://webtoons.com/challenge");
        assert_eq!(x.web_check(source, page, &texts, &now()).await.unwrap(), 1);
        assert!(!popular(x, source).await.unwrap().is_empty());

        // Given up while running: the answer comes at once and the process lives on.
        let status = x.pool().status();
        let id = status
            .workers
            .iter()
            .find(|w| w.package.ends_with("webtoons"))
            .and_then(|w| w.process)
            .unwrap();
        let ctl = now();
        let cancel = ctl.cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            cancel.cancel();
        });
        let start = Instant::now();
        let e = x.list(source, &Feed::Popular, 2, &ctl).await.unwrap_err();
        assert!(e.is_cancelled() && start.elapsed() < Duration::from_millis(500));
        assert!(!popular(x, source).await.unwrap().is_empty());

        // Killed from outside: the next request does not notice.
        let mut end = if cfg!(windows) {
            let mut end = Command::new("taskkill");
            end.args(["/F", "/PID"]);
            end
        } else {
            let mut end = Command::new("kill");
            end.arg("-KILL");
            end
        };
        assert!(end.arg(id.to_string()).output().unwrap().status.success());
        x.forget_answers(None);
        let start = Instant::now();
        assert!(!popular(x, source).await.unwrap().is_empty());
        println!("first request after a crash: {:?}", start.elapsed());
    });
    p.end();
}

#[test]
#[ignore = "Keiyoushi's repository and MangaDex, needs the runtime"]
fn mangadex_keeps_its_settings() {
    let p = Profile::new();
    let x = &p.extensions;
    p.exec.block_on(async {
        p.install("all.mangadex").await;
        let source = p.source("en");
        let quality = |fields: &[sumiya_core::Field]| {
            let f = fields
                .iter()
                .find(|f| f.key == "thumbnailQuality_en")
                .unwrap();
            let FieldControl::Select { value, .. } = f.control else {
                panic!("{f:?}")
            };
            value
        };
        let before = x.preferences(source, &now()).await.unwrap();
        assert_eq!(quality(&before), 0);
        let edits = vec![("thumbnailQuality_en".into(), FieldValue::Select(1))];
        let after = x.set_preferences(source, edits, &now()).await.unwrap();
        assert_eq!(quality(&after), 1);
        x.pool().retire(&package("all.mangadex")).await;
        assert_eq!(quality(&x.preferences(source, &now()).await.unwrap()), 1);
        let found = popular(x, source).await.unwrap();
        assert!(
            found[0].cover.as_ref().unwrap().contains(".512."),
            "{:?}",
            found[0].cover
        );
        let latest = x.list(source, &Feed::Latest, 1, &now()).await.unwrap();
        assert!(!latest.items.is_empty());
        // A row that is not true any more is put right by the next start.
        p.db.write(|tx| {
            tx.execute(
                "UPDATE source SET latest=0,name='Old name' WHERE id=?",
                [source.get()],
            )?;
            Ok(())
        })
        .unwrap();
        x.set_preferences(
            source,
            vec![("thumbnailQuality_en".into(), FieldValue::Select(0))],
            &now(),
        )
        .await
        .unwrap();
        let start = Instant::now();
        while x.source(source).unwrap().name != "MangaDex" {
            assert!(start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(x.source(source).unwrap().latest);
        x.start();
    });
    p.end();
}

#[test]
#[ignore = "Keiyoushi's repository, needs the runtime"]
fn altered_packages_are_refused() {
    let p = Profile::new();
    let x = &p.extensions;
    p.exec.block_on(async {
        let store = ext_repo::fetch(x.http(), INDEX, &Default::default(), &now())
            .await
            .unwrap()
            .unwrap()
            .0;
        let name = package("all.peppercarrot");
        let list = store.extension_list.unwrap().extensions;
        let entry = list
            .iter()
            .find(|e| e.package_name == name.as_str())
            .unwrap();
        let assets = entry.resources.clone().unwrap();
        let stage = x.pool().staging().unwrap();
        let (apk, jar) = (
            stage.path().join("source.apk"),
            stage.path().join("source.jar"),
        );
        let get = async |url: &str, to: &Path| {
            x.http()
                .download(url, to, None, 48 << 20, &|_, _| {}, &now())
                .await
                .unwrap();
        };
        get(&assets.apk_url, &apk).await;
        get(assets.jar_url.as_ref().unwrap(), &jar).await;
        let good = Candidate {
            package: name.clone(),
            version: entry.version_code,
            key: KEY.into(),
            apk: apk.clone(),
            jar: Some(jar.clone()),
        };
        x.pool().verify(&good, &now()).await.unwrap();
        let refused = async |c: Candidate| {
            let e = x.pool().verify(&c, &now()).await.unwrap_err();
            assert_eq!(e.kind(), ErrorKind::Integrity, "{e:#}");
        };
        refused(Candidate {
            key: "0".repeat(64),
            ..good.clone()
        })
        .await;
        refused(Candidate {
            version: good.version + 1,
            ..good.clone()
        })
        .await;
        refused(Candidate {
            package: package("all.webtoons"),
            ..good.clone()
        })
        .await;
        // One byte of the code changed, in each of the two files.
        for file in [&jar, &apk] {
            let whole = std::fs::read(file).unwrap();
            let mut other = whole.clone();
            other[whole.len() / 3] ^= 0x40;
            std::fs::write(file, other).unwrap();
            refused(good.clone()).await;
            std::fs::write(file, whole).unwrap();
        }
        // Without a published JAR the Android code is converted.
        let start = Instant::now();
        let made = x
            .pool()
            .verify(&Candidate { jar: None, ..good }, &now())
            .await
            .unwrap();
        assert!(made.converted && made.jar.is_file());
        println!("conversion: {:?}", start.elapsed());
        let at = Artifact {
            package: name,
            hash: ContentHash::of(&std::fs::read(&made.jar).unwrap()),
            jar: made.jar,
            classes: made.classes,
            this_computer: false,
        };
        // Whether converted code can be loaded depends on the extension.
        println!(
            "converted code: {:?}",
            x.pool().open(&at, &now()).await.map(|s| s.len())
        );
    });
    p.end();
}

/// `SUMIYA_OLD_PROFILE` names a folder version 0.2 has used, with Webtoons installed. It is
/// copied, not touched.
#[test]
#[ignore = "needs a profile of version 0.2, Webtoons and the runtime"]
fn a_profile_of_version_0_2() {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap().flatten() {
            let to = to.join(entry.file_name());
            if entry.path().is_dir() {
                copy(&entry.path(), &to);
            } else {
                std::fs::copy(entry.path(), to).unwrap();
            }
        }
    }
    let old = std::env::var_os("SUMIYA_OLD_PROFILE").expect("SUMIYA_OLD_PROFILE");
    let dir = tempfile::tempdir().unwrap();
    copy(Path::new(&old), dir.path());
    let p = Profile::in_folder(dir);
    let x = &p.extensions;
    p.exec.block_on(async {
        // Known without asking anyone: the catalogue and the installed extensions.
        assert_eq!(x.repositories().unwrap()[0].fingerprint, KEY);
        assert!(x.available(&CatalogQuery::default()).unwrap().len() > 1000);
        let installed = x.installed().unwrap();
        let one = installed
            .iter()
            .find(|i| i.package == package("all.webtoons"))
            .unwrap();
        assert_eq!(one.name, "Webtoons.com");
        assert!(one.sources.len() > 5 && one.data_bytes > 0);
        let source = p.source("en");
        assert!(!popular(x, source).await.unwrap().is_empty());
        println!(
            "{:?}",
            x.refresh(x.repositories().unwrap()[0].id, &now())
                .await
                .unwrap()
        );
    });
    p.end();
}
