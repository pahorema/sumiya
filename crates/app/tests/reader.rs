//! The reader driven without a window: keys, wheel and presses go in, what is on screen
//! and what was remembered comes out.
//! `cargo test -p sumiya --features headless --test reader`
#![cfg(feature = "headless")]

use serde_json::{Value, json};
use std::{io::Write, path::PathBuf, process::Command, sync::OnceLock};
use sumiya_core::{
    Chapter, ChapterId, ContentKind, MangaId, MarkKind, Mode, Motion, PageMark, Paths,
    PreferenceScope, Preferences, Settings,
};
use sumiya_diagnostics::{LogConfig, LogGuard, logs};
use sumiya_library::Library;
use sumiya_services::App;

/// The log of all the tests of this program, and a first start of the one under test: an
/// antivirus looks at a new executable for seconds, and holds every other start meanwhile.
fn log() -> &'static (tempfile::TempDir, LogGuard) {
    static LOG: OnceLock<(tempfile::TempDir, LogGuard)> = OnceLock::new();
    LOG.get_or_init(|| {
        let folder = tempfile::tempdir().unwrap();
        let config = LogConfig {
            dir: folder.path().to_owned(),
            level: "info".into(),
            name: "journeys",
        };
        let guard = logs::init(&config).unwrap();
        logs::set_keep_days(1);
        let program = env!("CARGO_BIN_EXE_sumiya");
        assert!(
            Command::new(program)
                .arg("--version")
                .output()
                .unwrap()
                .status
                .success()
        );
        (folder, guard)
    })
}
/// Leaving must be quick and complete. If it is not, the log says what was still going on.
fn close(app: &App) {
    if app.shutdown() {
        return;
    }
    // Lines are written a moment after they are said.
    std::thread::sleep(std::time::Duration::from_millis(500));
    for file in std::fs::read_dir(log().0.path()).unwrap().flatten() {
        eprintln!("{}", std::fs::read_to_string(file.path()).unwrap());
    }
    panic!("the services did not end in time");
}

struct Stage {
    dir: tempfile::TempDir,
    manga: MangaId,
    /// In reading order.
    chapters: Vec<ChapterId>,
}
/// What was on screen when the script ended.
struct Scene(Vec<Value>);

