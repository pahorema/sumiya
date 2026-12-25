//! The parts of the reader that need something to enhance pages with, or somebody to read
//! them: both come later, so here stand simple ones that only pretend for the test.
use super::{Reader, compare::Version};
use crate::{At, Reading, Route, Ui, shell, state::MAIN};
use rune::{Env, Runtime};
use std::{
    io::Write,
    sync::Arc,
    time::{Duration, Instant},
};
use sumiya_core::{AutoMode, Ctl, Motion, PageId, Paths, Picture, Result};
use sumiya_renderer::{Kernel, Textures, resample_rows};
use sumiya_services::{
    App,
    reading::{Area, Craft, Engine, Enhance, Enhanced, Model, PageWords, TextRegion},
};

/// Makes a page twice as large in one flat colour, and offers two networks.
struct Flat;
#[async_trait::async_trait]
impl Enhance for Flat {
    async fn enhance(
        &self,
        _: PageId,
        p: &Picture,
        factor: u8,
        _: Option<(f32, f32)>,
        partial: &(dyn Fn(f32) + Send + Sync),
        _: &Ctl,
    ) -> Result<Picture> {
        partial(0.5);
        Picture::solid(
            p.width() * u32::from(factor),
            p.height() * u32::from(factor),
            [200, 40, 40, 255],
        )
    }
    fn models(&self, _: bool) -> Vec<Model> {
        ["one", "two"]
            .map(|id| Model {
                id: id.into(),
                name: format!("Network {id}"),
            })
            .into()
    }
    async fn enhance_with(&self, model: &str, p: &Picture, _: u8, _: &Ctl) -> Result<Picture> {
        let shade = if model == "one" { 10 } else { 90 };
        Picture::solid(p.width() * 2, p.height() * 2, [shade, shade, shade, 255])
    }
}

