//! The online side of the interface, driven without a window and without a network: the
//! sources are made up (`sumiya_services::online::fake`), everything else is real.
//! `cargo test -p sumiya --features headless --test online`
#![cfg(feature = "headless")]

use serde_json::{Value, json};
use std::{path::PathBuf, process::Command};
use sumiya_core::{Paths, SourceGateway, SourceId, Timestamp};
use sumiya_library::fixture::{Size, fill};
use sumiya_services::{App, online::fake};

struct Stage {
    dir: tempfile::TempDir,
    mood: &'static str,
}
/// What was on screen when the script ended.
struct Scene(Vec<Value>);

impl Stage {
    fn empty() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            mood: "usual",
        }
    }
    /// Sources of twenty made-up sites and a catalogue of two hundred extensions, in
    /// English. The one with several languages is number 1010.
    fn new() -> Self {
        let stage = Self::empty();
        stage.app(|app| {
            fake::fill(app.database(), 200, 20).unwrap();
            let mut settings = app.database().settings().unwrap();
            settings.language = "en".into();
            settings.appearance.motion = sumiya_core::Motion::Reduced;
            app.database().save_settings(&settings).unwrap();
        });
        stage
    }
    fn with_library(self) -> Self {
        self.app(|app| {
            let size = Size {
                titles: 40,
                chapters: 800,
                sessions: 60,
                texts: 200,
            };
            fill(app.database(), size, 3, Timestamp::now()).unwrap();
        });
        self
    }
    fn mood(mut self, mood: &'static str) -> Self {
        self.mood = mood;
        self
    }
    fn app<T>(&self, f: impl FnOnce(&App) -> T) -> T {
        let app = App::open(Paths::single(self.dir.path())).unwrap();
        let result = f(&app);
        app.shutdown();
        result
    }
    fn play(&self, screen: &str, script: Value) -> Scene {
        self.play_at(screen, script, "1360x880")
    }
    fn play_at(&self, screen: &str, script: Value, size: &str) -> Scene {
        self.render(screen, script, size, false)
    }
    fn render(&self, screen: &str, script: Value, size: &str, mobile: bool) -> Scene {
        let file = |name: &str| -> PathBuf { self.dir.path().join(name) };
        let last = script
            .as_array()
            .and_then(|s| s.last())
            .and_then(|e| e["t"].as_f64())
            .unwrap_or(0.);
        std::fs::write(file("script.json"), script.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_sumiya"))
            .env("MANGA_DATA", self.dir.path())
            .env("MANGA_SCREEN", screen)
            .env("MANGA_FAKE", self.mood)
            .envs(mobile.then_some(("MANGA_MOBILE", "32,0,24,0")))
            .args(["--size", size, "--scale", "1", "--realtime", "--fps", "20"])
            .args(["--at", &format!("{}", last + 1.8)])
            .arg("--script")
            .arg(file("script.json"))
            .arg("--tree")
            .arg(file("tree.json"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{said}");
        assert!(!said.contains("script:"), "{said}");
        let tree: Value =
            serde_json::from_slice(&std::fs::read(file("tree.json")).unwrap()).unwrap();
        Scene(tree["elements"].as_array().unwrap().clone())
    }
}
impl Scene {
    fn find(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|e| e["key"] == key)
    }
    fn has(&self, key: &str) -> bool {
        self.find(key).is_some()
    }
    fn label(&self, key: &str) -> String {
        self.find(key).unwrap_or_else(|| panic!("no {key}"))["label"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }
    /// Everything whose key starts like this and goes on with a number.
    fn numbered(&self, prefix: &str) -> Vec<&str> {
        let is = |e: &&Value| {
            e["key"]
                .as_str()
                .and_then(|k| k.strip_prefix(prefix))
                .is_some_and(|rest| rest.parse::<u64>().is_ok())
        };
        self.0
            .iter()
            .filter(is)
            .map(|e| e["key"].as_str().unwrap())
            .collect()
    }
    fn says(&self, text: &str) -> bool {
        self.0.iter().any(|e| {
            ["text", "label"]
                .iter()
                .any(|f| e[*f].as_str().is_some_and(|s| s.contains(text)))
        })
    }
    fn top(&self, key: &str) -> f64 {
        self.find(key).unwrap_or_else(|| panic!("no {key}"))["rect"][1]
            .as_f64()
            .unwrap()
    }
}
fn tap(t: f64, key: &str) -> Value {
    json!({"t": t, "type": "tap", "key": key})
}
fn key(t: f64, name: &str) -> Value {
    json!({"t": t, "type": "key", "name": name})
}
fn typed(t: f64, text: &str) -> Value {
    json!({"t": t, "type": "type", "text": text})
}
fn wheel(t: f64, dy: i32) -> Value {
    json!({"t": t, "type": "wheel", "x": 700, "y": 600, "dy": dy})
}

#[test]
fn the_way_to_a_first_source_is_shown_step_by_step() {
    // The component comes first, and says what it takes.
    let missing = Stage::empty().mood("missing");
    for screen in ["discover", "sources", "extensions"] {
        let scene = missing.play(screen, json!([]));
        assert!(
            scene.has("start-component") && !scene.has("start-repository"),
            "{screen}"
        );
    }
    // Then a repository, seen before it is trusted.
    let stage = Stage::empty();
    let address = "https://example.org/index.pb";
    // Editing the address while the first preview is in flight invalidates it.
    let scene = stage.play(
        "extensions",
        json!([
            tap(1.2, "start-repository"),
            typed(1.8, address),
            key(2.6, "Enter")
        ]),
    );
    assert!(scene.has("repository-address") && !scene.has("fingerprint"));
    // Rune sends the last character 945 ms after the first.
    let scene = stage.play(
        "extensions",
        json!([
            tap(1.2, "start-repository"),
            typed(1.8, address),
            key(3.0, "Enter")
        ]),
    );
    assert!(scene.has("fingerprint"));
    assert!(
        stage
            .app(|app| app.extensions().repositories().unwrap())
            .is_empty(),
        "nothing is trusted yet"
    );
    stage.play(
        "extensions",
        json!([
            tap(1.2, "start-repository"),
            typed(1.8, address),
            key(3.0, "Enter"),
            tap(4.0, "confirm")
        ]),
    );
    let known = stage.app(|app| app.extensions().repositories().unwrap());
    assert_eq!((known.len(), known[0].name.as_str()), (1, "Tideline"));
    assert_eq!(known[0].url, address);
    let scene = stage.play("sources", json!([]));
    assert!(scene.has("start-extension") && !scene.has("start-repository"));
}

#[test]
fn search_offers_an_extension_when_a_repository_is_already_trusted() {
    let stage = Stage::empty();
    stage.app(|app| fake::fill(app.database(), 1, 0).unwrap());
    let scene = stage.play("search", json!([]));
    assert!(scene.has("start-extension"));
    assert!(!scene.has("start-repository"));
}

#[test]
fn phone_extension_details_replace_the_list_and_back_keeps_its_filter() {
    let stage = Stage::new();
    let extension = stage.app(|app| app.extensions().installed().unwrap().remove(0));
    let key = format!("extension-{}", extension.package);
    let mut steps = vec![
        tap(1.2, "extensions-search"),
        typed(1.7, &extension.name),
        tap(3.5, &key),
    ];
    let detail = stage.render("extensions", json!(steps), "412x915", true);
    assert!(detail.says(&extension.name) && detail.has("extension-detail"));
    assert!(
        !detail.has("extensions-search")
            && !detail.has("extensions-tab")
            && !detail.has("detail-close")
    );
    steps.push(tap(4.2, "go-back"));
    let list = stage.render("extensions", json!(steps), "412x915", true);
    assert!(list.has("extensions-search") && list.has(&key) && !list.has("extension-detail"));
    assert_eq!(
        list.0
            .iter()
            .filter(|e| e["key"]
                .as_str()
                .is_some_and(|k| k.starts_with("extension-org.example.extension.")))
            .count(),
        1
    );
}

#[test]
fn an_extension_is_installed_updated_and_removed() {
    let stage = Stage::new();
    let installed = |app: &App| app.extensions().installed().unwrap();
    let before = stage.app(installed).len();
    let wanted = "org.example.extension.n30";
    let scene = stage.play(
        "extensions",
        json!([
            tap(1.2, "extensions-tab-1"),
            tap(1.6, "extensions-search"),
            typed(1.8, "Bancarella Sparrow"),
            tap(2.6, &format!("install-{wanted}"))
        ]),
    );
    // In the middle of it the line says how far it is.
    assert!(scene.has(&format!("installing-{wanted}")));
    let scene = stage.play(
        "extensions",
        json!([
            tap(1.2, "extensions-tab-1"),
            tap(1.6, "extensions-search"),
            typed(1.8, "Bancarella Sparrow"),
            tap(2.6, &format!("install-{wanted}")),
            wheel(6.2, 0),
        ]),
    );
    assert!(scene.says("is installed"));
    let now = stage.app(installed);
    assert_eq!(now.len(), before + 1);
    assert!(
        now.iter()
            .any(|e| e.package.as_str() == wanted && !e.sources.is_empty())
    );

    let waiting = stage.app(|app| app.extensions().updates().unwrap());
    assert!(waiting > 0);
    stage.play(
        "extensions",
        json!([
            tap(1.4, "update-all"),
            wheel(3. + 3.4 * f64::from(waiting), 0)
        ]),
    );
    assert_eq!(stage.app(|app| app.extensions().updates().unwrap()), 0);

    let gone = format!("extension-{wanted}");
    stage.play(
        "extensions",
        json!([tap(1.4, "extensions-search"), typed(1.6, "Bancarella Sparrow"), tap(2.4, &gone), {"t": 2.8, "type": "wheel", "x": 1150, "y": 600, "dy": -4000}, tap(3.4, "detail-remove"), tap(4.0, "removal-all"), tap(4.4, "confirm")]),
    );
    assert!(
        !stage
            .app(installed)
            .iter()
            .any(|e| e.package.as_str() == wanted)
    );
}

#[test]
fn removing_a_repository_says_what_goes_with_it() {
    let stage = Stage::new();
    let own = |app: &App| {
        app.extensions()
            .installed()
            .unwrap()
            .iter()
            .filter(|e| e.repo.0 == 101)
            .count()
    };
    assert!(stage.app(own) > 0);
    let open = [
        tap(1.2, "extensions-tab-2"),
        tap(1.6, "repository-101-more"),
        tap(2.0, "repository-remove"),
    ];
    let scene = stage.play("extensions", json!(open));
    assert!(scene.has("repository-remove-dialog") && scene.says("uninstalled too"));
    let mut all = open.to_vec();
    all.push(tap(2.6, "confirm"));
    stage.play("extensions", json!(all));
    assert_eq!(stage.app(own), 0);
    assert!(
        stage
            .app(|app| app.extensions().repositories().unwrap())
            .iter()
            .all(|r| r.id.0 != 101)
    );
}

#[test]
fn sources_are_pinned_moved_and_turned_off() {
    let stage = Stage::new();
    let order = |app: &App| {
        app.extensions()
            .sources()
            .unwrap()
            .iter()
            .map(|s| s.id.0)
            .collect::<Vec<_>>()
    };
    let scene = stage.play("sources", json!([]));
    assert!(
        scene.top("source-1000") < scene.top("source-1020"),
        "favourites are above the rest"
    );
    let third = "source-1020";
    let scene = stage.play("sources", json!([tap(1.2, &format!("{third}-star"))]));
    assert!(
        stage
            .app(|app| app.extensions().source(SourceId(1020)).unwrap())
            .favorite
    );
    assert!(scene.has(third));
    // Alt and an arrow carry a line along.
    let before = stage.app(order);
    stage.play(
        "sources",
        json!([key(1.2, "Down"), {"t": 1.6, "type": "key", "name": "Down", "alt": true}]),
    );
    let after = stage.app(order);
    assert_ne!(before, after);
    assert_eq!(after.iter().position(|s| *s == before[0]), Some(1));
    stage.play(
        "sources",
        json!([tap(1.2, "source-1030-more"), tap(1.6, "source-switch")]),
    );
    assert!(
        !stage
            .app(|app| app.extensions().source(SourceId(1030)).unwrap())
            .enabled
    );
    assert!(!stage.app(order).contains(&1030));
}

#[test]
fn a_source_is_browsed_without_end_and_titles_are_kept_together() {
    let stage = Stage::new();
    let first = stage.play("source/1010", json!([]));
    let shown = first.numbered("found-").len();
    assert!(shown > 8);
    let scene = stage.play(
        "source/1010",
        json!([wheel(1.4, -6000), wheel(2.4, -6000), wheel(3.4, -6000)]),
    );
    let far = scene.numbered("found-");
    assert!(
        !far.is_empty() && far.iter().all(|k| !first.has(k)),
        "further pages came"
    );
    let two: Vec<String> = first
        .numbered("found-")
        .iter()
        .take(2)
        .map(|k| format!("{k}-tick"))
        .collect();
    let scene = stage.play(
        "source/1010",
        json!([tap(1.4, &two[0]), tap(1.7, &two[1]), tap(2.1, "bulk-add")]),
    );
    assert!(scene.says("2 titles added to your library") && !scene.has("bulk"));
    let kept = stage.app(|app| app.library().summaries(&Default::default()).unwrap());
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().all(|m| m.source == SourceId(1010)));
}

#[test]
fn the_filters_of_a_source_are_applied_and_kept() {
    let stage = Stage::new();
    let horror = "filter-genre.6";
    let scene = stage.play(
        "source/1010",
        json!([
            tap(1.2, "source-filters"),
            tap(1.8, horror),
            tap(2.1, "filters-apply")
        ]),
    );
    assert!(scene.label("source-filters").ends_with("· 1"));
    assert!(!scene.numbered("found-").is_empty());
    stage.play(
        "source/1010",
        json!([
            tap(1.2, "source-filters"),
            tap(1.8, horror),
            tap(2.1, "filters-save"),
            typed(2.7, "Scary"),
            key(3.2, "Enter")
        ]),
    );
    // Another day it is one press away.
    let scene = stage.play(
        "source/1010",
        json!([tap(1.2, "source-filters"), tap(1.8, "set-0")]),
    );
    assert_eq!(scene.label("set-0"), "Scary");
    assert!(scene.label("source-filters").ends_with("· 1"));
}

#[test]
fn a_source_that_fails_says_why_and_what_to_do() {
    let stage = Stage::new();
    // 1040 fails with an error of the site, 1070 wants to see a person.
    let failing = stage.app(|app| {
        let all = app.extensions().sources().unwrap();
        let of = |rest: i64| all.iter().find(|s| s.id.0 % 23 == rest).map(|s| s.id.0);
        (of(5), of(12), of(15))
    });
    if let Some(id) = failing.0 {
        let scene = stage.play(&format!("source/{id}"), json!([]));
        assert!(scene.has("retry") && scene.says("503"));
    }
    if let Some(id) = failing.1 {
        let scene = stage.play(&format!("source/{id}"), json!([tap(1.8, "site-check")]));
        assert!(
            scene.has("web-check") && scene.has("site"),
            "the site is named before it is opened"
        );
    }
    if let Some(id) = failing.2 {
        assert!(
            stage
                .play(&format!("source/{id}"), json!([]))
                .says("90 seconds")
        );
    }
    assert!(failing.0.is_some() || failing.1.is_some() || failing.2.is_some());
    let down = Stage::new().mood("down");
    assert!(down.play("source/1010", json!([])).has("retry"));
}

#[test]
fn the_library_answers_first_and_the_sources_when_asked() {
    let stage = Stage::new().with_library();
    let own = stage.app(|app| app.library().summaries(&Default::default()).unwrap());
    let word = own
        .iter()
        .flat_map(|m| m.title.split(' '))
        .find(|w| w.len() > 5 && w.is_ascii())
        .unwrap()
        .to_owned();
    let scene = stage.play("search", json!([typed(1.2, &word)]));
    assert!(
        scene.has("search-ask"),
        "the sources are offered, not asked"
    );
    assert!(!scene.has("search-progress") && !scene.numbered("work-").is_empty());
    let scene = stage.play(
        "search",
        json!([typed(1.2, "Garden"), key(1.8, "Enter"), wheel(3.4, 0)]),
    );
    assert!(scene.has("search-progress"));
    let works = scene.numbered("work-");
    assert!(works.len() > 3);
    assert_eq!(
        stage.app(|app| app.library().recent_searches(3).unwrap()),
        ["Garden"]
    );
}

#[test]
fn a_result_is_looked_at_and_enters_the_library_from_the_chosen_source() {
    let stage = Stage::new();
    // Both runs must open the same work, whichever source answers first.
    let mut script = vec![
        typed(1.2, "Northern Garden Club"),
        key(2.4, "Enter"),
        key(4.6, "Down"),
        key(5.0, "Right"),
    ];
    let scene = stage.play("search", json!(script));
    assert!(scene.has("preview-add"));
    let offers: Vec<String> = scene
        .0
        .iter()
        .filter_map(|e| e["key"].as_str())
        .filter(|k| k.starts_with("offer-"))
        .map(str::to_owned)
        .collect();
    assert!(offers.len() > 1, "{offers:?}");
    script.extend([tap(5.6, &offers[1]), tap(7.0, "preview-add")]);
    let scene = stage.play("search", json!(script));
    assert!(scene.says("is in your library") || scene.says("In library"));
    let kept = stage.app(|app| app.library().summaries(&Default::default()).unwrap());
    assert_eq!(kept.len(), 1);
    assert!(offers[1].starts_with(&format!("offer-{}-", kept[0].source)));
    assert!(kept[0].counts.total > 0, "its chapters are there");
}

#[test]
fn discovering_starts_from_the_sources_and_the_catalogue_is_a_choice() {
    let stage = Stage::new();
    let scene = stage.play("discover", json!([]));
    assert!(scene.has("row-Popular") && scene.has("row-Latest"));
    let entry = |scene: &Scene| {
        scene
            .0
            .iter()
            .filter_map(|e| e["key"].as_str())
            .find(|k| k.starts_with("entry-"))
            .map(str::to_owned)
    };
    assert_eq!(entry(&scene), None, "nobody asked the catalogue");
    let asked = [
        wheel(1.6, -9000),
        wheel(2.0, -9000),
        tap(2.8, "catalogue-now"),
    ];
    let scene = stage.play("discover", json!(asked));
    let entry = entry(&scene).unwrap();
    let mut script = asked.to_vec();
    script.extend([tap(4.4, &entry), tap(5.4, "confirm")]);
    let scene = stage.play("discover", json!(script));
    assert!(
        scene.has("search-progress"),
        "an entry leads to a search of it"
    );
    // The choice was only for that visit.
    assert!(
        !stage
            .app(|app| app.database().settings().unwrap())
            .network
            .catalogues
    );
}

#[test]
fn offline_is_said_and_can_be_left_from_any_page() {
    let stage = Stage::new();
    stage.app(|app| {
        let mut settings = app.database().settings().unwrap();
        settings.network.offline = true;
        app.database().save_settings(&settings).unwrap();
    });
    for screen in [
        "discover",
        "sources",
        "source/1010",
        "extensions",
        "search/garden",
    ] {
        let scene = stage.play(screen, json!([]));
        assert!(scene.has("go-online"), "{screen}");
    }
    let scene = stage.play("source/1010", json!([tap(1.2, "go-online")]));
    assert!(!scene.has("go-online") && !scene.numbered("found-").is_empty());
}

#[test]
fn three_hundred_sources_and_small_windows() {
    let stage = Stage::empty();
    stage.app(|app| fake::fill(app.database(), 3000, 300).unwrap());
    for (screen, script) in [
        ("sources", json!([wheel(1.4, -20000)])),
        (
            "extensions",
            json!([tap(1.4, "extensions-tab-1"), wheel(2.0, -90000)]),
        ),
        ("discover", json!([])),
        ("search/tide", json!([])),
    ] {
        let scene = stage.play_at(screen, script, "720x520");
        // Nothing sticks out of the window at the right, except rows made to slide.
        let wide = scene.0.iter().find(|e| {
            let r = &e["rect"];
            matches!(e["role"].as_str(), Some("button" | "combobox"))
                && r[0].as_f64().unwrap() < 720.
                && r[0].as_f64().unwrap() + r[2].as_f64().unwrap() > 721.
                && !e["key"].as_str().is_some_and(|k| {
                    k.starts_with("found-") || k.starts_with("genre-") || k.starts_with("author-")
                })
        });
        assert!(wide.is_none(), "{screen}: {wide:?}");
    }
}

#[test]
fn phone_controls_choose_a_language_and_add_a_whole_source_selection() {
    let stage = Stage::new();
    let scene = stage.render(
        "source/1010",
        json!([
            tap(1.6, "source-more"),
            tap(2.2, "source-language"),
            tap(2.8, "source-language-1011"),
            tap(4.4, "source-more"),
            tap(5., "source-select"),
            tap(5.6, "bulk-all"),
            tap(6.2, "bulk-more"),
            tap(6.8, "bulk-add"),
        ]),
        "360x640",
        true,
    );
    assert!(scene.has("source-search") && !scene.has("bulk"));
    let added = stage.app(|app| app.library().summaries(&Default::default()).unwrap());
    assert!(
        added.len() > 1
            && added
                .iter()
                .all(|m| m.favorite && m.source == SourceId(1011))
    );
}

#[test]
fn phone_controls_source_filters_have_names_and_room_for_fingers() {
    let stage = Stage::new();
    let scene = stage.render(
        "source/1010",
        json!([tap(1.4, "source-filters")]),
        "412x915",
        true,
    );
    assert_eq!(scene.label("filter-author"), "Author");
    let gap = scene.top("filter-status.1") - scene.top("filter-status.0");
    assert!(gap >= 48., "two filters only {gap} points apart");
}

#[test]
fn phone_controls_back_from_an_extension_returns_to_the_filtered_sources() {
    let stage = Stage::new();
    let scene = stage.render(
        "sources",
        json!([
            tap(1.2, "sources-search"),
            typed(1.6, "Lantern"),
            tap(2.4, "source-1000-more"),
            tap(3., "source-extension"),
            tap(3.8, "go-back"),
            tap(4.5, "go-back")
        ]),
        "412x915",
        true,
    );
    assert!(scene.has("sources-search-clear") && scene.has("source-1000"));
    assert!(!scene.has("source-1020"));
}

#[test]
fn phone_controls_blocked_sources_leave_room_for_local_discovery() {
    let stage = Stage::new().mood("missing");
    let scene = stage.render("discover", json!([]), "412x915", true);
    assert!(scene.has("online-install"));
    // A row that cannot be requested must not leave the invitation behind loading strips.
    assert!(scene.top("catalogue-now") < scene.top("nav-library"));
}

#[test]
fn phone_controls_offer_recovery_instead_of_no_matches_when_every_site_fails() {
    let stage = Stage::new().mood("down");
    let scene = stage.render(
        "search/Garden",
        json!([tap(3., "search-recover")]),
        "412x915",
        true,
    );
    assert!(scene.has("search-status") && scene.has("status-1010-way-0"));
}

#[test]
fn phone_controls_keep_catalogue_consent_and_site_checks_in_reach() {
    let stage = Stage::new();
    stage.app(|app| {
        let mut settings = app.database().settings().unwrap();
        settings.appearance.text_scale = 160;
        settings.language = "it".into();
        app.database().save_settings(&settings).unwrap();
    });
    let fits = |scene: &Scene, key: &str| {
        let rect = &scene.find(key).unwrap_or_else(|| panic!("no {key}"))["rect"];
        assert!(
            rect[0].as_f64().unwrap() + rect[2].as_f64().unwrap() <= 360.,
            "{key}: {rect}"
        );
    };
    let scene = stage.render(
        "search/Garden",
        json!([tap(2., "search-sources")]),
        "360x640",
        true,
    );
    fits(&scene, "status-1070-way-0");
    let scene = stage
        .mood("missing")
        .render("discover", json!([]), "360x640", true);
    fits(&scene, "catalogue-now");
    fits(&scene, "catalogue-always");
}