/// A page with a frame and a few bars, so that it has edges to look for.
fn page(w: u32, h: u32, shade: u8) -> Vec<u8> {
    let picture = image::GrayImage::from_fn(w, h, |x, y| {
        let frame = x < 6 || y < 6 || x + 6 >= w || y + 6 >= h;
        image::Luma([if frame {
            0
        } else if (y / 40) % 4 == 0 {
            shade
        } else {
            250
        }])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}
fn pages(count: u32, w: u32, h: u32) -> Vec<Vec<u8>> {
    (0..count)
        .map(|i| page(w, h, (i * 9 % 200) as u8))
        .collect()
}

impl Stage {
    /// A profile in English, without motion, with one title made of these books.
    fn new(books: &[Vec<Vec<u8>>]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        log();
        let folder = dir.path().join("books").join("The Book");
        std::fs::create_dir_all(&folder).unwrap();
        for (i, pages) in books.iter().enumerate() {
            let file =
                std::fs::File::create(folder.join(format!("The Book ch{:03}.cbz", i + 1))).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            for (n, bytes) in pages.iter().enumerate() {
                let plain = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored);
                zip.start_file(format!("{:03}.png", n + 1), plain).unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap();
        }
        let profile = dir.path().join("profile");
        let app = App::open(Paths::single(&profile)).unwrap();
        app.change_settings(|s| {
            s.language = "en".into();
            s.appearance.motion = Motion::Reduced;
            s.reader.controller = false;
        });
        app.exec()
            .block_on(app.follow_folder(dir.path().join("books")))
            .unwrap();
        let manga = app.library().summaries(&Default::default()).unwrap()[0].id;
        let mut chapters = app.library().chapters(manga).unwrap();
        chapters.sort_by(|a, b| a.number.unwrap().total_cmp(&b.number.unwrap()));
        close(&app);
        Self {
            dir,
            manga,
            chapters: chapters.iter().map(|c| c.id).collect(),
        }
    }
    fn app<T>(&self, f: impl FnOnce(&App) -> T) -> T {
        let app = App::open(Paths::single(self.dir.path().join("profile"))).unwrap();
        let result = f(&app);
        close(&app);
        result
    }
    fn library<T>(&self, f: impl FnOnce(&Library) -> T) -> T {
        self.app(|app| f(app.library()))
    }
    fn settings(&self, edit: impl FnOnce(&mut Settings)) {
        self.app(|app| app.change_settings(edit));
    }
    /// Read every title this way.
    fn read_as(&self, prefs: Preferences) {
        self.app(|app| {
            app.exec()
                .block_on(app.save_preferences(PreferenceScope::Global, prefs))
                .unwrap()
        });
    }
    fn chapter(&self, i: usize) -> Chapter {
        self.library(|l| l.chapter(self.chapters[i]).unwrap())
    }
    fn marks(&self) -> Vec<PageMark> {
        self.library(|l| l.page_marks(Some(self.manga), None).unwrap())
    }
    fn play(&self, chapter: usize, script: Value) -> Scene {
        self.play_at(chapter, script, "1200x900")
    }
    fn play_at(&self, chapter: usize, script: Value, size: &str) -> Scene {
        let last = script
            .as_array()
            .and_then(|s| s.last())
            .and_then(|e| e["t"].as_f64())
            .unwrap_or(1.);
        self.play_until(chapter, script, size, last + 1.5)
    }
    fn play_until(&self, chapter: usize, script: Value, size: &str, end: f64) -> Scene {
        self.render(chapter, script, size, end, false)
    }
    fn render(&self, chapter: usize, script: Value, size: &str, end: f64, mobile: bool) -> Scene {
        let file = |name: &str| -> PathBuf { self.dir.path().join(name) };
        std::fs::write(file("script.json"), script.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_sumiya"))
            .env("MANGA_DATA", file("profile"))
            .env("MANGA_SCREEN", format!("read/{}", self.chapters[chapter]))
            .envs(mobile.then_some(("MANGA_MOBILE", "32,0,24,0")))
            .args(["--size", size, "--scale", "1", "--realtime", "--fps", "30"])
            .args(["--at", &format!("{end}")])
            .arg("--script")
            .arg(file("script.json"))
            .arg("--tree")
            .arg(file("tree.json"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{said}");
        assert!(
            !said.contains("script:") && !said.contains("unknown key"),
            "{said}"
        );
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
    fn rect(&self, key: &str) -> [f64; 4] {
        let e = self.find(key).unwrap_or_else(|| panic!("no {key}"));
        std::array::from_fn(|i| e["rect"][i].as_f64().unwrap())
    }
    fn says(&self, text: &str) -> bool {
        self.0.iter().any(|e| {
            ["text", "label"]
                .iter()
                .any(|f| e[*f].as_str().is_some_and(|s| s.contains(text)))
        })
    }
    /// Chapter and page of every page that is drawn, from the left.
    fn pages(&self) -> Vec<(i64, i64)> {
        let mut pages: Vec<(f64, f64, i64, i64)> = self
            .0
            .iter()
            .filter_map(|e| {
                let mut parts = e["key"].as_str()?.strip_prefix("page-")?.split('-');
                let (chapter, page) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
                parts.next()?;
                Some((
                    e["rect"][1].as_f64()?,
                    e["rect"][0].as_f64()?,
                    chapter,
                    page,
                ))
            })
            .collect();
        pages.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        pages.into_iter().map(|p| (p.2, p.3)).collect()
    }
    fn numbers(&self) -> Vec<i64> {
        self.pages().into_iter().map(|p| p.1).collect()
    }
}
fn key(t: f64, name: &str) -> Value {
    json!({"t": t, "type": "key", "name": name})
}
fn tap(t: f64, key: &str) -> Value {
    json!({"t": t, "type": "tap", "key": key, "wait_s": 6})
}
fn wheel(t: f64, dy: f64) -> Value {
    json!({"t": t, "type": "wheel", "dy": dy, "x": 600, "y": 400})
}
fn strip() -> Preferences {
    Preferences::preset(ContentKind::Manhwa)
}

#[test]
fn turning_pages_is_remembered() {
    let s = Stage::new(&[pages(8, 400, 600), pages(3, 400, 600)]);
    let scene = s.play(0, json!([]));
    assert_eq!(scene.numbers(), [0]);
    assert!(scene.says("The Book") && scene.says("1 / 8"));
    let scene = s.play(
        0,
        json!([
            key(1.2, "PageDown"),
            key(1.5, "PageDown"),
            key(1.8, "Right"),
            key(2.1, "PageUp")
        ]),
    );
    assert_eq!(scene.numbers(), [2]);
    let saved = s.chapter(0);
    assert_eq!(
        (saved.progress, saved.pages, saved.finished),
        (3, Some(8), false)
    );
    // Opened again it goes on from there, and a jump can be taken back.
    let scene = s.play(0, json!([key(1.2, "End"), key(1.6, "Backspace")]));
    assert_eq!(scene.numbers(), [2]);
    // Past the end the next chapter begins, and this one has been read.
    let scene = s.play(0, json!([key(1.2, "End"), key(1.8, "PageDown")]));
    assert_eq!(scene.pages(), [(s.chapters[1].0, 0)]);
    assert!(s.chapter(0).finished);
    // After the last one there is nothing but the card.
    let scene = s.play(1, json!([key(1.2, "End"), key(1.8, "PageDown")]));
    assert!(
        scene.has("end-card") && scene.says("latest available chapter") && !scene.has("end-next")
    );
}

#[test]
fn turning_back_and_forth_in_a_hurry() {
    let s = Stage::new(&[pages(8, 400, 600)]);
    let mut script = vec![key(1., "PageDown")];
    for i in 0..15 {
        let t = 1.3 + f64::from(i) * 0.05;
        script.push(key(t, if i % 2 == 0 { "PageDown" } else { "PageUp" }));
    }
    // The page must be there without a moment for it to be made again.
    let last = 1.3 + 14. * 0.05;
    let scene = s.play_until(0, json!(script), "1200x900", last + 0.05);
    assert_eq!(scene.numbers(), [2]);
}

#[test]
fn facing_pages_from_the_right() {
    let mut book = pages(9, 400, 600);
    book[4] = page(900, 600, 90);
    let s = Stage::new(&[book]);
    s.read_as(Preferences::preset(ContentKind::Manga));
    // The cover, then pairs with the first page on the right.
    let scene = s.play(0, json!([key(1.2, "PageDown")]));
    // Page 5 is a spread: with three pages before it, the first of them stands alone.
    assert_eq!(scene.numbers(), [1]);
    let scene = s.play(0, json!([key(1.2, "PageDown")]));
    assert_eq!(scene.numbers(), [3, 2]);
    let (left, right) = (scene.rect("page-1-3-0"), scene.rect("page-1-2-0"));
    assert_eq!(
        (left[0] + left[2], left[1], left[3]),
        (right[0], right[1], right[3])
    );
    // The arrow points where the next page is.
    let scene = s.play(0, json!([key(1.2, "Left")]));
    assert_eq!(scene.numbers(), [4]);
    // Out of step by one: the shift puts the pages after it back together.
    let scene = s.play(0, json!([key(1.2, "Left"), key(1.6, "j"), key(2., "Left")]));
    assert_eq!(scene.numbers(), [7, 6]);
}

#[test]
fn a_strip_runs_on_and_comes_back_to_the_pixel() {
    let s = Stage::new(&[pages(4, 400, 2000), pages(3, 400, 1500), pages(2, 400, 900)]);
    s.read_as(strip());
    let down = |t: f64| wheel(t, -700.);
    let scene = s.play(0, json!([down(1.2), down(1.5), down(1.8)]));
    let before = scene.rect("page-1-0-0");
    assert!(before[1] < -1500., "{before:?}");
    let saved = s.chapter(0);
    assert!(
        saved.offset > 0.3 && saved.progress == 1,
        "{} {}",
        saved.progress,
        saved.offset
    );
    let again = s.play(0, json!([]));
    assert!(
        (again.rect("page-1-0-0")[1] - before[1]).abs() <= 1.,
        "{:?} {before:?}",
        again.rect("page-1-0-0")
    );
    // At another size the same line of the same page is read.
    let small = s.play_at(0, json!([]), "720x520").rect("page-1-0-0");
    let line = |r: [f64; 4], h: f64| ((h - 98.) * 0.35 + 46. - r[1]) / r[3];
    assert!(
        (line(small, 520.) - line(before, 900.)).abs() < 0.01,
        "{small:?} {before:?}"
    );
    // The end of a chapter is the beginning of the next, without a break.
    let scene = s.play(
        0,
        json!([key(1.2, "End"), wheel(2., -9000.), wheel(2.4, -600.)]),
    );
    let chapters: std::collections::BTreeSet<i64> = scene.pages().iter().map(|p| p.0).collect();
    assert!(chapters.contains(&s.chapters[1].0), "{chapters:?}");
    assert!(s.chapter(0).finished && s.chapter(1).progress >= 1);
}

#[test]
fn chapters_can_end_with_a_card() {
    let s = Stage::new(&[pages(2, 400, 600), pages(3, 400, 600)]);
    s.read_as(Preferences {
        continuous: false,
        ..Preferences::default()
    });
    let turn = [key(1.2, "PageDown"), key(1.5, "PageDown")];
    let scene = s.play(0, json!(turn));
    assert!(scene.has("end-card") && scene.has("end-next") && scene.has("end-rating"));
    let scene = s.play(
        0,
        json!([
            key(1.2, "PageDown"),
            key(1.5, "PageDown"),
            tap(1.9, "end-next")
        ]),
    );
    assert_eq!(scene.pages(), [(s.chapters[1].0, 0)]);
}

#[test]
fn wheel_zoom_and_clicks() {
    let s = Stage::new(&[pages(6, 400, 600)]);
    let click = |t: f64, x: f64| json!({"t": t, "type": "tap", "x": x, "y": 450});
    // Sides turn the page, notches of the wheel too.
    let scene = s.play(
        0,
        json!([
            click(1.2, 1150.),
            click(1.6, 1150.),
            click(2., 50.),
            wheel(2.6, -120.),
            wheel(3., -120.)
        ]),
    );
    assert_eq!(scene.numbers(), [3]);
    // Two clicks in the middle look closer; the point clicked stays put.
    let whole = s.play(0, json!([])).rect("page-1-3-0");
    let twice = |t: f64| json!({"t": t, "type": "double-tap", "x": 600, "y": 450});
    let closer = s.play(0, json!([twice(1.2)])).rect("page-1-3-0");
    assert!(
        (closer[2] - whole[2] * 2.).abs() <= 2. && (closer[3] - whole[3] * 2.).abs() <= 2.,
        "{closer:?} {whole:?}"
    );
    let at = |r: [f64; 4]| (450. - r[1]) / r[3];
    assert!((at(closer) - at(whole)).abs() < 0.005);
    // One click sends the bars away and the page takes the room.
    let scene = s.play(0, json!([click(1.2, 600.)]));
    assert!(!scene.has("reader-top") && !scene.has("reader-dock") && scene.has("page-number"));
    assert_eq!(scene.rect("page-1-3-0")[3], 900.);
    let scene = s.play(0, json!([click(1.2, 600.), click(2., 600.)]));
    assert!(scene.has("reader-top") && scene.has("reader-dock"));
}

#[test]
fn phone_reader_opens_over_the_page_and_back_closes_options_first() {
    let stage = Stage::new(&[pages(6, 400, 600)]);
    let center = |t| json!({"t": t, "type": "tap", "x": 206, "y": 455});
    let mut script = vec![
        center(1.2),
        tap(2., "open-options"),
        tap(2.6, "options-tab-2"),
    ];
    let options = stage.render(0, json!(script), "412x915", 4., true);
    assert!(
        options.has("double-click") && !options.has("wheel") && !options.has("zoom-at-pointer")
    );
    script.push(key(3.2, "Escape"));
    let bars = stage.render(0, json!(script), "412x915", 4.4, true);
    assert!(bars.has("reader-top") && bars.has("reader-dock") && !bars.has("options-panel"));
    let [_, y, _, h] = bars.rect("open-options");
    assert!(y + h <= 915. - 24.);
    script.push(center(3.8));
    let page = stage.render(0, json!(script), "412x915", 5., true);
    assert!(!page.has("reader-top") && !page.has("reader-dock") && page.has("page-number"));
}

#[test]
fn panels_and_what_they_change() {
    let s = Stage::new(&[pages(12, 400, 600), pages(3, 400, 600)]);
    let scene = s.play(
        0,
        json!([
            key(1.2, "o"),
            tap(1.6, "layout-double"),
            key(2.2, "Escape"),
            key(2.5, "PageDown")
        ]),
    );
    assert!(!scene.has("options-panel"));
    assert_eq!(scene.numbers(), [1, 2]);
    // Kept for the title, so the other chapter opens the same way.
    let (prefs, from) = s.app(|app| {
        let open = app
            .exec()
            .block_on(app.open_chapter(s.chapters[1], &sumiya_core::Ctl::new(Default::default())));
        let open = open.unwrap();
        (open.preferences, open.preferences_from)
    });
    assert_eq!(
        (prefs.layout, from),
        (Mode::Double, Some(PreferenceScope::Manga(s.manga)))
    );
    // All the pages at a glance: a press goes there.
    let scene = s.play(0, json!([key(1.2, "t"), tap(2., "page-9")]));
    assert!(!scene.has("overview") && scene.numbers().contains(&9));
    // The list of chapters does the same for chapters.
    let scene = s.play(
        0,
        json!([
            key(1.2, "c"),
            tap(1.8, &format!("chapter-{}", s.chapters[1]))
        ]),
    );
    assert_eq!(scene.pages()[0].0, s.chapters[1].0);
    // A page by its number.
    let script = json!([key(1.2, "g"), {"t": 1.5, "type": "type", "text": "7"}, key(1.9, "Enter")]);
    assert!(s.play(0, script).numbers().contains(&6));
}

#[test]
fn marks_and_notes() {
    let s = Stage::new(&[pages(5, 400, 600)]);
    s.play(0, json!([key(1.2, "PageDown"), key(1.6, "b"), {"t": 2., "type": "key", "name": "b", "shift": true}]));
    let marks = s.marks();
    assert_eq!(
        marks.iter().map(|m| (m.page, m.kind)).collect::<Vec<_>>(),
        [(1, MarkKind::Bookmark), (1, MarkKind::Favourite)]
    );
    // The note hangs on the bookmark that is there.
    let script = json!([
        {"t": 1.2, "type": "key", "name": "m", "cmd": true},
        {"t": 1.7, "type": "type", "text": "look"},
        tap(2.2, "note-save"),
    ]);
    s.play(0, script);
    assert_eq!(s.marks()[0].note, "look");
    s.play(0, json!([key(1.2, "b")]));
    assert_eq!(s.marks().len(), 1);
}

#[test]
fn incognito_leaves_nothing_behind() {
    let s = Stage::new(&[pages(5, 400, 600)]);
    s.settings(|s| s.privacy.incognito = true);
    let scene = s.play(
        0,
        json!([
            key(1.2, "PageDown"),
            key(1.6, "PageDown"),
            key(5., "PageDown")
        ]),
    );
    assert!(scene.has("fact-incognito"));
    let saved = s.chapter(0);
    assert_eq!(
        (saved.progress, saved.visited, saved.finished),
        (0, None, false)
    );
    assert_eq!(s.library(|l| l.get(s.manga).unwrap().seconds), 0);
}

#[test]
fn broken_pages_stay_in_their_place() {
    let mut book = pages(5, 400, 600);
    book[1] = b"\x89PNG\r\n\x1a\nnothing else".to_vec();
    let s = Stage::new(&[book]);
    let scene = s.play(0, json!([key(1.2, "PageDown")]));
    assert!(scene.has("retry-page") && scene.says("Page 2 did not load"));
    let scene = s.play(0, json!([key(1.2, "PageDown")]));
    assert!(!scene.has("retry-page") && scene.numbers() == [2]);
    // A whole chapter that is gone says so, with the way back.
    let s = Stage::new(&[pages(2, 400, 600)]);
    std::fs::remove_dir_all(s.dir.path().join("books")).unwrap();
    let scene = s.play(0, json!([]));
    assert!(scene.has("broken") && scene.has("retry-chapter") && scene.has("reader-back"));
}

#[test]
fn panel_by_panel_and_side_by_side() {
    // Four frames on white paper.
    let framed = |_| {
        let picture = image::GrayImage::from_fn(600, 900, |x, y| {
            let (cx, cy) = (x % 300, y % 450);
            let line =
                |v: u32, end: u32| (20..26).contains(&v) || (end - 26..end - 20).contains(&v);
            let inside = (20..280).contains(&cx) && (20..430).contains(&cy);
            image::Luma([
                if inside && (line(cx, 300) || line(cy, 450) || (cx + cy) % 23 == 0) {
                    0
                } else {
                    255
                },
            ])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    let s = Stage::new(&[(0..4).map(framed).collect()]);
    s.read_as(Preferences {
        guided: true,
        rtl: true,
        ..Preferences::default()
    });
    let first = s.play(0, json!([]));
    assert!(
        first.says("Panel 1 of 4"),
        "{:?}",
        first
            .0
            .iter()
            .filter_map(|e| e["text"].as_str())
            .collect::<Vec<_>>()
    );
    // Read from the right: the top right panel comes first, and it is in the middle.
    let page = first.rect("page-1-0-0");
    let middle = (page[0] + page[2] * 0.75, page[1] + page[3] * 0.25);
    assert!(
        (middle.0 - 600.).abs() < 6. && (middle.1 - 447.).abs() < 6. && page[2] > 1000.,
        "{page:?}"
    );
    let steps: Vec<Value> = (0..4)
        .map(|i| key(2. + f64::from(i) * 0.7, "PageDown"))
        .collect();
    let next = s.play(0, json!(steps));
    assert!(next.numbers() == [1] && next.says("Panel 1 of 4"));
    // Two pages at once, moving together.
    s.read_as(Preferences::default());
    let scene = s.play(
        0,
        json!([key(1.2, "Home"), key(1.8, "q"), key(2.2, "PageDown")]),
    );
    assert!(scene.has("pane-0") && scene.has("pane-1") && scene.numbers() == [1, 2]);
    let scene = s.play(0, json!([key(1.8, "q"), key(2.2, "Escape")]));
    assert!(!scene.has("pane-0"));
}
