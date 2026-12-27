//! The catalogue: what is asked, when it is not asked, and what becomes of the answers.
mod common;
use common::*;
use serde_json::{Value, json};
use sumiya_core::{ContentKind, ErrorKind, Publication};
use sumiya_library::{FieldEdit, MangaField};
use sumiya_metadata::{Asked, Discover, Enricher, Format, RelationKind};

fn berserk() -> Value {
    json!({
        "id": 30002, "idMal": 2, "title": {"romaji": "Berserk", "english": "Berserk", "native": "ベルセルク"},
        "synonyms": ["Kentarou Miura's Berserk", null], "format": "MANGA", "status": "RELEASING", "countryOfOrigin": "JP",
        "isAdult": false, "startDate": {"year": 1989}, "chapters": null, "volumes": null, "genres": ["Action", "Horror"],
        "averageScore": 93, "popularity": 250000, "description": "Guts, a former mercenary.<br>~!spoiler!~",
        "siteUrl": "https://anilist.co/manga/30002", "bannerImage": "http://unsafe.example/b.jpg",
        "coverImage": {"extraLarge": "https://img.example/x.jpg", "large": null, "color": "#e45d35"},
        "tags": [{"name": "Revenge", "rank": 95, "isMediaSpoiler": false, "isGeneralSpoiler": false},
                 {"name": "Tragedy", "rank": 90, "isMediaSpoiler": true, "isGeneralSpoiler": false},
                 {"name": "Pirates", "rank": 20, "isMediaSpoiler": false, "isGeneralSpoiler": false}],
        "staff": {"edges": [{"role": "Story & Art", "node": {"name": {"full": "Kentarou Miura", "native": "三浦建太郎"}}}, null]},
        "relations": {"edges": [{"relationType": "ADAPTATION", "node": {"id": 33, "type": "ANIME", "title": {"romaji": "Kenpuu Denki Berserk"}}}]},
        "recommendations": {"nodes": [{"mediaRecommendation": {"id": 30642, "type": "MANGA", "format": "MANGA", "title": {"english": "Vinland Saga"}}}, {"mediaRecommendation": null}]}
    })
}
fn page(items: Vec<Value>) -> Reply {
    (
        200,
        "",
        json!({"data": {"Page": {"pageInfo": {"hasNextPage": true}, "media": items}}}).to_string(),
    )
}

#[test]
fn answers_are_understood_and_kept() {
    let p = Profile::new();
    let server = Server::start(&p.exec, |_| {
        page(vec![berserk(), Value::Null, json!({"id": 5})])
    });
    let cat = p.catalogue(&server);
    p.exec.block_on(async {
        let found = cat
            .search(" berserk ", false, 1, Asked::ByReader, &ctl())
            .await
            .unwrap();
        assert!(found.more);
        assert_eq!(found.items.len(), 2);
        let e = &found.items[0];
        assert_eq!(
            (e.brief.id, e.myanimelist, e.brief.year),
            (30002, Some(2), Some(1989))
        );
        assert_eq!(
            (e.brief.kind, e.brief.publication, e.brief.format),
            (ContentKind::Manga, Publication::Ongoing, Format::Manga)
        );
        assert_eq!((e.brief.tint, e.brief.score), (Some(0xe4_5d35), Some(93)));
        assert_eq!(e.description.as_deref(), Some("Guts, a former mercenary."));
        assert_eq!(e.banner, None);
        assert_eq!(e.authors(), ["Kentarou Miura"]);
        assert_eq!(e.synonyms.len(), 1);
        assert_eq!(e.recommendations[0].titles.best(), "Vinland Saga");
        assert_eq!(
            (e.relations[0].kind, e.relations[0].entry.format),
            (RelationKind::Adaptation, Format::Animation)
        );
        // A second look does not ask again.
        cat.search("berserk", false, 1, Asked::ByReader, &ctl())
            .await
            .unwrap();
        assert_eq!(server.count(), 1);
        cat.search("berserk", true, 1, Asked::ByReader, &ctl())
            .await
            .unwrap();
        assert_eq!(server.count(), 2);
        cat.discover(Discover::New, Some("Drama"), 2, Asked::ByReader, &ctl())
            .await
            .unwrap();
        assert!(
            cat.search("  ", false, 1, Asked::ByReader, &ctl())
                .await
                .unwrap()
                .items
                .is_empty()
        );
    });
    let bodies = server.bodies.lock().unwrap();
    assert_eq!(
        bodies[0]["variables"],
        json!({"search": "berserk", "page": 1, "perPage": 30, "adult": false})
    );
    assert_eq!(
        bodies[1]["variables"],
        json!({"search": "berserk", "page": 1, "perPage": 30})
    );
    let list = &bodies[2]["variables"];
    assert_eq!(
        (
            list["genre"].as_str(),
            list["page"].as_i64(),
            list["status"].as_str()
        ),
        (Some("Drama"), Some(2), Some("RELEASING"))
    );
    assert!(list["after"].as_i64() < list["before"].as_i64());
}

