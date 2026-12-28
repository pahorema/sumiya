//! The library side of the interface, driven without a window: keys and presses go in,
//! what is on screen and what is in the database comes out.
//! `cargo test -p sumiya --features headless --test library`
#![cfg(feature = "headless")]

use serde_json::{Value, json};
use std::{path::PathBuf, process::Command};
use sumiya_core::{MarkKind, Paths, ReadingState, Rule, RuleField, RuleOp, Timestamp};
use sumiya_library::{
    Library, Mark,
    fixture::{Size, fill},
};
use sumiya_services::App;

struct Stage {
    dir: tempfile::TempDir,
}
/// What was on screen when the script ended.
struct Scene(Vec<Value>);

impl Stage {
    /// A profile with sixty made-up titles, in English.
    fn new() -> Self {
        let stage = Self::empty();
        stage.library(|library| {
            fill(
                library.database(),
                Size {
                    titles: 60,
                    chapters: 1500,
                    sessions: 80,
                    texts: 0,
                },
                3,
                Timestamp::now(),
            )
            .unwrap();
            let mut settings = library.database().settings().unwrap();
            settings.language = "en".into();
            settings.appearance.motion = sumiya_core::Motion::Reduced;
            library.database().save_settings(&settings).unwrap();
        });
        stage
    }
    fn empty() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn library<T>(&self, f: impl FnOnce(&Library) -> T) -> T {
        let app = App::open(Paths::single(self.dir.path())).unwrap();
        let result = f(app.library());
        app.shutdown();
        result
    }
    fn play(&self, screen: &str, script: Value) -> Scene {
        self.play_at(screen, script, "1360x880")
    }
    fn play_at(&self, screen: &str, script: Value, size: &str) -> Scene {
        self.render(screen, script, size, false)
    }
    fn phone(&self, screen: &str, script: Value) -> Scene {
        self.render(screen, script, "412x915", true)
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
            .envs(mobile.then_some(("MANGA_MOBILE", "32,0,24,0")))
            .args(["--size", size, "--scale", "1", "--realtime", "--fps", "20"])
            .args(["--at", &format!("{}", last + 1.6)])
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
    /// Labels of everything whose key starts like this and goes on with a number.
    fn labels(&self, prefix: &str) -> Vec<String> {
        let is = |e: &&Value| {
            e["key"]
                .as_str()
                .and_then(|k| k.strip_prefix(prefix))
                .is_some_and(|rest| rest.parse::<i64>().is_ok())
        };
        self.0
            .iter()
            .filter(is)
            .map(|e| e["label"].as_str().unwrap_or_default().to_owned())
            .collect()
    }
    fn says(&self, text: &str) -> bool {
        self.0.iter().any(|e| {
            ["text", "label"]
                .iter()
                .any(|f| e[*f].as_str().is_some_and(|s| s.contains(text)))
        })
    }
    fn focus(&self) -> String {
        self.0
            .iter()
            .find(|e| e["focused"] == true)
            .and_then(|e| e["key"].as_str())
            .unwrap_or_default()
            .to_owned()
    }
    fn top(&self, key: &str) -> f64 {
        self.find(key).unwrap_or_else(|| panic!("no {key}"))["rect"][1]
            .as_f64()
            .unwrap()
    }
}
/// Waits for the element: the machine may be busy with other tests.
fn tap(t: f64, key: &str) -> Value {
    json!({"t": t, "type": "tap", "key": key, "wait_s": 6})
}
fn key(t: f64, name: &str) -> Value {
    json!({"t": t, "type": "key", "name": name})
}
fn typed(t: f64, text: &str) -> Value {
    json!({"t": t, "type": "type", "text": text})
}

#[test]
fn phone_search_opens_recent_books_and_searches_from_both_entrances() {
    let stage = Stage::new();
    let recent = stage.library(|l| {
        l.record_search("Garden").unwrap();
        l.continue_reading(1).unwrap()[0].0.id
    });
    let scene = stage.phone("home", json!([tap(1.2, "home-search")]));
    assert!(scene.has("recent-0") && scene.says("Garden") && scene.has("search-field-main"));
    assert!(!scene.has("palette-input"));
    let title = format!("recent-title-{recent}");
    assert!(scene.has(&title));
    let scene = stage.phone(
        "library",
        json!([
            tap(1.2, "nav-more"),
            tap(1.8, "more-search"),
            tap(2.6, &title)
        ]),
    );
    assert!(scene.has("chapter-search") && !scene.has("palette-input"));
}

#[test]
fn the_landscape_rail_has_the_phone_destinations_and_opens_more() {
    let stage = Stage::new();
    let rail = stage.render("library", json!([]), "915x412", true);
    let positions = [
        "nav-home",
        "nav-library",
        "nav-updates",
        "nav-discover",
        "nav-more",
    ]
    .map(|key| rail.top(key));
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(!rail.has("nav-settings") && !rail.has("nav-sources"));
    let scene = stage.render(
        "library",
        json!([
            tap(1.2, "nav-more"),
            {"t": 1.8, "type": "wheel", "x": 700, "y": 300, "dy": -900},
            tap(2.4, "nav-settings")
        ]),
        "915x412",
        true,
    );
    assert!(scene.has("section-general") && !scene.has("shelf-search"));
}

#[test]
fn phone_title_editor_keeps_a_draft_while_choosing_the_cover() {
    let stage = Stage::new();
    let id = stage.library(|l| l.summaries(&Default::default()).unwrap()[0].id);
    let route = format!("manga/{id}");
    let mut steps = vec![
        tap(1.2, "title-more"),
        tap(1.9, "title-edit"),
        tap(2.6, "edit-title-clear"),
        typed(3., "New title"),
        tap(3.9, "cover-change"),
    ];
    let menu = stage.phone(&route, json!(steps));
    assert!(menu.has("cover-file") && menu.has("cover-page"));
    assert_eq!(menu.find("cover-file").unwrap()["inert"], false);
    steps.extend([key(4.5, "Escape"), tap(5.1, "confirm")]);
    let scene = stage.phone(&route, json!(steps));
    assert!(!scene.has("edit-title-dialog") && scene.says("New title"));
    assert_eq!(stage.library(|l| l.manga(id).unwrap().title), "New title");
}

#[test]
fn phone_settings_back_returns_to_the_list_and_then_the_previous_place() {
    let stage = Stage::new();
    let mut path = vec![
        tap(1.2, "nav-more"),
        tap(1.8, "nav-settings"),
        tap(2.4, "section-reader"),
    ];
    let section = stage.phone("library", json!(path));
    assert!(section.has("preset-kind") && !section.has("settings-nav"));
    path.push(key(3., "Escape"));
    let list = stage.phone("library", json!(path));
    assert!(list.has("section-reader") && list.has("settings-search") && !list.has("preset-kind"));
    path.push(tap(3.6, "go-back"));
    let library = stage.phone("library", json!(path));
    assert!(library.has("shelf-search") && !library.has("settings-nav"));
}

#[test]
fn phone_shelf_filters_and_view_survive_closing_the_sheet() {
    let stage = Stage::new();
    let scene = stage.phone(
        "home",
        json!([
            tap(1.2, "nav-library"),
            tap(1.8, "filters-toggle"),
            tap(2.4, "choice-State-Reading"),
            tap(3., "shelf-options-tab-2"),
            tap(3.6, "shelf-view-2"),
            tap(4.2, "shelf-options-done"),
        ]),
    );
    assert!(scene.has("active-0") && !scene.has("shelf-options"));
    assert_eq!(
        stage.library(|l| l.database().settings().unwrap().library.view),
        sumiya_core::LibraryView::List
    );
}

#[test]
fn phone_chapter_filter_changes_the_first_chapter_without_leaving_the_title() {
    let stage = Stage::new();
    let (id, oldest) = stage.library(|l| {
        let title = l
            .summaries(&Default::default())
            .unwrap()
            .into_iter()
            .find(|m| m.counts.total > 12)
            .unwrap();
        (title.id, l.chapters(title.id).unwrap().last().unwrap().id)
    });
    let scene = stage.phone(
        &format!("manga/{id}"),
        json!([tap(1.4, "chapter-filter"), tap(2., "chapter-oldest-first")]),
    );
    assert!(scene.has(&format!("chapter-{oldest}")) && scene.has("chapter-search"));
}

#[test]
fn typing_narrows_the_shelf_at_once() {
    let stage = Stage::new();
    let (word, wanted) = stage.library(|l| {
        let all = l.summaries(&Default::default()).unwrap();
        let word = all
            .iter()
            .flat_map(|m| m.title.split(' '))
            .find(|w| w.len() > 4 && w.is_ascii())
            .unwrap()
            .to_lowercase();
        let with = |m: &&sumiya_core::MangaSummary| m.title.to_lowercase().contains(&word);
        (
            word.clone(),
            all.iter()
                .filter(with)
                .map(|m| m.title.clone())
                .collect::<Vec<_>>(),
        )
    });
    let scene = stage.play("library", json!([key(1.2, "/"), typed(1.4, &word)]));
    let shown = scene.labels("title-");
    for title in &wanted {
        assert!(
            shown.iter().any(|s| s.starts_with(title.as_str())),
            "{title} is not in {shown:?}"
        );
    }
    assert!(shown.len() < 30);
    // Nothing like it: the page says so and offers the way out.
    let scene = stage.play("library", json!([key(1.2, "/"), typed(1.4, "qqqqq")]));
    assert!(scene.has("clear-filters") && scene.labels("title-").is_empty());
}

#[test]
fn the_keyboard_walks_chooses_and_opens() {
    let stage = Stage::new();
    let order = stage.library(|l| l.summaries(&Default::default()).unwrap());
    let scene = stage.play(
        "library",
        json!([key(1.2, "Down"), key(1.4, "Right"), key(1.6, "Right")]),
    );
    assert_eq!(scene.focus(), format!("title-{}", order[2].id));
    let scene = stage.play(
        "library",
        json!([
            key(1.2, "Down"),
            {"t": 1.4, "type": "key", "name": "Right", "shift": true},
            {"t": 1.6, "type": "key", "name": "Right", "shift": true},
        ]),
    );
    assert_eq!(scene.label("bulk"), "3 selected");
    let scene = stage.play("library", json!([key(1.2, "End"), key(1.8, "Enter")]));
    let last = order.last().unwrap();
    assert!(scene.has("chapter-search"), "the page of the title is open");
    assert!(scene.says(&last.title));
}

#[test]
fn a_bulk_change_reaches_the_library_and_comes_back() {
    let stage = Stage::new();
    let states = |l: &Library| -> Vec<ReadingState> {
        l.summaries(&Default::default())
            .unwrap()
            .iter()
            .map(|m| m.state)
            .collect()
    };
    let before = stage.library(states);
    let change = json!([
        {"t": 1.2, "type": "key", "name": "a", "cmd": true},
        tap(1.6, "bulk-state"),
        tap(2.0, "state-4"),
    ]);
    let scene = stage.play("library", change.clone());
    assert!(scene.says("60 titles: Paused"));
    assert!(
        stage
            .library(states)
            .iter()
            .all(|s| *s == ReadingState::Paused)
    );

    let stage = Stage::new();
    let mut undone = change.as_array().unwrap().clone();
    undone.push(tap(3.0, "toast-1-act"));
    stage.play("library", undone.into());
    assert_eq!(stage.library(states), before);
}

#[test]
fn filters_narrow_and_become_a_collection() {
    let stage = Stage::new();
    let scene = stage.play(
        "library",
        json!([
            tap(1.2, "filters-toggle"),
            tap(1.8, "choice-State-Reading"),
            tap(2.6, "filters-save"),
            typed(3.4, "Now"),
            tap(4.0, "confirm"),
        ]),
    );
    assert!(scene.has("active-0"));
    assert!(scene.says("Collection created"));
    let made = stage.library(|l| {
        l.collections()
            .unwrap()
            .into_iter()
            .find(|c| c.name == "Now")
            .unwrap()
    });
    let rule = Rule::All(vec![Rule::is(
        RuleField::State,
        RuleOp::Is,
        ReadingState::Reading.code(),
    )]);
    assert_eq!(made.rule, Some(rule));
}

#[test]
fn titles_are_dropped_on_a_category() {
    let stage = Stage::new();
    let (id, category) = stage.library(|l| {
        let first = l.summaries(&Default::default()).unwrap()[0].clone();
        let category = l.categories().unwrap()[0].name.clone();
        l.set_category(&[first.id], &category, false).unwrap();
        (first.id, category)
    });
    stage.play(
        "library",
        json!([
            {"t": 1.4, "type": "down", "key": format!("title-{id}"), "wait_s": 6},
            {"t": 1.6, "type": "move", "x": 500, "y": 400},
            {"t": 1.9, "type": "move", "x": 520, "y": 420},
            {"t": 2.6, "type": "move", "key": "drop-category-0"},
            {"t": 2.8, "type": "move", "key": "drop-category-0"},
            {"t": 3.1, "type": "up", "key": "drop-category-0"},
        ]),
    );
    assert!(
        stage
            .library(|l| l.summary(id).unwrap().unwrap())
            .categories
            .contains(&category)
    );
}

#[test]
fn the_shelf_is_found_where_it_was_left() {
    let stage = Stage::new();
    let scroll = json!({"t": 1.2, "type": "wheel", "x": 700, "y": 500, "dy": -900});
    let order = stage.library(|l| l.summaries(&Default::default()).unwrap());
    let scene = stage.play("library", json!([scroll]));
    let seen = order
        .iter()
        .map(|m| format!("title-{}", m.id))
        .find(|k| scene.has(k) && scene.top(k) > 200.)
        .unwrap();
    let again = stage.play(
        "library",
        json!([scroll, tap(2.2, &seen), {"t": 3.6, "type": "key", "name": "Left", "alt": true}]),
    );
    assert_eq!(scene.top(&seen), again.top(&seen));
}

#[test]
fn chapters_are_found_and_marked() {
    let stage = Stage::new();
    let (id, chapters) = stage.library(|l| {
        let all = l.summaries(&Default::default()).unwrap();
        let id = all
            .iter()
            .find(|m| m.counts.total > 12 && m.counts.total < 80)
            .unwrap()
            .id;
        let list = l.chapters(id).unwrap();
        l.mark(&list.iter().map(|c| c.id).collect::<Vec<_>>(), Mark::Unread)
            .unwrap();
        (id, list)
    });
    let page = format!("manga/{id}");
    let oldest = chapters.last().unwrap();
    let scene = stage.play(&page, json!([tap(1.4, "chapter-order")]));
    assert!(
        scene.has(&format!("chapter-{}", oldest.id)),
        "{oldest:?} is not in {:?}",
        scene.labels("chapter-")
    );
    // The whole list, chosen and marked from the bar.
    let scene = stage.play(
        &page,
        json!([{"t": 1.4, "type": "key", "name": "a", "cmd": true}, tap(1.8, "chosen-read")]),
    );
    assert!(scene.says("marked as read"));
    assert!(
        stage
            .library(|l| l.chapters(id).unwrap())
            .iter()
            .all(|c| c.finished)
    );
}

#[test]
fn a_title_is_corrected_by_hand() {
    let stage = Stage::new();
    let before = stage.library(|l| l.summaries(&Default::default()).unwrap()[0].clone());
    let page = format!("manga/{}", before.id);
    stage.play(
        &page,
        json!([
            key(1.4, "F2"),
            tap(2.4, "edit-title-clear"),
            typed(2.8, "Another name"),
            tap(3.6, "confirm"),
        ]),
    );
    let after = stage.library(|l| l.summary(before.id).unwrap().unwrap());
    assert_eq!(after.title, "Another name");
    assert_eq!(after.author, before.author);
}

#[test]
fn collections_are_made_by_hand() {
    let stage = Stage::new();
    let scene = stage.play(
        "collections",
        json!([
            tap(1.2, "collection-create"),
            tap(1.6, "new-by-hand"),
            typed(2.4, "Rainy days"),
            key(3.0, "Enter"),
        ]),
    );
    assert!(scene.says("Collection created"));
    assert!(scene.says("Rainy days"));
    let scene = stage.play(
        "collections",
        json!([
            tap(1.2, "collections-tab-1"),
            tap(1.8, "category-new"),
            typed(2.0, "Shelf B"),
            key(2.8, "Enter")
        ]),
    );
    assert!(scene.says("Shelf B"));
    assert!(
        stage
            .library(|l| l.categories().unwrap())
            .iter()
            .any(|c| c.name == "Shelf B")
    );
}

#[test]
fn a_collection_is_put_in_order_by_dragging() {
    let stage = Stage::new();
    let (collection, ids) = stage.library(|l| {
        let ids: Vec<_> = l
            .summaries(&Default::default())
            .unwrap()
            .iter()
            .take(3)
            .map(|m| m.id)
            .collect();
        let new = l.create_collection("In order", "", None).unwrap();
        l.add_to_collection(new, &ids).unwrap();
        (new, ids)
    });
    // Where they are kept: a question to the library puts pinned titles first.
    let titles = |l: &Library| {
        l.database()
            .read(|db| {
                let mut stmt = db.prepare(
                    "SELECT manga FROM collection_item WHERE collection=? ORDER BY position",
                )?;
                let rows =
                    stmt.query_map([collection.0], |r| r.get(0).map(sumiya_core::MangaId))?;
                Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
            })
            .unwrap()
    };
    assert_eq!(stage.library(titles), ids);
    let (first, last) = (format!("title-{}", ids[0]), format!("title-{}", ids[2]));
    let scene = stage.play(
        &format!("collection/{collection}"),
        json!([
            {"t": 1.4, "type": "down", "key": last, "wait_s": 6},
            {"t": 1.6, "type": "move", "x": 500, "y": 400},
            {"t": 1.9, "type": "move", "x": 480, "y": 380},
            {"t": 2.4, "type": "move", "key": first},
            {"t": 2.6, "type": "move", "key": first},
            {"t": 3.0, "type": "up", "key": first},
        ]),
    );
    assert_eq!(stage.library(titles), [ids[2], ids[0], ids[1]]);
    let left = |id: sumiya_core::MangaId| {
        scene.find(&format!("title-{id}")).unwrap()["rect"][0]
            .as_f64()
            .unwrap()
    };
    assert!(left(ids[2]) < left(ids[0]) && left(ids[0]) < left(ids[1]));
}

#[test]
fn home_is_arranged_in_place() {
    let stage = Stage::new();
    let scene = stage.play("home", json!([]));
    assert!(scene.has("resume-read") && scene.has("section-2"));
    let scene = stage.play(
        "home",
        json!([
            {"t": 1.4, "type": "tap", "key": "heading-1", "button": "secondary"},
            tap(1.9, "section-hide"),
        ]),
    );
    assert!(!scene.has("section-1"));
    let home = stage.library(|l| l.database().settings().unwrap().home);
    assert!(
        home.iter()
            .any(|s| s.section == sumiya_core::HomeSection::Releases && !s.visible)
    );
}

#[test]
fn an_empty_profile_is_welcomed() {
    let stage = Stage::empty();
    let scene = stage.play("home", json!([]));
    for way in ["welcome-folder", "welcome-file", "welcome-sources"] {
        assert!(scene.has(way), "{way}");
    }
    // The smallest window too.
    let scene = stage.play_at("library", json!([]), "720x520");
    assert!(scene.has("add-folder") && scene.has("drop-zone"));
}

#[test]
fn marked_pages_are_listed_by_title() {
    let stage = Stage::new();
    let titles = stage.library(|l| {
        let all = l.summaries(&Default::default()).unwrap();
        for (n, m) in all
            .iter()
            .filter(|m| m.counts.total > 0)
            .take(3)
            .enumerate()
        {
            let chapter = l.chapters(m.id).unwrap()[0].id;
            let kind = if n == 1 {
                MarkKind::Favourite
            } else {
                MarkKind::Bookmark
            };
            l.add_page_mark(chapter, n as u32, kind, "").unwrap();
        }
        all.iter()
            .filter(|m| m.counts.total > 0)
            .take(3)
            .map(|m| m.title.clone())
            .collect::<Vec<_>>()
    });
    let scene = stage.play("marks", json!([]));
    assert_eq!(scene.labels("mark-").len(), 3);
    assert!(titles.iter().all(|t| scene.says(t)));
    let scene = stage.play("marks", json!([tap(1.2, "marks-kind-2")]));
    assert_eq!(scene.labels("mark-").len(), 1);
}

#[test]
fn phone_controls_run_commands_from_more_without_exposing_private_history() {
    let stage = Stage::new();
    let recent = stage.library(|l| l.continue_reading(1).unwrap()[0].0.title.clone());
    let scene = stage.phone(
        "settings",
        json!([
            tap(1., "nav-more"),
            tap(1.6, "more-palette"),
            typed(2.2, "Turn incognito"),
            key(2.8, "Enter"),
            {"t": 3.4, "type": "key", "name": "k", "cmd": true}
        ]),
    );
    assert!(stage.library(|l| l.database().settings().unwrap().privacy.incognito));
    assert!(scene.has("palette-input") && scene.says("Open a folder"));
    assert!(!scene.says(&recent) && !scene.says("New window"));
}

#[test]
fn phone_controls_can_change_a_hardware_shortcut_and_use_it() {
    let stage = Stage::new();
    let scene = stage.phone(
        "settings",
        json!([
            key(1., "F1"),
            tap(1.6, "shortcuts-filter"),
            typed(2., "Go to library"),
            tap(2.6, "library-0"),
            key(3.2, "F9"),
            key(3.8, "F9"),
        ]),
    );
    assert!(scene.has("shelf-search") && !scene.has("shortcuts-filter"));
    let shortcuts = stage.library(|l| l.database().settings().unwrap().shortcuts);
    assert_eq!(shortcuts.0["library"], ["F9"]);
}

#[test]
fn phone_controls_reset_the_icon_but_keep_computer_only_preferences() {
    let stage = Stage::new();
    stage.library(|l| {
        let mut settings = l.database().settings().unwrap();
        settings.windows.jump_list = !sumiya_core::Settings::default().windows.jump_list;
        settings.windows.taskbar_progress =
            !sumiya_core::Settings::default().windows.taskbar_progress;
        l.database().save_settings(&settings).unwrap();
    });
    stage.phone(
        "settings/general",
        json!([tap(1., "settings-reset-all"), tap(1.7, "confirm")]),
    );
    let now = stage.library(|l| l.database().settings().unwrap().windows);
    let usual = sumiya_core::Settings::default().windows;
    assert_eq!(now.jump_list, usual.jump_list);
    assert_ne!(now.taskbar_progress, usual.taskbar_progress);
}

#[test]
fn phone_controls_return_to_a_form_after_a_shortcut() {
    let stage = Stage::new();
    let scene = stage.phone(
        "settings/tracking",
        json!([
            tap(1., "anilist-open"),
            tap(1.6, "client-anilist"),
            typed(2., "12345"),
            key(2.4, "Enter"),
            {"t": 3., "type": "key", "name": "j", "cmd": true},
            tap(3.8, "go-back")
        ]),
    );
    assert!(scene.has("client-anilist-clear") && scene.has("secret-anilist"));
}

#[test]
fn phone_controls_keep_an_unfinished_filename_when_returning_from_history() {
    let stage = Stage::new();
    let scene = stage.phone(
        "settings/downloads",
        json!([
            tap(1., "set-downloads-name-pattern-clear"),
            typed(1.5, "Collection/"),
            {"t": 2.2, "type": "key", "name": "h", "cmd": true},
            tap(3., "go-back"),
        ]),
    );
    assert!(scene.says("Collection/") && scene.says("It needs at least"));
    let saved = stage.library(|l| l.database().settings().unwrap().downloads.name_pattern);
    assert_ne!(saved, "Collection/");
}

#[test]
fn phone_controls_keep_past_queries_out_of_private_suggestions() {
    let stage = Stage::new();
    stage.library(|l| {
        l.record_search("Private garden").unwrap();
        let mut settings = l.database().settings().unwrap();
        settings.privacy.incognito = true;
        l.database().save_settings(&settings).unwrap();
    });
    let scene = stage.phone(
        "search",
        json!([tap(1., "search-field-main"), typed(1.6, "Private"),]),
    );
    assert!(!scene.says("Private garden") && !scene.has("recent-titles"));
}

#[test]
fn phone_controls_edit_a_draggable_collection_and_advance_to_its_description() {
    let stage = Stage::new();
    let first = stage.library(|l| l.collections().unwrap()[0].id);
    let more = format!("collection-{first}-more");
    let scene = stage.render(
        "collections",
        json!([
            tap(1., &more),
            tap(1.6, "edit"),
            tap(2.2, "collection-name-clear"),
            typed(2.6, "Clear skies"),
            key(3., "Enter"),
            typed(3.4, "Fresh ideas"),
            key(4., "Enter"),
        ]),
        "360x640",
        true,
    );
    assert!(!scene.has("collection-editor") && scene.says("Clear skies"));
    stage.library(|l| {
        let saved = l
            .collections()
            .unwrap()
            .into_iter()
            .find(|c| c.id == first)
            .unwrap();
        assert_eq!(saved.name, "Clear skies");
        assert_eq!(saved.description, "Fresh ideas");
    });
}

#[test]
fn phone_controls_can_select_a_queued_chapter_and_remove_it() {
    let stage = Stage::new();
    let chapter = stage.library(|l| {
        let title = l
            .summaries(&Default::default())
            .unwrap()
            .into_iter()
            .find(|m| m.counts.total > 0)
            .unwrap();
        let chapter = l.chapters(title.id).unwrap()[0].id;
        l.database()
            .write(|tx| {
                tx.execute(
                    "INSERT INTO download(chapter,state) VALUES(?,'paused')",
                    [chapter.0],
                )?;
                Ok(())
            })
            .unwrap();
        chapter
    });
    let scene = stage.phone(
        "downloads",
        json!([
            tap(1.2, &format!("job-{chapter}-more")),
            tap(1.8, "jobs-select"),
            tap(2.4, "bulk-more"),
            tap(3., "jobs-cancel"),
        ]),
    );
    assert!(!scene.has(&format!("job-{chapter}")) && !scene.has("bulk"));
    assert!(stage.library(|l| {
        l.database()
            .read(|db| {
                Ok(db.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM download WHERE chapter=?)",
                    [chapter.0],
                    |row| row.get::<_, bool>(0),
                )?)
            })
            .unwrap()
    }));
}

