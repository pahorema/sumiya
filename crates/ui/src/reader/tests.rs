//! The parts of the reader that need something to enhance pages with, or somebody to read
//! them: both come later, so here stand simple ones that only pretend for the test.
use super::{Aim, Goal, Reader, compare::Version};
use crate::{At, Reading, Route, Ui, shell, state::MAIN};
use rune::{Env, Runtime};
use std::{
    io::Write,
    sync::Arc,
    time::{Duration, Instant},
};
use sumiya_core::{AutoMode, Ctl, Mode, Motion, PageId, Paths, Picture, Result};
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
        Self::books(enhances, 1)
    }
    fn books(enhances: bool, chapters: u8) -> Self {
        let turn = crate::speak("en");
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("books").join("Book");
        std::fs::create_dir_all(&folder).unwrap();
        for n in 1..=chapters {
            let path = folder.join(format!("Book ch{n:02}.cbz"));
            let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
            for i in 0..4u8 {
                let mut png = std::io::Cursor::new(Vec::new());
                image::GrayImage::from_fn(200, 300, |x, y| {
                    let panel = i == 0
                        && ((30..90).contains(&x) || (110..170).contains(&x))
                        && ((30..135).contains(&y) || (165..270).contains(&y));
                    image::Luma([if panel { 10 } else { 250 - i * 10 - n }])
                })
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
                zip.start_file(format!("{i}.png"), zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(&png.into_inner()).unwrap();
            }
            zip.finish().unwrap();
        }
        let app = App::open(Paths::single(dir.path().join("profile"))).unwrap();
        app.change_settings(|s| {
            s.language = "en".into();
            s.appearance.motion = Motion::Reduced;
            s.upscaling.mode = AutoMode::Always;
            s.upscaling.on_battery = true;
        });
        if chapters > 1 {
            app.exec()
                .block_on(app.follow_folder(dir.path().join("books")))
                .unwrap();
        }
        let opened = app
            .exec()
            .block_on(app.open_path(folder.join("Book ch01.cbz")))
            .unwrap();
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
fn panels_follow_the_current_direction_even_during_a_search() {
    let mut b = Bench::new(false);
    b.until("first page", |r, _| r.noted.is_some());
    b.window.update(|ui, tx| {
        ui.with::<Reader, _>(|r, ui| {
            r.change(ui, |p| {
                p.layout = Mode::Single;
                p.guided = true;
                p.rtl = false;
            });
            r.guided_tick(ui);
        });
        (crate::commands::find("reader-direction").unwrap().run)(ui, tx);
    });
    b.until("first panel", |r, _| r.guided.is_framed());
    let reader = b.window.state.screen::<Reader>().unwrap();
    assert!(reader.stage.borrow().camera.framing().middle[0] > 0.5);
    b.run("reader-direction");
    b.until("first panel from the left", |r, _| {
        r.guided.is_framed() && r.stage.borrow().camera.framing().middle[0] < 0.5
    });
    b.window.update(|ui, tx| {
        (crate::commands::find("reader-crop").unwrap().run)(ui, tx);
        let r = ui.screen::<Reader>().unwrap();
        assert_eq!(r.guided.position(&r.stage.borrow().sheet), None);
    });
}

#[test]
fn returning_to_a_chapter_in_the_list_resumes_the_page_just_left() {
    let mut b = Bench::books(false, 2);
    b.until("first chapter", |r, _| r.noted.is_some());
    let first = b.window.state.screen::<Reader>().unwrap().chapter;
    b.run("reader-chapter-next");
    b.until("second chapter", |r, _| r.chapter != first);
    let second = b.window.state.screen::<Reader>().unwrap().chapter;
    b.run("reader-next");
    b.until("second page", |r, _| r.noted.is_some_and(|s| s.page == 1));
    b.run("reader-chapter-previous");
    b.until("first chapter again", |r, _| r.chapter == first);
    b.run("reader-chapters");
    b.until("chapter list", |r, _| r.list.is_some());
    b.window.update(move |ui, tx| {
        ui.with::<Reader, _>(|r, ui| {
            assert!(r.books.contains_key(&second));
            r.set_panel(ui, tx, None);
            r.jump(ui, tx, second, Aim::Resume);
        });
    });
    b.until("second chapter again", |r, _| r.chapter == second);
    let reader = b.window.state.screen::<Reader>().unwrap();
    assert_eq!(reader.pages_on_screen(), Some((1, 1)));
}

#[test]
fn a_chapter_change_updates_the_return_address_without_replacing_the_tab() {
    let mut b = Bench::books(false, 2);
    b.until("first chapter", |r, _| r.noted.is_some());
    let ui = &b.window.state;
    let key = ui.page().key;
    let title = ui.page_title(ui.page());
    let second = ui.screen::<Reader>().unwrap().sides().next.unwrap();
    b.run("reader-chapter-next");
    b.until("second chapter", |r, _| r.chapter == second);
    b.window.update(move |ui, _| {
        let resume = Route::Read(Reading {
            chapter: second,
            at: At::Resume,
        });
        assert_eq!(ui.route(), &resume);
        assert_eq!(ui.page_title(ui.page()), title);
        ui.go(resume);
        assert_eq!(ui.page().key, key);
        assert!(!ui.can_go(false));
    });
}

#[test]
fn changing_brightness_during_zoom_still_fits_the_page_to_the_new_pixels() {
    let mut b = Bench::new(false);
    b.until("a settled page", |r, _| {
        r.noted.is_some()
            && r.settle.is_none()
            && r.book()
                .unwrap()
                .open
                .shapes
                .iter()
                .all(|s| s.size.is_some())
    });
    b.window.update(|ui, tx| {
        ui.with::<Reader, _>(|r, ui| {
            r.zoom_to(tx, 1.5, r.middle());
            r.change(ui, |p| p.adjust.brightness = 0.2);
        });
    });
    for _ in 0..15 {
        b.window.frame(1. / 60.);
    }
    let stage = b.window.state.screen::<Reader>().unwrap().stage.borrow();
    assert_eq!(stage.camera.zoom(), 1.5);
    assert_eq!(stage.camera.scale(), 1.);
    assert!(stage.sheet.size[1] > stage.room.area[1]);
}

#[test]
fn a_strip_resuming_near_the_bottom_requests_the_top_of_the_next_page() {
    let mut b = Bench::new(false);
    b.until("first page", |r, _| r.noted.is_some());
    b.window.update(|ui, _| {
        ui.with::<Reader, _>(|r, ui| {
            r.set_layout(ui, Mode::Strip);
            let chapter = r.chapter;
            let first = PageId::new(chapter, 2);
            let next = PageId::new(chapter, 3);
            r.learn(vec![(first, (200, 2000)), (next, (200, 2000))], true);
            r.goal = Some(Goal {
                chapter,
                aim: Aim::Spot {
                    page: first.index,
                    offset: 0.99,
                },
                since: r.clock,
            });
            let wants = r.wants(ui);
            let rows = |page| wants.iter().find(|w| w.page == page).unwrap().rows.unwrap();
            assert!(rows(first).0 > 0);
            assert_eq!(rows(next), (0, 2 * r.stage.borrow().room.area[1] as u32));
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