#[test]
fn refresh_asks_again_before_the_cached_list_expires() {
    let p = Profile::new();
    let server = Server::start(&p.exec, |_| page(vec![berserk()]));
    let cat = p.catalogue(&server);
    for asked in [Asked::ByReader, Asked::Refresh, Asked::ByReader] {
        p.exec
            .block_on(cat.discover(Discover::Popular, None, 1, asked, &ctl()))
            .unwrap();
    }
    assert_eq!(server.count(), 2);
}

#[test]
fn nothing_leaves_when_it_should_not() {
    let p = Profile::new();
    let server = Server::start(&p.exec, |_| page(vec![berserk()]));
    let cat = p.catalogue(&server);
    let ask = |asked| {
        p.exec
            .block_on(cat.search("berserk", false, 1, asked, &ctl()))
    };
    let e = ask(Asked::InBackground).unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Permission, "error-catalogue-off")
    );
    p.settings(|s| s.network.offline = true);
    assert_eq!(ask(Asked::ByReader).unwrap_err().kind(), ErrorKind::Offline);
    assert_eq!(server.count(), 0);
    p.settings(|s| {
        s.network.offline = false;
        s.network.catalogues = true;
    });
    // Settings are live even before the background save reaches the database.
    assert!(!p.db.settings().unwrap().network.catalogues);
    ask(Asked::InBackground).unwrap();
    assert_eq!(server.count(), 1);
    // What was seen before can be seen again without a connection, however old.
    p.db.write(|tx| Ok(tx.execute("UPDATE http_cache SET expires=0", [])?))
        .unwrap();
    p.settings(|s| s.network.offline = true);
    assert_eq!(ask(Asked::ByReader).unwrap().items.len(), 1);
    assert_eq!(server.count(), 1);
}

#[test]
fn failures_are_told_apart() {
    let p = Profile::new();
    let server = Server::start(&p.exec, |body| {
        let error = |status: u16, m: &str| {
            (
                status,
                "",
                json!({"data": null, "errors": [{"message": m, "status": status}]}).to_string(),
            )
        };
        match body["variables"]["search"].as_str() {
            Some("closed") => error(403, "The AniList API has been temporarily disabled"),
            Some("gone") => error(404, "Not Found."),
            Some("quiet") => (
                200,
                "",
                json!({"data": null, "errors": [{"message": "Not Found.", "status": 404}]})
                    .to_string(),
            ),
            Some("odd") => (200, "", "<html>".into()),
            Some("busy") => (429, "Retry-After: 45\r\n", "{}".into()),
            _ => page(vec![berserk()]),
        }
    });
    let cat = p.catalogue(&server);
    let ask = |q: &str| {
        p.exec
            .block_on(cat.search(q, false, 1, Asked::ByReader, &ctl()))
    };
    let e = ask("closed").unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key()),
        (ErrorKind::Network, "error-catalogue-down")
    );
    assert_eq!(ask("gone").unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(ask("quiet").unwrap_err().kind(), ErrorKind::NotFound);
    assert_eq!(ask("odd").unwrap_err().kind(), ErrorKind::Corrupt);
    ask("fine").unwrap();
    let e = ask("busy").unwrap_err();
    assert_eq!(
        (e.kind(), e.message_key(), e.args()),
        (
            ErrorKind::RateLimited,
            "error-catalogue-busy",
            &[("seconds", "45".to_owned())][..]
        )
    );
    // The pause is respected without asking: the service blocks those who do not.
    assert!(
        p.closed
            .lock()
            .unwrap()
            .is_some_and(|t| t > std::time::Instant::now())
    );
    let count = server.count();
    assert_eq!(ask("other").unwrap_err().kind(), ErrorKind::RateLimited);
    assert_eq!(server.count(), count);
    // An answer from before is better than none.
    p.db.write(|tx| Ok(tx.execute("UPDATE http_cache SET expires=0", [])?))
        .unwrap();
    assert_eq!(ask("fine").unwrap().items.len(), 1);
}