#[test]
fn phone_controls_show_each_day_without_having_to_hit_one_calendar_pixel() {
    let stage = Stage::new();
    let scene = stage.phone(
        "statistics",
        json!([
            {"t": 1.5, "type": "wheel", "key": "statistics-scroll", "dy": -700},
            tap(2.5, "statistics-calendar-details")
        ]),
    );
    assert!(scene.has("figures"));
    assert!(scene.top("figure-1") - scene.top("figure-0") >= 48.);
    assert_ne!(scene.label("figure-1"), scene.label("figure-0"));
}

#[test]
fn phone_controls_keep_daily_actions_beside_long_dates() {
    let stage = Stage::new();
    stage.library(|l| {
        let mut settings = l.database().settings().unwrap();
        settings.appearance.text_scale = 160;
        l.database().save_settings(&settings).unwrap();
    });
    let scene = stage.render("history", json!([]), "360x640", true);
    let daily = scene.0.iter().filter(|e| {
        e["key"]
            .as_str()
            .is_some_and(|k| k.starts_with("day-clear-"))
    });
    assert!(daily.clone().count() > 1);
    for action in daily {
        let rect = &action["rect"];
        assert!(
            rect[0].as_f64().unwrap() + rect[2].as_f64().unwrap() <= 360.,
            "{rect}"
        );
    }
}

