//! News, history, downloads, statistics and settings, driven without a window: keys and
//! presses go in, what is on screen and what was saved comes out.
//! `cargo test -p sumiya --features headless --test manage`
#![cfg(feature = "headless")]

use serde_json::{Value, json};
use std::process::Command;
use sumiya_core::{Motion, Paths, Settings, Timestamp};
use sumiya_library::{
    Library, Zone,
    fixture::{Size, fill},
};
use sumiya_services::App;

struct Stage(tempfile::TempDir);
struct Scene(Vec<Value>);

impl Stage {
    /// A profile in English; `size` says how much is in it.
    fn new(size: Option<Size>, edit: impl FnOnce(&mut Settings)) -> Self {
        let stage = Self(tempfile::tempdir().unwrap());
        stage.library(|library| {
            if let Some(size) = size {
                fill(library.database(), size, 3, Timestamp::now()).unwrap();
            }
            let mut settings = library.database().settings().unwrap();
            settings.language = "en".into();
            settings.appearance.motion = Motion::Reduced;
            edit(&mut settings);
            library.database().save_settings(&settings).unwrap();
        });
        stage
    }
    fn full() -> Self {
        let size = Size {
            titles: 60,
            chapters: 1500,
            sessions: 80,
            texts: 0,
        };
        Self::new(Some(size), |_| {})
    }
    fn library<T>(&self, f: impl FnOnce(&Library) -> T) -> T {
        let app = App::open(Paths::single(self.0.path())).unwrap();
        let result = f(app.library());
        app.shutdown();
        result
    }
    fn settings(&self) -> Settings {
        self.library(|l| l.database().settings().unwrap())
    }
    fn play(&self, screen: &str, script: Value) -> Scene {
        self.play_at(screen, script, "1360x880")
    }
    fn play_at(&self, screen: &str, script: Value, size: &str) -> Scene {
        let file = |name: &str| self.0.path().join(name);
        let last = script.as_array().and_then(|s| s.last());
        let end = last.and_then(|e| e["t"].as_f64()).unwrap_or(1.);
        std::fs::write(file("script.json"), script.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_sumiya"))
            .env("MANGA_DATA", self.0.path())
            .env("MANGA_SCREEN", screen)
            .args(["--size", size, "--scale", "1"])
            .args(["--realtime", "--fps", "20"])
            .args(["--at", &(end + 1.6).to_string()])
            .arg("--script")
            .arg(file("script.json"))
            .arg("--tree")
            .arg(file("tree.json"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success() && !said.contains("script:"), "{said}");
        let tree = std::fs::read(file("tree.json")).unwrap();
        let tree: Value = serde_json::from_slice(&tree).unwrap();
        Scene(tree["elements"].as_array().unwrap().clone())
    }
}
impl Scene {
    fn has(&self, key: &str) -> bool {
        self.0.iter().any(|e| e["key"] == key)
    }
    fn says(&self, text: &str) -> bool {
        let holds = |e: &Value, f: &str| e[f].as_str().is_some_and(|s| s.contains(text));
        self.0.iter().any(|e| holds(e, "text") || holds(e, "label"))
    }
}
/// Waits for the element: the machine may be busy with other tests.
fn tap(t: f64, key: &str) -> Value {
    json!({"t": t, "type": "tap", "key": key, "wait_s": 8})
}
fn key(t: f64, name: &str) -> Value {
    json!({"t": t, "type": "key", "name": name})
}
fn typed(t: f64, text: &str) -> Value {
    json!({"t": t, "type": "type", "text": text})
}

#[test]
fn news_is_marked_as_seen_and_history_is_cleared() {
    let stage = Stage::full();
    assert!(stage.library(|l| l.unseen_releases()).unwrap() > 0);
    stage.play("updates", json!([tap(1.5, "updates-seen")]));
    assert_eq!(stage.library(|l| l.unseen_releases()).unwrap(), 0);

    let days = |l: &Library| l.history(None, 5, &Zone::local()).unwrap().len();
    assert!(stage.library(days) > 0);
    // Asking is not enough: the question has to be answered.
    let ask = json!([tap(1.5, "history-clear"), tap(2.0, "clear-all")]);
    assert!(stage.play("history", ask).has("confirm"));
    assert!(stage.library(days) > 0);
    let answer = json!([
        tap(1.5, "history-clear"),
        tap(2.0, "clear-all"),
        tap(2.5, "confirm")
    ]);
    assert!(stage.play("history", answer).says("Nothing read yet"));
    assert_eq!(stage.library(days), 0);
}

#[test]
fn a_goal_is_kept_and_the_year_is_told() {
    let stage = Stage::full();
    let script = json!([
        tap(1.5, "goal-add"),
        {"t": 2.2, "type": "key", "name": "a", "cmd": true},
        typed(2.4, "25"),
        tap(2.8, "goal-save"),
    ]);
    // Tall enough for the goals to be on screen without scrolling.
    stage.play_at("statistics", script, "1360x2000");
    let goals = stage.library(|l| l.goals()).unwrap();
    assert_eq!(goals.iter().map(|g| g.target).collect::<Vec<_>>(), [25]);

    let story = json!([
        tap(1.5, "statistics-range-2"),
        tap(3.0, "statistics-story"),
        key(5.0, "Right"),
        key(5.3, "Right"),
    ]);
    assert!(stage.play("statistics", story).has("story-save"));
}

#[test]
fn an_empty_profile_says_so() {
    let stage = Stage::new(None, |_| {});
    let nothing = || json!([key(1.2, "Home")]);
    for (screen, words) in [
        ("history", "Nothing read yet"),
        ("downloads", "No downloads"),
    ] {
        assert!(stage.play(screen, nothing()).says(words), "{screen}");
    }
    assert!(!stage.play("statistics", nothing()).has("statistics-story"));
}

#[test]
fn a_setting_is_found_changed_and_brought_back() {
    let stage = Stage::new(None, |s| s.appearance.text_scale = 130);
    let search = json!([
        tap(1.2, "settings-search"),
        typed(1.6, "always save"),
        tap(2.4, "set-power-always-save"),
    ]);
    let scene = stage.play("settings", search);
    assert!(scene.has("result-power") && !scene.has("result-reader"));
    assert!(stage.settings().power.always_save);

    stage.play("settings/appearance", json!([tap(1.5, "section-reset")]));
    let now = stage.settings();
    assert_eq!(now.appearance.text_scale, 100);
    // Only this section, and what is not a taste of the reader stays.
    assert!(now.power.always_save && now.language == "en");
}

#[test]
fn shortcuts_are_recorded_and_taken_from_each_other() {
    let stage = Stage::new(None, |_| {});
    let keys = |id: &str| stage.settings().shortcuts.0.get(id).cloned();
    stage.play(
        "settings/shortcuts",
        json!([tap(1.5, "library-0"), key(2.1, "F9")]),
    );
    assert_eq!(keys("library"), Some(vec!["F9".to_owned()]));

    let history = json!({"t": 2.1, "type": "key", "name": "h", "cmd": true});
    let clash = json!([tap(1.5, "library-0"), history.clone()]);
    assert!(stage.play("settings/shortcuts", clash).has("shortcut-take"));
    assert_eq!(
        keys("library"),
        Some(vec!["F9".to_owned()]),
        "nothing changes unasked"
    );

    let take = json!([tap(1.5, "library-0"), history, tap(2.8, "shortcut-take")]);
    stage.play("settings/shortcuts", take);
    assert_eq!(keys("library"), Some(vec!["Ctrl+H".to_owned()]));
    assert_eq!(keys("history"), Some(vec!["Ctrl+4".to_owned()]));

    // Escape leaves everything as it was, and Tab is a key like any other here.
    stage.play(
        "settings/shortcuts",
        json!([tap(1.5, "home-0"), key(2.1, "Escape")]),
    );
    assert_eq!(keys("home"), None);
    stage.play(
        "settings/shortcuts",
        json!([tap(1.5, "home-0"), key(2.1, "Tab")]),
    );
    assert_eq!(
        keys("home"),
        Some(vec!["Tab".to_owned(), "Ctrl+1".to_owned()])
    );
}