#[test]
fn enrichment_changes_only_what_was_accepted() {
    let p = Profile::new();
    let mut other = berserk();
    other["id"] = 99.into();
    other["title"] = json!({"romaji": "Berserk of Gluttony"});
    other["synonyms"] = json!([]);
    let single = berserk();
    let server = Server::start(&p.exec, move |body| {
        if body["variables"]["id"].is_i64() {
            (200, "", json!({"data": {"Media": single}}).to_string())
        } else {
            page(vec![other.clone(), berserk()])
        }
    });
    let id = p.title(7, "BERSERK", Some("Miura Kentaro"));
    let enricher = Enricher::new(p.lib.clone(), p.catalogue(&server));
    let offers = p
        .exec
        .block_on(enricher.propose(id, Asked::ByReader, &ctl()))
        .unwrap();
    assert_eq!(
        offers.iter().map(|o| o.entry.brief.id).collect::<Vec<_>>(),
        [30002, 99]
    );
    let best = &offers[0];
    assert!(best.fit.is_same() && !offers[1].fit.is_same());
    let field = |f| best.fields.iter().find(|p| p.new.field() == f);
    assert!(field(MangaField::Description).unwrap().fills);
    assert!(!field(MangaField::Title).unwrap().fills);
    let genres = &field(MangaField::Genres).unwrap().new;
    assert_eq!(
        *genres,
        FieldEdit::Genres(vec!["Action".into(), "Horror".into(), "Revenge".into()])
    );
    enricher
        .apply(best, &[MangaField::Description, MangaField::Year], true)
        .unwrap();
    let page = p.lib.get(id).unwrap();
    assert_eq!(
        (
            page.manga.title.as_str(),
            page.manga.year,
            page.manga.genres.len()
        ),
        ("BERSERK", Some(1989), 0)
    );
    assert_eq!(page.manga.author.as_deref(), Some("Miura Kentaro"));
    assert!(
        page.aliases
            .iter()
            .any(|a| a.title == "ベルセルク" && a.language.as_deref() == Some("ja"))
    );
    assert_eq!(p.lib.work_links(id).unwrap(), (Some(30002), Some(2)));
    // Now that it is linked there is nothing to guess.
    let again = p
        .exec
        .block_on(enricher.propose(id, Asked::ByReader, &ctl()))
        .unwrap();
    assert_eq!(
        (again.len(), again[0].entry.brief.id, again[0].aliases.len()),
        (1, 30002, 0)
    );
}

/// Six requests to the real service.
#[test]
#[ignore = "needs the network"]
fn the_real_catalogue_answers() {
    let p = Profile::new();
    let cat = sumiya_metadata::AniList::new(
        p.db.clone(),
        p.exec.clone(),
        std::sync::Arc::new(Default::default),
        p.closed.clone(),
    )
    .unwrap();
    let c = ctl();
    p.exec.block_on(async {
        let found = cat
            .search("ベルセルク", false, 1, Asked::ByReader, &c)
            .await
            .unwrap();
        let first = &found.items[0];
        assert_eq!(first.brief.titles.romaji.as_deref(), Some("Berserk"));
        assert!(first.authors().iter().any(|a| a.contains("Miura")) && first.brief.cover.is_some());
        let e = cat
            .entry(first.brief.id, Asked::ByReader, &c)
            .await
            .unwrap();
        assert!(
            !e.relations.is_empty() && !e.recommendations.is_empty() && e.description.is_some()
        );
        let genres = cat.genres(Asked::ByReader, &c).await.unwrap();
        assert!(genres.iter().any(|g| g == "Drama"));
        for list in [Discover::Trending, Discover::Top, Discover::New] {
            let genre = (list == Discover::Top).then_some("Drama");
            let page = cat
                .discover(list, genre, 1, Asked::ByReader, &c)
                .await
                .unwrap();
            println!(
                "{list:?}: {:?}",
                page.items
                    .iter()
                    .take(5)
                    .map(|e| (e.brief.titles.best(), e.brief.year))
                    .collect::<Vec<_>>()
            );
            assert!(
                page.items.len() > 5 && page.items.iter().all(|e| !e.brief.adult),
                "{list:?}"
            );
            assert!(
                genre.is_none_or(|g| page.items.iter().all(|e| e.genres.iter().any(|x| x == g)))
            );
        }
    });
}