struct Bench {
    window: Runtime<Ui>,
    app: App,
    _dir: tempfile::TempDir,
    /// Opening the application chooses a language for the whole process.
    _turn: std::sync::MutexGuard<'static, ()>,
}
impl Bench {
    fn new(enhances: bool) -> Self {
        let turn = crate::speak("en");
        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("Book.cbz");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&book).unwrap());
        for i in 0..4u8 {
            let mut png = std::io::Cursor::new(Vec::new());
            image::GrayImage::from_pixel(200, 300, image::Luma([240 - i * 10]))
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            zip.start_file(format!("{i}.png"), zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&png.into_inner()).unwrap();
        }
        zip.finish().unwrap();
        let app = App::open(Paths::single(dir.path().join("profile"))).unwrap();
        app.change_settings(|s| {
            s.language = "en".into();
            s.appearance.motion = Motion::Reduced;
            s.upscaling.mode = AutoMode::Always;
            s.upscaling.on_battery = true;
        });
        let opened = app.exec().block_on(app.open_path(book)).unwrap();
        let first = Route::Read(Reading {
            chapter: opened.chapter,
            at: At::Resume,
        });
        let mut ui = Ui::new(app.clone(), first, true);
        {
            let textures = Textures::new(Arc::new(|| {}));
            let craft = Craft {
                decode: Box::new(|b: &[u8]| sumiya_reader::decode(b, &Default::default())),
                trim: Box::new(sumiya_reader::trimmed),
                resample: Box::new(|p: &Picture, w, h, rows| {
                    resample_rows(p, w, h, rows, Kernel::Lanczos)
                }),
                finish: Box::new(move |p: &Picture| textures.load(p)),
            };
            let engine = Engine::new(
                app.exec().clone(),
                Arc::new(app.clone()),
                enhances.then(|| Arc::new(Flat) as Arc<dyn Enhance>),
                craft,
                64 << 20,
                || {},
            );
            ui.with::<Reader, _>(|r, _| (r.engine, r.own_engine) = (engine, true));
        }
        let mut window = Runtime::new(ui, shell::view, (1200., 900.), Env::new(true, 1.));
        window.poll = Some(|ui, _, tx| ui.poll(tx));
        Self {
            window,
            app,
            _dir: dir,
            _turn: turn,
        }
    }
    /// Let frames go by until something holds.
    fn until(&mut self, what: &str, holds: impl Fn(&Reader, &[String]) -> bool) {
        let start = Instant::now();
        loop {
            self.window.frame(1. / 60.);
            let keys: Vec<String> = self
                .window
                .elements()
                .into_iter()
                .filter_map(|e| e.key)
                .collect();
            if self
                .window
                .state
                .screen::<Reader>()
                .is_some_and(|r| holds(r, &keys))
            {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "never: {what}\n{keys:?}"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn run(&mut self, command: &'static str) {
        self.window.update(move |ui, tx| {
            ui.enter(Some(MAIN));
            let command = crate::commands::find(command).unwrap();
            assert!((command.when)(ui), "{}", command.id);
            (command.run)(ui, tx);
        });
    }
}
impl Drop for Bench {
    fn drop(&mut self) {
        self.app.shutdown();
    }
}
fn has(keys: &[String], key: &str) -> bool {
    keys.iter().any(|k| k == key)
}
fn is_better(r: &Reader) -> bool {
    let page = PageId::new(r.chapter, 0);
    r.engine
        .view(page)
        .is_some_and(|v| matches!(v.enhanced, Enhanced::Ready(_)) && !v.better.is_empty())
}

#[test]
fn enhanced_pages_can_be_compared_every_way() {
    let mut b = Bench::new(true);
    b.until("the enhanced page", |r, keys| {
        is_better(r) && has(keys, "reader-enhance")
    });
    b.run("reader-upscale");
    b.until("the original", |r, _| r.original);
    b.run("reader-upscale");
    b.until("the better one again", |r, _| !r.original);
    // One over the other, with a line between them.
    b.run("reader-compare");
    b.until("the divider", |_, keys| {
        has(keys, "divider-grip") && has(keys, "revealed") && has(keys, "left-name")
    });
    // Beside each other, and any network against any other.
    b.run("reader-compare-side");
    b.until("two panes", |_, keys| {
        has(keys, "pane-0") && has(keys, "pane-1") && has(keys, "model-0") && !has(keys, "divider")
    });
    b.window.update(|ui, _| {
        ui.with::<Reader, _>(|r, _| {
            let compare = r.compare.as_mut().unwrap();
            compare.panes[0].version = Version::Model("one".into());
            compare.panes[1].version = Version::Model("two".into());
            r.stale = true;
        });
    });
    b.until("both networks", |r, _| {
        r.compare
            .as_ref()
            .is_some_and(|c| c.made.values().filter(|m| m.is_some()).count() == 2)
    });
    b.run("reader-compare-side");
    b.until("one page", |r, keys| {
        r.compare.is_none() && !has(keys, "pane-0")
    });
    // The panel has the choices for it.
    b.run("reader-options");
    b.until("the fourth tab", |_, keys| has(keys, "options-tab-3"));
}

#[test]
fn a_new_window_does_not_replace_the_book_already_open() {
    let mut b = Bench::new(false);
    b.until("a page", |r, _| r.is_ready(PageId::new(r.chapter, 0)));
    b.window.update(|ui, tx| {
        let book = ui.route().clone();
        ui.requested(
            sumiya_platform::Request {
                new_window: true,
                launches: vec![sumiya_platform::Launch::Library],
            },
            tx,
        );
        ui.enter(Some(MAIN));
        assert_eq!(ui.route(), &book);
        assert!(
            ui.windows.iter().any(|(key, window)| key != MAIN
                && window.tabs[window.active].page.route == Route::Library)
        );
    });
}

/// The sheet has its measures before the pages are here. That made the first chapter look
/// like one that had been on screen for long: no marks, no colour, nothing on Discord.
#[test]
fn the_first_chapter_is_announced_like_any_other() {
    let mut b = Bench::new(false);
    b.window.update(|ui, _| {
        ui.with::<Reader, _>(|r, _| {
            let page = PageId::new(r.chapter, 0);
            r.stage.get_mut().sheet.pages = vec![super::spread::Placed {
                page,
                x: 0.,
                y: 0.,
                w: 200.,
                h: 300.,
                columns: None,
            }];
        });
    });
    b.until("the first chapter", |r, _| r.announced == Some(r.chapter));
    b.window.update(|ui, _| {
        ui.with::<Reader, _>(|r, _| {
            r.close();
            assert_eq!(r.announced, None);
        });
    });
}

#[test]
fn closing_a_stationary_reader_does_not_overwrite_a_newer_position() {
    let mut b = Bench::new(false);
    b.until("first page", |r, _| r.noted.is_some_and(|s| s.page == 0));
    let chapter = b.window.state.screen::<Reader>().unwrap().chapter;
    // A second window has continued in the same chapter.
    b.app.library().progress(sumiya_library::Progress {
        chapter,
        page: 2,
        offset: 0.25,
        pages: 4,
    });
    b.window.update(|ui, _| {
        ui.with::<Reader, _>(|r, _| r.close());
    });
    let saved = b.app.library().chapter(chapter).unwrap();
    assert_eq!((saved.progress, saved.offset), (3, 0.25));
}

#[test]
fn closing_after_incognito_does_not_replay_the_private_page() {
    let mut b = Bench::new(false);
    b.until("first page", |r, _| r.noted.is_some_and(|s| s.page == 0));
    let chapter = b.window.state.screen::<Reader>().unwrap().chapter;
    // The disk still contains the public settings throughout.
    b.app.change_settings_here(|s| s.privacy.incognito = true);
    b.run("reader-next");
    b.until("private page", |r, _| r.noted.is_some_and(|s| s.page == 1));
    b.app.change_settings_here(|s| s.privacy.incognito = false);
    b.window.update(|ui, _| {
        ui.with::<Reader, _>(|r, _| r.close());
    });
    assert_eq!(b.app.library().chapter(chapter).unwrap().progress, 1);
}

#[test]
fn nothing_is_offered_that_cannot_be_done() {
    let mut b = Bench::new(false);
    b.until("a page", |r, _| r.is_ready(PageId::new(r.chapter, 0)));
    b.run("reader-options");
    b.until("the panel", |_, keys| {
        has(keys, "options-tab-2") && !has(keys, "options-tab-3") && !has(keys, "reader-enhance")
    });
    for id in ["reader-upscale", "reader-compare", "reader-compare-side"] {
        assert!(
            !(crate::commands::find(id).unwrap().when)(&b.window.state),
            "{id}"
        );
    }
}

#[test]
fn words_lie_over_the_page_they_belong_to() {
    let mut b = Bench::new(false);
    b.until("a page", |r, _| r.is_ready(PageId::new(r.chapter, 0)));
    b.window.update(|ui, _| {
        ui.with::<Reader, _>(|r, ui| {
            let region = TextRegion {
                id: 1,
                area: Area {
                    x: 0.25,
                    y: 0.5,
                    w: 0.5,
                    h: 0.1,
                },
                text: "ありがとう".into(),
                translation: Some("Thank you".into()),
                vertical: false,
            };
            let words = PageWords {
                regions: vec![region],
                ..PageWords::default()
            };
            r.text.set(super::text::Mode::Words);
            let settings = ui.settings();
            r.text
                .follow(&settings.ai, &settings.language, r.prefs.style.crop);
            r.text.put(ui, PageId::new(r.chapter, 0), words);
            r.read_text(ui);
        });
    });
    b.until("the words", |r, keys| {
        has(keys, &format!("text-{}-0-0", r.chapter))
    });
    let page = b
        .window
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref().is_some_and(|k| k.starts_with("page-1-0")))
        .unwrap()
        .rect;
    let words = b
        .window
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref().is_some_and(|k| k.starts_with("text-1-0")))
        .unwrap()
        .rect;
    assert!(
        (words[0] - (page[0] + page[2] * 0.25)).abs() < 1.5
            && (words[1] - (page[1] + page[3] * 0.5)).abs() < 1.5
    );
    // Without the network that reads there is nothing to switch on.
    b.window.update(|ui, _| {
        ui.with::<Reader, _>(|r, ui| r.show_text(ui, super::text::Mode::Words));
    });
    b.until("the page alone", |r, keys| {
        r.text.mode() == super::text::Mode::Off && !has(keys, &format!("text-{}-0-0", r.chapter))
    });
}