#[test]
fn phone_controls_show_the_whole_backup_destination() {
    let stage = Stage::new();
    let folder = "ReadingArchiveForEveryMemberOfTheFamilyOnTheSharedDrive";
    stage.library(|l| {
        let mut settings = l.database().settings().unwrap();
        settings.appearance.text_scale = 160;
        settings.backup.folder = Some(stage.dir.path().join(folder));
        l.database().save_settings(&settings).unwrap();
    });
    let scene = stage.phone("settings/backup", json!([]));
    let path = scene
        .0
        .iter()
        .find(|e| e["text"].as_str().is_some_and(|s| s.ends_with(folder)))
        .unwrap();
    assert!(path["textSize"][0].as_f64().unwrap() <= path["rect"][2].as_f64().unwrap() + 1.);
    assert!(path["textSize"][1].as_f64().unwrap() <= path["rect"][3].as_f64().unwrap() + 1.);
}

#[test]
fn phone_controls_leave_room_for_large_category_tab_names() {
    let stage = Stage::new();
    stage.library(|l| {
        let mut settings = l.database().settings().unwrap();
        settings.appearance.text_scale = 160;
        l.database().save_settings(&settings).unwrap();
    });
    let scene = stage.render(
        "collections",
        json!([tap(1., "collections-tab-1")]),
        "360x640",
        true,
    );
    for key in [
        "collections-tab-0",
        "collections-tab-1",
        "collections-tab-2",
    ] {
        let radio = scene.find(key).unwrap();
        let name = scene
            .0
            .iter()
            .find(|e| e["role"] == "text" && e["text"] == radio["label"])
            .unwrap();
        let ink = name["textSize"][0].as_f64().unwrap();
        assert!(
            ink <= name["rect"][2].as_f64().unwrap() + 1.,
            "{key}: {name}"
        );
        let rect = &radio["rect"];
        assert!(rect[0].as_f64().unwrap() + rect[2].as_f64().unwrap() <= 360.);
    }
}

#[test]
fn phone_controls_keep_the_period_and_its_navigation_visible_at_large_type() {
    let stage = Stage::new();
    stage.library(|l| {
        let mut settings = l.database().settings().unwrap();
        settings.appearance.text_scale = 160;
        settings.language = "it".into();
        l.database().save_settings(&settings).unwrap();
    });
    for (size, width) in [("360x640", 360.), ("915x412", 915.), ("800x1280", 800.)] {
        let scene = stage.render("statistics", json!([]), size, true);
        let total = scene.find("statistics-total-time").unwrap();
        let bounds = total["rect"].as_array().unwrap();
        let text = &total["textSize"];
        assert!(text[0].as_f64().unwrap() <= bounds[2].as_f64().unwrap() + 1.);
        assert!(
            text[1].as_f64().unwrap() <= total["textStyle"]["lineHeight"].as_f64().unwrap() + 1.
        );
        for key in ["statistics-range", "statistics-previous", "statistics-next"] {
            let rect = &scene.find(key).unwrap()["rect"];
            assert!(
                rect[0].as_f64().unwrap() + rect[2].as_f64().unwrap() <= width,
                "{key}: {rect}"
            );
        }
    }
}
