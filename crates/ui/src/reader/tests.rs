//! The parts of the reader that need something to enhance pages with, or somebody to read
//! them: both come later, so here stand simple ones that only pretend for the test.
use super::{Aim, Goal, Reader, compare::Version, nav::Leaf};
use crate::{
    At, Reading, Route, Ui, shell,
    state::{MAIN, Screen},
};
use rune::{Env, Runtime, TouchPhase};
use std::{
    io::Write,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use sumiya_core::{
    AutoMode, Ctl, Event, Mode, Motion, PageId, Paths, Picture, PreferenceScope, Priority, Result,
};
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
        sumiya_core::ensure!(matches!(model, "one" | "two"), Gpu, "network failed");
        let shade = if model == "one" { 10 } else { 90 };
        Picture::solid(p.width() * 2, p.height() * 2, [shade, shade, shade, 255])
    }
}

struct Bench {
    window: Runtime<Ui>,
    app: App,
    pixel_work: Arc<AtomicUsize>,
    _dir: tempfile::TempDir,
    /// Opening the application chooses a language for the whole process.
    _turn: std::sync::MutexGuard<'static, ()>,
}
impl Bench {
    fn new(enhances: bool) -> Self {
        Self::books(enhances, 1)
    }
    fn books(enhances: bool, chapters: u8) -> Self {
        Self::sized(enhances, chapters, (200, 300), (1200., 900.))
    }
    fn sized(enhances: bool, chapters: u8, page: (u32, u32), window: (f32, f32)) -> Self {
        let turn = crate::speak("en");
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("books").join("Book");
        std::fs::create_dir_all(&folder).unwrap();
        for n in 1..=chapters {
            let path = folder.join(format!("Book ch{n:02}.cbz"));
            let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
            for i in 0..4u8 {
                let mut png = std::io::Cursor::new(Vec::new());
                image::GrayImage::from_fn(page.0, page.1, |x, y| {
                    let panel = match i {
                        0 => {
                            ((30..90).contains(&x) || (110..170).contains(&x))
                                && ((30..135).contains(&y) || (165..270).contains(&y))
                        }
                        1 => {
                            (5..page.0.saturating_sub(5)).contains(&x)
                                && ((30..135).contains(&y) || (165..270).contains(&y))
                        }
                        _ => false,
                    };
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
        let pixel_work = Arc::new(AtomicUsize::new(0));
        {
            let ui_thread = std::thread::current().id();
            let [decoding, resizing, uploading] = std::array::from_fn(|_| pixel_work.clone());
            let textures = Textures::new(Arc::new(|| {}));
            let craft = Craft {
                decode: Box::new(move |b: &[u8]| {
                    assert_ne!(std::thread::current().id(), ui_thread);
                    decoding.fetch_add(1, Ordering::Relaxed);
                    sumiya_reader::decode(b, &Default::default())
                }),
                trim: Box::new(sumiya_reader::trimmed),
                resample: Box::new(move |p: &Picture, w, h, rows| {
                    resizing.fetch_add(1, Ordering::Relaxed);
                    resample_rows(p, w, h, rows, Kernel::Lanczos)
                }),
                finish: Box::new(move |p: &Picture| {
                    uploading.fetch_add(1, Ordering::Relaxed);
                    textures.load(p)
                }),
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
        let mut window = Runtime::new(ui, shell::view, window, Env::new(true, 1.));
        window.poll = Some(|ui, _, tx| ui.poll(tx));
        Self {
            window,
            app,
            pixel_work,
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
    fn edit(&mut self, f: impl FnOnce(&mut Reader, &mut Ui, &mut rune::Tx) + 'static) {
        self.window.update(move |ui, tx| {
            ui.with::<Reader, _>(|r, ui| f(r, ui, tx)).unwrap();
        });
    }
    fn opened(chapters: u8) -> Self {
        let mut b = Self::books(false, chapters);
        b.until("first page", |r, _| r.noted.is_some() && r.goal.is_none());
        b
    }
    fn touch(layout: Mode) -> Self {
        Self::touch_sized(layout, (160, 800))
    }
    fn touch_sized(layout: Mode, page: (u32, u32)) -> Self {
        let mut b = Self::sized(false, 1, page, (400., 800.));
        b.until("first page", |r, _| r.noted.is_some() && r.goal.is_none());
        b.edit(move |r, ui, _| {
            ui.change(|s| {
                s.reader.immersive = true;
                s.appearance.motion = Motion::Full;
            });
            r.change(ui, |p| {
                p.layout = layout;
                p.fit = sumiya_core::Fit::Width;
                p.transition = sumiya_core::PageTransition::Slide;
                p.rtl = false;
            });
        });
        b.until("next page ready", |r, _| {
            r.away
                && r.room == r.laid_for.get()
                && r.room.corner[1] == 0.
                && r.settle.is_none()
                && r.is_ready(PageId::new(r.chapter, 1))
        });
        b
    }
    fn boundary() -> Self {
        let mut b = Self::opened(3);
        b.edit(|r, ui, tx| {
            r.change(ui, |p| {
                p.layout = Mode::Single;
                p.continuous = true;
                p.rtl = false;
            });
            r.go(ui, tx, r.chapter, Aim::Last { end: false });
        });
        b.until("neighbour", |r, _| {
            r.goal.is_none() && r.sides().next.is_some_and(|id| r.books.contains_key(&id))
        });
        b.edit(|r, _, _| {
            r.books.remove(&r.sides().next.unwrap());
        });
        b
    }
    fn forward_swipe(&mut self, start: f64) {
        self.finger(TouchPhase::Started, 990., 450., start);
        self.finger(TouchPhase::Moved, 190., 450., start + 0.1);
        self.finger(TouchPhase::Ended, 190., 450., start + 0.11);
    }
    fn reader(&self) -> &Reader {
        self.window.state.screen::<Reader>().unwrap()
    }
    fn finger(&mut self, phase: TouchPhase, x: f32, y: f32, time: f64) {
        self.window.touch(1, phase, x, y, time);
        self.window.frame(1. / 120.);
    }
    fn offset(&self) -> [f64; 2] {
        self.reader().stage.borrow().camera.at()
    }
    fn flick(&mut self, time: f64, rest: f64) {
        self.finger(TouchPhase::Started, 200., 590., time);
        for n in 1..=4 {
            self.finger(
                TouchPhase::Moved,
                200.,
                590. - 20. * n as f32,
                time + f64::from(n) * 0.02,
            );
        }
        self.finger(TouchPhase::Ended, 200., 510., time + 0.08 + rest);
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
fn automatic_scrolling_saves_the_next_page_before_stopping() {
    let mut b = Bench::opened(1);
    b.edit(|r, ui, _| {
        r.set_layout(ui, Mode::Strip);
        let stage = r.stage.get_mut();
        let top = stage
            .flow
            .as_ref()
            .unwrap()
            .top_of(PageId::new(r.chapter, 1))
            .unwrap();
        stage
            .camera
            .jump([0., top - stage.room.area[1] * super::stage::LINE + 1.]);
        r.toggle_advance();
    });
    b.until("second page while drifting", |r, _| {
        r.stage.borrow().camera.is_drifting() && r.leaf == Leaf::Unit(1)
    });
    let r = b.window.state.screen::<Reader>().unwrap();
    assert_eq!(r.noted.unwrap().page, 1);
    assert_eq!(b.app.library().chapter(r.chapter).unwrap().progress, 2);
    b.edit(|r, ui, tx| {
        let before = r.noted.unwrap();
        r.stage.get_mut().camera.pan([0., 120.]);
        r.advance.as_mut().unwrap().spent = 29.9;
        r.timers(ui, tx, 0.1, 0.2);
        let after = r.noted.unwrap();
        assert_eq!(after.page, before.page);
        assert!(after.offset > before.offset);
    });
}

#[test]
fn covering_the_reader_releases_the_overview_images() {
    let mut b = Bench::opened(1);
    b.run("reader-pages");
    b.until("first thumbnail", |r, _| {
        r.thumbs.get(PageId::new(r.chapter, 0), None).is_some()
    });
    b.edit(|r, _, _| {
        r.close();
        assert!(r.thumbs.get(PageId::new(r.chapter, 0), None).is_none());
    });
}

#[test]
fn a_pending_turn_tracks_the_page_when_a_wide_page_changes_the_plan() {
    let mut b = Bench::opened(1);
    b.edit(|r, ui, tx| {
        r.change(ui, |p| {
            p.layout = Mode::Single;
            p.split = true;
        });
        r.engine.clear();
        let first = PageId::new(r.chapter, 0);
        r.turn_page(ui, tx, true);
        r.learn(vec![(first, (900, 600))], true);
        assert_eq!(r.goal_pages(), [PageId::new(r.chapter, 1)]);
        r.goal = None;
        r.learn(vec![(first, (200, 300))], true);
        r.change(ui, |p| {
            p.layout = Mode::Double;
            p.cover = false;
        });
        r.leaf = Leaf::Unit(1);
        r.engine.clear();
        r.turn_page(ui, tx, false);
        r.learn(vec![(first, (900, 600))], true);
        assert!(r.goal_pages().contains(&PageId::new(r.chapter, 1)));
    });
}

#[test]
fn a_pair_shift_does_not_split_an_ordinary_page_in_single_mode() {
    let mut b = Bench::opened(1);
    b.edit(|r, ui, _| {
        r.change(ui, |p| {
            p.layout = Mode::Double;
            p.cover = false;
        });
        r.shift_pairs();
        assert_eq!(r.pages_on_screen(), Some((0, 0)));
        r.change(ui, |p| {
            p.layout = Mode::Single;
            p.split = true;
        });
        assert_eq!(r.unit(), Some(sumiya_reader::layout::Unit::Page(0)));
    });
}

#[test]
fn touch_uses_the_moving_samples_and_stops_under_a_resting_finger() {
    use TouchPhase::*;
    for layout in [Mode::Strip, Mode::Single] {
        let mut b = Bench::touch(layout);
        b.finger(Started, 200., 540., 1.);
        b.finger(Moved, 200., 533., 1.01);
        assert_eq!(b.offset()[1], 0.);
        b.finger(Moved, 200., 531., 1.02);
        assert!((b.offset()[1] - 1.).abs() < 0.001);
        b.finger(Moved, 200., 480., 1.04);
        b.finger(Ended, 200., 480., 1.24);
        assert_eq!(b.offset()[1], 52.);
        b.window.frame(0.1);
        assert_eq!(b.offset()[1], 52.);
        // Several samples delivered together still have their own clock. Up has no movement.
        for (t, y, phase) in [
            (0., 500., Started),
            (0.012, 488., Moved),
            (0.032, 468., Moved),
            (0.053, 447., Moved),
            (0.055, 447., Ended),
        ] {
            b.window.touch(1, phase, 200., y, 2. + t);
        }
        b.window.frame(1. / 120.);
        let y = b.offset()[1];
        b.window.frame(0.02);
        assert!((b.offset()[1] - y - 19.).abs() < 2.);
        let caught = b.offset();
        b.finger(Started, 200., 440., 2.12);
        b.finger(Ended, 200., 440., 2.14);
        b.window.frame(0.4);
        assert_eq!(b.offset(), caught);
        assert!(!b.reader().chrome.shown);
        b.flick(3., 0.007);
        let caught = b.offset();
        b.finger(Started, 350., 650., 3.11);
        b.finger(Ended, 350., 650., 3.15);
        b.window.frame(0.06);
        assert_eq!(b.offset(), caught);
        assert_eq!(b.reader().leaf, Leaf::Unit(0));
    }
}

#[test]
fn touch_chains_quick_flicks_but_not_after_a_pause_or_reversal() {
    for layout in [Mode::Strip, Mode::Single] {
        let mut b = Bench::touch(layout);
        let mut coast = |at, wait| {
            b.finger(TouchPhase::Started, 200., 590., at);
            b.finger(TouchPhase::Moved, 200., 560., at + wait + 0.03);
            b.finger(TouchPhase::Moved, 200., 530., at + wait + 0.06);
            b.finger(TouchPhase::Ended, 200., 530., at + wait + 0.066);
            let start = b.offset()[1];
            b.window.frame(0.02);
            b.offset()[1] - start
        };
        let single = coast(1., 0.);
        let twice = coast(1.12, 0.);
        assert!(twice > single * 1.25, "{twice} after {single}");
        let later = coast(1.4, 0.6);
        assert!((later - single).abs() < 1.);
        b.finger(TouchPhase::Started, 200., 350., 2.12);
        b.finger(TouchPhase::Moved, 200., 380., 2.15);
        b.finger(TouchPhase::Moved, 200., 410., 2.18);
        b.finger(TouchPhase::Ended, 200., 410., 2.185);
        let y = b.offset()[1];
        b.window.frame(0.02);
        assert!((y - b.offset()[1] - single).abs() < 1.);
    }
}

#[test]
fn touch_changes_direction_immediately_at_a_firm_edge() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Strip);
    b.finger(Started, 200., 220., 1.);
    b.finger(Moved, 200., 420., 1.2);
    assert_eq!(b.offset(), [0., 0.]);
    b.finger(Moved, 200., 390., 1.24);
    assert_eq!(b.offset(), [0., 30.]);
    b.finger(Ended, 200., 390., 1.46);
    b.finger(Started, 240., 350., 2.);
    b.finger(Moved, 240., 540., 2.07);
    b.finger(Ended, 240., 540., 2.08);
    assert_eq!(b.offset(), [0., 0.]);
    assert!(!b.reader().stage.borrow().camera.is_moving());
}

#[test]
fn touch_keeps_a_strip_under_the_finger_when_the_pages_above_grow() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Strip);
    b.edit(|r, _, _| {
        r.stage.get_mut().camera.jump([0., 2400.]);
    });
    b.finger(Started, 200., 540., 1.);
    b.finger(Moved, 200., 500., 1.04);
    b.edit(|r, _, _| {
        let page = PageId::new(r.chapter, 0);
        let stage = r.stage.get_mut();
        assert!(stage.learn(&[(page, (160, 1000))]));
        stage.look();
        stage.publish();
    });
    let y = b.offset()[1];
    b.finger(Moved, 200., 475., 1.06);
    assert!((b.offset()[1] - y - 25.).abs() < 1.);
    b.finger(Ended, 200., 475., 1.24);
}

#[test]
fn touch_pinch_and_a_held_second_tap_do_not_open_the_bars() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    b.finger(Started, 200., 430., 1.);
    b.finger(Ended, 200., 430., 1.04);
    b.finger(Started, 200., 430., 1.12);
    b.window.touch(2, Started, 320., 430., 1.14);
    b.window.frame(0.35);
    assert!(!b.reader().chrome.shown);
    assert_eq!(b.offset(), [0., 0.]);
    b.window.touch(1, Moved, 120., 430., 1.52);
    b.window.touch(2, Moved, 400., 430., 1.52);
    b.window.frame(0.01);
    let at = b.offset();
    {
        let camera = &b.reader().stage.borrow().camera;
        assert!(camera.zoom() > 1.9);
        let [x, y] = camera.sheet_point([260., 430.]);
        assert!((x - 260.).abs() < 0.5 && (y - 430.).abs() < 0.5);
    }
    b.window.touch(2, Ended, 400., 430., 1.54);
    b.finger(Ended, 120., 430., 1.57);
    b.window.frame(0.3);
    assert_eq!(b.offset(), at);
    assert!(!b.reader().chrome.shown);
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
}

#[test]
fn touch_a_collapsing_pinch_centres_a_small_sheet_and_reopens_at_the_limit() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    b.finger(Started, 20., 400., 1.);
    b.window.touch(2, Started, 380., 400., 1.);
    for (time, left, right) in [(1.02, 196., 204.), (1.04, 200., 200.)] {
        b.window.touch(1, Moved, left, 400., time);
        b.window.touch(2, Moved, right, 400., time);
        b.window.frame(0.02);
        let stage = b.reader().stage.borrow();
        assert_eq!(stage.camera.zoom(), super::camera::ZOOM_MIN);
        assert!(stage.camera.corner().iter().all(|v| *v > 0.));
    }
    b.window.touch(1, Moved, 0., 400., 1.06);
    b.window.touch(2, Moved, 400., 400., 1.06);
    b.window.frame(0.02);
    b.window.touch(2, Ended, 400., 400., 1.07);
    b.finger(Ended, 0., 400., 1.08);
    // Another pinch stretches past the upper limit.
    b.finger(Started, 160., 400., 2.);
    b.window.touch(2, Started, 240., 400., 2.);
    b.window.touch(1, Moved, 40., 400., 2.04);
    b.window.touch(2, Moved, 360., 400., 2.04);
    b.window.frame(0.04);
    let at = b.offset();
    b.window.touch(2, Ended, 360., 400., 2.05);
    b.finger(Ended, 40., 400., 2.06);
    assert_eq!(b.offset(), at);
    assert_eq!(
        b.reader().stage.borrow().camera.zoom(),
        super::camera::ZOOM_MAX
    );
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
}

#[test]
fn touch_stops_at_the_end_without_turning_into_another_gesture() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    b.edit(|r, ui, tx| r.go(ui, tx, r.chapter, Aim::Last { end: false }));
    b.until("last page", |r, _| r.goal.is_none() && r.turn.is_none());
    b.finger(Started, 330., 430., 1.);
    b.finger(Moved, 50., 430., 1.12);
    b.finger(Ended, 50., 430., 1.13);
    assert_eq!(b.reader().leaf, Leaf::End);
    b.until("end card settled", |r, _| r.turn.is_none());
    b.finger(Started, 330., 330., 2.);
    b.finger(Moved, 50., 330., 2.12);
    b.finger(Ended, 50., 330., 2.13);
    assert!(b.reader().goal.is_none() && b.reader().turn.is_none());
    assert_eq!(b.reader().leaf, Leaf::End);
}

#[test]
fn touch_holds_automatic_scrolling_until_release() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Strip);
    b.edit(|r, _, _| r.toggle_advance());
    b.until("scrolling automatically", |r, _| {
        r.stage.borrow().camera.is_drifting()
    });
    b.finger(Started, 210., 530., 1.);
    b.finger(Moved, 210., 410., 1.12);
    let at = b.offset();
    b.window.frame(0.25);
    assert_eq!(b.offset(), at);
    b.finger(Ended, 210., 410., 1.37);
    b.window.frame(0.05);
    assert!(b.offset()[1] > at[1]);
}

#[test]
fn touch_turns_only_from_the_edge_of_a_zoomed_page() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    b.edit(|r, _, _| {
        r.stage.get_mut().camera.zoom_to(2., [200., 320.], false);
        r.settled();
    });
    b.finger(Started, 360., 350., 1.);
    b.finger(Moved, 30., 350., 1.12);
    b.finger(Ended, 30., 350., 1.13);
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
    assert_eq!(b.offset()[0], 400.);
    b.finger(Started, 360., 350., 2.);
    b.finger(Moved, 90., 350., 2.12);
    b.finger(Ended, 90., 350., 2.13);
    b.until("next zoomed page", |r, _| r.leaf == Leaf::Unit(1));
}

#[test]
fn touch_slide_reveals_the_neighbour_and_can_be_taken_back() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    b.finger(Started, 80., 440., 1.);
    b.finger(Moved, 340., 440., 1.18);
    assert!(b.reader().turn.is_none(), "firm start of the book");
    b.finger(Ended, 340., 440., 1.19);
    b.finger(Started, 360., 440., 2.);
    b.finger(Moved, 80., 440., 2.12);
    let slide = b.reader().turn.as_ref().unwrap();
    assert_eq!(slide.coming.get()[0], -272.);
    assert_eq!(slide.leaving.get()[0], 128.);
    assert_eq!(slide.pages.as_ref().unwrap()[0].0.page.index, 1);
    b.window.frame(0.1);
    assert_eq!(b.reader().turn.as_ref().unwrap().coming.get()[0], -272.);
    b.finger(Moved, 112., 440., 2.14);
    b.finger(Moved, 148., 440., 2.16);
    b.finger(Ended, 148., 440., 2.164);
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
    // The flick back outweighs even a drag past halfway. It returns, not snaps.
    let x = b.reader().turn.as_ref().unwrap().coming.get()[0];
    assert!(x < 0.);
    b.window.frame(0.04);
    assert!(b.reader().turn.as_ref().unwrap().coming.get()[0] > x);
    b.until("back to rest", |r, _| r.turn.is_none());
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
    b.finger(Started, 360., 440., 3.);
    b.finger(Moved, 80., 440., 3.12);
    b.finger(Cancelled, 80., 440., 3.13);
    b.until("cancelled by the system", |r, _| r.turn.is_none());
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
}

#[test]
fn touch_swipes_in_quick_succession_follow_the_book_direction_and_transition() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    b.edit(|r, ui, _| {
        r.change(ui, |p| {
            p.rtl = true;
            p.transition = sumiya_core::PageTransition::None;
        })
    });
    for i in 0..3 {
        let start = 1. + f64::from(i) * 0.13;
        b.finger(Started, 80., 400., start);
        b.finger(Moved, 260., 400., start + 0.08);
        assert!(b.reader().turn.is_none());
        b.finger(Ended, 260., 400., start + 0.09);
    }
    b.until("all three swipes", |r, _| r.goal.is_none());
    assert_eq!(b.reader().leaf, Leaf::Unit(3));
    assert!(b.reader().turn.is_none());
    // The right tap area goes back. It cannot be confused with the end of the swipe.
    b.finger(Started, 344., 440., 2.);
    b.finger(Ended, 344., 440., 2.05);
    b.until("tap went back", |r, _| r.goal.is_none());
    assert_eq!(b.reader().leaf, Leaf::Unit(2));
}

#[test]
fn touch_resize_during_a_swipe_cannot_release_an_old_page_or_tap() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    b.finger(Started, 360., 350., 1.);
    b.finger(Moved, 80., 350., 1.15);
    b.window.set_viewport((800., 400.), 1.);
    b.window.frame(0.02);
    b.window.frame(0.02);
    assert_eq!(b.reader().laid_for.get().size, [800., 400.]);
    b.finger(Ended, 80., 350., 1.18);
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
    assert!(b.reader().turn.is_none());
    b.finger(Started, 420., 250., 2.);
    b.finger(Moved, 420., 180., 2.1);
    b.window.set_viewport((360., 400.), 1.);
    b.window.frame(0.02);
    b.window.frame(0.02);
    let resized = b.offset();
    b.finger(Moved, 220., 100., 2.15);
    b.finger(Ended, 220., 100., 2.16);
    b.window.frame(0.35);
    assert_eq!(b.offset(), resized);
    assert!(!b.reader().chrome.shown);
}

#[test]
fn touch_zoom_waits_for_one_final_size_and_keeps_prefetch_off_the_camera() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    let neighbour = |r: &Reader| {
        r.wanted
            .iter()
            .find(|w| w.page.index == 1)
            .unwrap()
            .target
            .unwrap()
    };
    let before = neighbour(b.reader());
    b.finger(Started, 120., 460., 1.);
    b.window.touch(2, Started, 280., 460., 1.);
    for n in 1..=4 {
        let t = 1. + f64::from(n) * 0.016;
        b.window.touch(1, Moved, 120. - n as f32 * 25., 460., t);
        b.window.touch(2, Moved, 280. + n as f32 * 25., 460., t);
        b.window.frame(0.016);
        assert_eq!(neighbour(b.reader()), before);
    }
    b.window.touch(2, Ended, 380., 460., 1.08);
    b.finger(Ended, 20., 460., 1.085);
    b.window.frame(0.2);
    assert!(neighbour(b.reader()).0 > before.0);
    b.flick(2., 0.004);
    b.edit(|r, _, _| {
        assert!(r.stage.borrow().camera.coasting().is_some());
        // A header for an off-screen page becomes available mid-coast.
        r.learn(vec![(PageId::new(r.chapter, 3), (150, 730))], true);
        assert!(r.stage.borrow().camera.coasting().is_some());
    });
}

#[test]
fn the_clock_sleeps_outside_the_reader_and_follows_changes_of_wall_time() {
    use std::time::UNIX_EPOCH;
    let mut b = Bench::opened(1);
    let midnight = UNIX_EPOCH + Duration::from_secs(1_768_435_200);
    b.window.on_clock_change(super::clock_changed);
    b.window.set_wall_time(midnight + Duration::from_secs(12));
    b.edit(|_, ui, _| ui.change(|s| s.reader.show_clock = true));
    b.window.frame(1.);
    b.window.frame(1.);
    assert_eq!(b.window.next_wake(), Some(Duration::from_secs(46)));
    b.window.state.go(Route::Settings(None));
    b.window.frame(1.);
    b.window.frame(1.);
    assert!(b.window.wake_deadline().is_none());
    b.window.state.step(false);
    b.window.frame(1.);
    b.window.frame(1.);
    assert_eq!(b.window.next_wake(), Some(Duration::from_secs(42)));
    b.window.set_wall_time(midnight - Duration::from_secs(17));
    b.window
        .notify_clock_change(rune::ClockChangeKind::SystemClockAdjusted);
    b.window.frame(0.);
    assert_eq!(b.window.next_wake(), Some(Duration::from_secs(17)));
    b.window.set_live_visible(false);
    b.window.poll_hidden();
    assert!(b.window.wake_deadline().is_none());
    b.window.set_live_visible(true);
    b.window.frame(0.);
    assert_eq!(b.window.next_wake(), Some(Duration::from_secs(17)));
    b.edit(|_, ui, _| ui.change(|s| s.reader.show_clock = false));
    b.window.frame(1.);
    assert!(b.window.wake_deadline().is_none());
}

#[test]
fn turning_off_a_held_controller_stops_the_page() {
    use sumiya_platform::pad::{PadEvent, Sticks};
    let mut b = Bench::touch(Mode::Strip);
    b.edit(|r, ui, tx| {
        let (sender, events) = std::sync::mpsc::channel();
        r.pad.events = Some(events);
        sender
            .send(PadEvent::Moved(Sticks {
                left: (0., -1.),
                ..Default::default()
            }))
            .unwrap();
        r.pad_tick(ui, tx, 0.02);
        let y = r.stage.borrow().camera.at()[1];
        assert!(y > 0.);
        ui.change(|s| s.reader.controller = false);
        r.pad.start(ui);
        r.pad_tick(ui, tx, 0.02);
        assert_eq!(r.stage.borrow().camera.at()[1], y);
    });
}

#[test]
fn touch_drag_and_coast_do_not_prepare_warm_pages_again() {
    for layout in [Mode::Strip, Mode::Single] {
        for size in [(160, 800), (64, 1440)] {
            let mut b = Bench::touch_sized(layout, size);
            let fitted = |r: &Reader| {
                r.wanted.iter().all(|w| {
                    w.target.is_some()
                        && r.engine
                            .view(w.page)
                            .and_then(|v| v.plain.fitted)
                            .is_some_and(|f| {
                                Some(f.size) == w.target
                                    && f.covers(w.rows.unwrap_or((0, f.size.1)))
                            })
                })
            };
            b.until("warm pages", |r, _| fitted(r));
            if size.0 == 64 {
                // Heat the second band, then go back across the boundary of the wish.
                b.finger(TouchPhase::Started, 200., 730., 0.);
                b.finger(TouchPhase::Moved, 200., 60., 0.15);
                b.finger(TouchPhase::Ended, 200., 60., 0.4);
                b.until("two plain bands", |r, _| {
                    fitted(r)
                        && r.engine.ready(
                            PageId::new(r.chapter, 0),
                            Some((400, 9000)),
                            Some((0, 4096)),
                        )
                });
                b.finger(TouchPhase::Started, 200., 90., 0.5);
                b.finger(TouchPhase::Moved, 200., 390., 0.62);
                b.finger(TouchPhase::Ended, 200., 390., 0.88);
            }
            let at = b.offset()[1];
            let before = b.pixel_work.load(Ordering::Relaxed);
            b.flick(1., 0.006);
            for _ in 0..24 {
                b.window.frame(1. / 120.);
            }
            assert!(b.offset()[1] > at + 170.);
            b.finger(TouchPhase::Started, 200., 440., 1.31);
            b.finger(TouchPhase::Ended, 200., 440., 1.36);
            b.window.frame(0.5);
            assert!(fitted(b.reader()));
            assert_eq!(b.pixel_work.load(Ordering::Relaxed), before);
        }
    }
}

#[test]
fn touch_counts_flicks_while_the_next_chapter_is_still_opening() {
    for (count, page) in [(2, 1), (10, 3)] {
        let mut b = Bench::boundary();
        let next = b.reader().sides().next.unwrap();
        let poll = b.window.poll.take();
        for n in 0..count {
            b.forward_swipe(1. + f64::from(n) * 0.2);
        }
        let unseen = b.app.library().chapter(next).unwrap();
        assert_eq!(unseen.progress, 0);
        assert!(!unseen.finished);
        b.window.poll = poll;
        b.until("chapter landed", |r, _| r.goal.is_none());
        assert_eq!(
            (b.reader().chapter, b.reader().leaf),
            (next, Leaf::Unit(page))
        );
        let third = b.reader().sides().next.unwrap();
        let unseen = b.app.library().chapter(third).unwrap();
        assert_eq!(unseen.progress, 0);
        assert!(!unseen.finished);
    }
}

fn repeated_turns_during_open(wheel: bool) {
    let mut b = Bench::boundary();
    let next = b.reader().sides().next.unwrap();
    let poll = b.window.poll.take();
    b.window.on_key = Some(crate::key);
    for n in 0..4 {
        if wheel {
            b.window.wheel_event(
                rune::WheelEvent::new(0., -100.)
                    .at(600., 430.)
                    .ticks(Some(-1.)),
            );
        } else if n == 0 {
            b.window.key(rune::Key::PageDown.into());
        } else {
            b.window.repeat_key(rune::Key::PageDown.into());
        }
        b.window.frame(0.06);
    }
    assert_eq!(b.reader().goal.unwrap().chapter, next);
    assert_eq!(b.app.library().chapter(next).unwrap().progress, 0);
    b.window.poll = poll;
    b.until("first page of the next chapter", |r, _| r.goal.is_none());
    let saved = b.app.library().chapter(next).unwrap();
    assert_eq!((saved.progress, saved.finished), (1, false));
    assert_eq!((b.reader().chapter, b.reader().leaf), (next, Leaf::Unit(0)));
}

#[test]
fn wheel_notches_while_opening_never_finish_an_unseen_chapter() {
    repeated_turns_during_open(true);
}

#[test]
fn held_page_down_while_opening_never_finishes_an_unseen_chapter() {
    repeated_turns_during_open(false);
}

#[test]
fn the_first_open_does_not_count_an_early_turn() {
    let mut b = Bench::new(false);
    b.edit(|r, ui, tx| r.turn_page(ui, tx, true));
    b.until("first page", |r, _| r.goal.is_none());
    assert_eq!(b.reader().noted.unwrap().page, 0);
}

#[test]
fn closing_the_reader_discards_flicks_made_while_a_chapter_opens() {
    let mut b = Bench::boundary();
    let poll = b.window.poll.take();
    b.forward_swipe(1.);
    b.forward_swipe(1.2);
    b.window.state.go(Route::Settings(None));
    b.window.state.step(false);
    b.window.poll = poll;
    b.until("first page after return", |r, _| r.goal.is_none());
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
}

#[test]
fn swiping_while_panels_are_loading_does_not_skip_the_next_page() {
    let mut b = Bench::boundary();
    let poll = b.window.poll.take();
    b.forward_swipe(1.);
    b.edit(|r, _, _| r.prefs.guided = true);
    b.forward_swipe(1.2);
    b.window.poll = poll;
    b.until("guided page", |r, _| r.goal.is_none());
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
}

#[test]
fn a_mouse_or_pen_click_held_across_landing_turns_the_new_page() {
    for kind in [rune::PointerKind::Mouse, rune::PointerKind::Pen] {
        let mut b = Bench::touch(Mode::Single);
        b.window.pointer_down_with(360., 420., kind, 2, None);
        b.window.frame(0.01);
        b.edit(|r, ui, tx| r.go(ui, tx, r.chapter, Aim::Page(1)));
        assert_eq!(b.reader().leaf, Leaf::Unit(1));
        b.window.pointer_up_with(360., 420., kind, 2, None);
        b.window.frame(0.02);
        b.until("second click", |r, _| r.goal.is_none());
        assert_eq!(b.reader().leaf, Leaf::Unit(2));
    }
}

#[test]
fn a_pending_middle_click_survives_landing_and_resize() {
    for resize in [false, true] {
        let mut b = Bench::touch(Mode::Single);
        b.window.pointer_down(200., 420.);
        b.window.pointer_up(200., 420.);
        b.window.frame(0.01);
        if resize {
            b.window.set_viewport((560., 740.), 1.);
        } else {
            b.edit(|r, ui, tx| r.go(ui, tx, r.chapter, Aim::Page(1)));
        }
        b.window.frame(0.01);
        b.window.frame(0.01);
        b.window.frame(0.32);
        assert!(b.reader().chrome.shown, "resize={resize}");
    }
}

#[test]
fn a_full_width_panel_swipes_to_the_next_panel_without_panning_into_space() {
    let mut b = Bench::sized(false, 1, (200, 300), (400., 800.));
    b.until("first page", |r, _| r.noted.is_some());
    b.edit(|r, ui, tx| {
        r.change(ui, |p| {
            p.rtl = false;
            p.guided = true;
            p.fit = sumiya_core::Fit::Width;
        });
        r.go(ui, tx, r.chapter, Aim::Page(1));
    });
    b.until("first of two panels", |r, _| {
        r.leaf == Leaf::Unit(1) && r.guided.position(&r.stage.borrow().sheet) == Some((0, 2))
    });
    assert!(!b.reader().stage.borrow().camera.overflows(0));
    b.finger(TouchPhase::Started, 340., 400., 1.);
    b.finger(TouchPhase::Moved, 100., 410., 1.12);
    b.finger(TouchPhase::Ended, 100., 410., 1.14);
    let r = b.reader();
    assert_eq!(r.guided.position(&r.stage.borrow().sheet), Some((1, 2)));
    assert_eq!(r.leaf, Leaf::Unit(1));
}

#[test]
fn a_swipe_can_decide_its_direction_after_slop_on_a_page_that_fits() {
    let mut b = Bench::touch(Mode::Single);
    b.edit(|r, ui, _| r.change(ui, |p| p.fit = sumiya_core::Fit::Page));
    b.finger(TouchPhase::Started, 300., 400., 1.);
    b.finger(TouchPhase::Moved, 296., 409., 1.03);
    b.finger(TouchPhase::Moved, 100., 420., 1.16);
    b.finger(TouchPhase::Ended, 100., 420., 1.17);
    b.until("turned", |r, _| r.goal.is_none());
    assert_eq!(b.reader().leaf, Leaf::Unit(1));
}

#[test]
fn holding_zoom_returns_to_the_previous_scale_after_resize_or_hiding() {
    for resize in [true, false] {
        let mut b = Bench::opened(1);
        b.run("reader-peek");
        assert!(b.reader().stage.borrow().camera.zoom() > 2.);
        if resize {
            b.window.set_viewport((1440., 980.), 1.);
            b.window.frame(0.01);
            b.window.frame(0.01);
            b.edit(|r, _, tx| {
                r.released_key(tx);
            });
        } else {
            b.window.state.go(Route::Settings(None));
            b.window.state.step(false);
        }
        b.window.frame(0.4);
        assert_eq!(
            b.reader().stage.borrow().camera.zoom(),
            1.,
            "resize={resize}"
        );
    }
}

#[test]
fn swiping_back_from_the_end_card_moves_it_until_the_last_page_lands() {
    let mut b = Bench::touch(Mode::Single);
    b.edit(|r, ui, tx| r.go(ui, tx, r.chapter, Aim::End));
    b.until("end and last page", |r, _| {
        r.leaf == Leaf::End && r.turn.is_none() && r.is_ready(PageId::new(r.chapter, 3))
    });
    let x = b.window.find("end-title").unwrap().0;
    b.finger(TouchPhase::Started, 30., 120., 1.);
    b.finger(TouchPhase::Moved, 145., 120., 1.15);
    assert!((b.window.find("end-title").unwrap().0 - x - 107.).abs() <= 1.);
    b.finger(TouchPhase::Moved, 240., 120., 1.26);
    b.finger(TouchPhase::Ended, 240., 120., 1.27);
    assert_eq!(b.reader().leaf, Leaf::Unit(3));
    assert!(b.reader().turn.is_some());
    b.until("last page without a card", |r, keys| {
        r.turn.is_none() && !has(keys, "end-card")
    });
}

#[test]
fn a_visible_but_unfocused_phone_keeps_its_clock() {
    let mut b = Bench::touch(Mode::Single);
    b.edit(|_, ui, _| ui.change(|s| s.reader.show_clock = true));
    b.window.frame(0.5);
    b.window.state.window_mut().focused = false;
    b.window.poll = Some(|ui, _, tx| {
        let mut dirty = false;
        crate::theme::on_phone([0.; 4], || {
            dirty = ui.poll(tx);
            rune::el()
        });
        dirty
    });
    b.window
        .set_wall_time(std::time::UNIX_EPOCH + Duration::from_secs(1_768_435_200));
    b.window.frame(1.);
    b.window.frame(60.);
    assert_eq!(b.window.next_wake(), Some(Duration::from_secs(59)));
}

#[test]
fn a_mouse_or_pen_drag_survives_a_chapter_joining_above_the_strip() {
    for kind in [rune::PointerKind::Mouse, rune::PointerKind::Pen] {
        let mut b = Bench::opened(2);
        b.run("reader-chapter-next");
        b.until("next chapter", |r, _| {
            r.goal.is_none() && r.sides().previous.is_some()
        });
        b.edit(|r, ui, _| {
            r.set_layout(ui, Mode::Strip);
            r.change(ui, |p| p.continuous = false);
        });
        b.window.frame(0.2);
        b.window.pointer_down_with(500., 600., kind, 1, None);
        b.window.pointer_move_with(500., 540., kind, 1, None);
        b.window.frame(0.03);
        let chapter = b.reader().chapter;
        b.edit(|r, ui, _| {
            r.change(ui, |p| p.continuous = true);
            r.follow_strip(ui);
        });
        b.until("chapter above joined", |r, _| {
            r.stage
                .borrow()
                .flow
                .as_ref()
                .is_some_and(|f| f.has(r.sides().previous.unwrap()))
        });
        let at = b.offset()[1];
        b.window.pointer_move_with(500., 510., kind, 1, None);
        b.window.frame(0.02);
        assert_eq!(b.reader().chapter, chapter);
        assert!((b.offset()[1] - at - 30.).abs() < 1.);
        b.window.pointer_up_with(500., 510., kind, 1, None);
        b.window.frame(0.2);
        assert_eq!(b.reader().noted.unwrap().chapter, chapter);
    }
}

#[test]
fn touch_a_late_page_does_not_eat_the_next_swipe() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    b.finger(Started, 360., 410., 1.);
    // The previous request lands after this finger goes down, before it crosses slop.
    b.edit(|r, ui, tx| r.go(ui, tx, r.chapter, Aim::Page(1)));
    assert_eq!(b.reader().leaf, Leaf::Unit(1));
    b.finger(Moved, 120., 410., 1.09);
    b.finger(Ended, 120., 410., 1.10);
    b.until("second swipe landed", |r, _| r.goal.is_none());
    assert_eq!(b.reader().leaf, Leaf::Unit(2));
}

#[test]
fn touch_reversing_an_edge_swipe_returns_to_panning() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    b.edit(|r, _, _| {
        r.stage.get_mut().camera.zoom_to(2., [0., 380.], false);
        r.settled();
    });
    b.finger(Started, 160., 440., 1.);
    b.finger(Moved, 280., 440., 1.09);
    b.finger(Moved, 10., 440., 1.19);
    b.finger(Ended, 10., 440., 1.4);
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
    assert!((b.offset()[0] - 158.).abs() < 0.01);
}

#[test]
fn touch_moves_the_magnifier_instead_of_the_page() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    b.run("reader-lens");
    b.finger(Started, 170., 530., 1.);
    let from = b.reader().lens.at.get();
    b.finger(Moved, 230., 380., 1.06);
    let at = b.reader().lens.at.get();
    assert_eq!([at[0] - from[0], at[1] - from[1]], [60., -150.]);
    b.finger(Ended, 230., 380., 1.07);
    b.window.frame(0.35);
    assert_eq!(b.offset(), [0.; 2]);
    assert!(!b.reader().chrome.shown);
}

#[test]
fn touch_toggling_bars_does_not_move_the_sheet() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Strip);
    b.flick(1., 0.21);
    let before = b.offset();
    let size = b.reader().laid_for.get();
    for (time, shown) in [(2., true), (3., false)] {
        b.finger(Started, 200., 400., time);
        b.finger(Ended, 200., 400., time + 0.05);
        b.window.frame(0.41);
        assert_eq!(b.reader().chrome.shown, shown);
        assert_eq!(b.reader().laid_for.get(), size);
        assert_eq!(b.offset(), before);
    }
}

#[test]
fn touch_double_tap_and_long_press_do_not_turn_or_toggle_the_bars() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Single);
    b.finger(Started, 200., 400., 1.);
    b.finger(Ended, 200., 400., 1.04);
    b.finger(Started, 200., 400., 1.15);
    b.finger(Ended, 200., 400., 1.19);
    b.until("zoomed in", |r, _| r.stage.borrow().camera.zoom() > 1.99);
    assert!(!b.reader().chrome.shown);
    b.window.frame(0.5);
    b.finger(Started, 330., 400., 3.);
    b.window.frame(0.85);
    b.finger(Ended, 330., 400., 3.95);
    b.window.frame(0.35);
    assert!(b.window.state.window().overlays.busy());
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
    assert!(!b.reader().chrome.shown);
}

#[test]
fn a_vertical_swipe_starts_at_an_edge_and_a_landing_centres_the_page() {
    use TouchPhase::*;
    let mut b = Bench::touch(Mode::Vertical);
    b.edit(|r, _, _| {
        let c = &mut r.stage.get_mut().camera;
        c.jump([0., c.room(1, true) - 30.]);
    });
    b.finger(Started, 200., 650., 1.);
    b.finger(Moved, 200., 570., 1.06);
    b.finger(Moved, 200., 170., 1.25);
    b.finger(Ended, 200., 170., 1.26);
    assert_eq!(b.reader().leaf, Leaf::Unit(0));
    b.finger(Started, 200., 650., 2.);
    b.finger(Moved, 200., 170., 2.15);
    let slide = b.reader().turn.as_ref().unwrap();
    assert_eq!(slide.coming.get(), [0., -472.]);
    assert_eq!(
        slide.leaving.get()[1],
        b.reader().laid_for.get().area[1] as f32 - 472.
    );
    b.finger(Ended, 200., 170., 2.17);
    b.until("next page", |r, _| {
        r.leaf == Leaf::Unit(1) && r.turn.is_none()
    });
    assert_eq!(b.offset(), [0.; 2]);
}

#[test]
fn turning_a_page_during_a_peek_restores_the_original_zoom() {
    let mut b = Bench::opened(1);
    b.run("reader-peek");
    assert!(
        b.window
            .state
            .screen::<Reader>()
            .unwrap()
            .stage
            .borrow()
            .camera
            .zoom()
            > 1.
    );
    b.run("reader-next");
    b.until("next page", |r, _| r.leaf == Leaf::Unit(1));
    assert_eq!(
        b.window
            .state
            .screen::<Reader>()
            .unwrap()
            .stage
            .borrow()
            .camera
            .zoom(),
        1.
    );
}

#[test]
fn returning_to_a_tab_does_not_restart_the_strip_without_automatic_advance() {
    let mut b = Bench::opened(1);
    b.edit(|r, ui, _| {
        r.set_layout(ui, Mode::Strip);
        r.toggle_advance();
    });
    b.until("drifting", |r, _| r.stage.borrow().camera.is_drifting());
    b.window.state.open_tab(Route::Settings(None), true);
    b.window.state.select_tab(0);
    let at = |b: &Bench| {
        let r = b.window.state.screen::<Reader>().unwrap();
        assert!(r.advance.is_none());
        (r.stage.borrow().camera.at(), r.noted)
    };
    let before = at(&b);
    for _ in 0..10 {
        b.window.frame(1. / 60.);
    }
    assert_eq!(at(&b), before);
}

#[test]
fn a_turn_lands_as_soon_as_the_prefetched_band_fills_the_window() {
    // One and a half windows fit in a band, two do not.
    let mut b = Bench::sized(false, 1, (40, 840), (320., 1200.));
    b.until("first page", |r, _| r.noted.is_some());
    b.edit(|r, ui, _| {
        r.change(ui, |p| {
            p.layout = Mode::Single;
            p.fit = sumiya_core::Fit::Width;
        })
    });
    b.until("first band of the next page", |r, _| {
        let next = PageId::new(r.chapter, 1);
        let stage = r.stage.borrow();
        let target = r.target_of(&stage, next);
        r.engine
            .view(next)
            .and_then(|v| v.plain.fitted)
            .is_some_and(|f| {
                Some(f.size) == target
                    && f.size.1 > 3 * super::BAND
                    && f.covers((0, stage.room.area[1] as u32))
            })
    });
    b.edit(|r, ui, tx| {
        let next = PageId::new(r.chapter, 1);
        let target = r.target_of(&r.stage.borrow(), next);
        assert!(!r.engine.ready(next, target, Some((0, super::BAND + 1))));
        r.turn_page(ui, tx, true);
        assert_eq!(r.leaf, Leaf::Unit(1));
        assert!(r.goal.is_none());
    });
}

#[test]
fn a_strip_retries_a_failed_neighbour_with_backoff_only_when_online() {
    let mut b = Bench::opened(2);
    b.edit(|r, ui, tx| {
        r.set_layout(ui, Mode::Strip);
        let next = r.sides().next.unwrap();
        r.books.remove(&next);
        r.lay(None);
        r.clock = tx.clock();
        let mut fail = |r: &mut Reader, ui: &mut Ui| {
            if let Some(ctl) = r.loading.remove(&next) {
                ctl.cancel.cancel();
            }
            r.opened(
                ui,
                tx,
                next,
                Err(sumiya_core::Error::new(
                    sumiya_core::ErrorKind::Network,
                    "offline",
                )),
            );
        };
        fail(r, ui);
        r.follow_strip(ui);
        assert!(!r.loading.contains_key(&next));
        r.clock += 5.;
        r.follow_strip(ui);
        assert!(r.loading.contains_key(&next));
        fail(r, ui);
        r.clock += 5.;
        r.follow_strip(ui);
        assert!(!r.loading.contains_key(&next));
        r.clock += 5.;
        r.app.change_settings_here(|s| s.network.offline = true);
        r.follow_strip(ui);
        assert!(!r.loading.contains_key(&next));
        r.app.change_settings_here(|s| s.network.offline = false);
        r.follow_strip(ui);
        assert!(r.loading.contains_key(&next));
    });
    b.until("neighbour joined", |r, _| {
        r.stage
            .borrow()
            .flow
            .as_ref()
            .is_some_and(|flow| flow.has(r.sides().next.unwrap()))
    });
}

#[test]
fn declining_to_discard_a_reader_note_preserves_its_text() {
    let mut b = Bench::opened(1);
    b.run("reader-note");
    b.until("note", |_, keys| has(keys, "note-text"));
    b.window.click("note-text");
    b.window.paste("Keep these words");
    b.window.frame(1. / 60.);
    assert!(b.window.state.dismiss());
    assert!(
        b.window
            .state
            .window()
            .overlays
            .dialog::<crate::overlay::Question>()
            .is_some()
    );
    assert!(b.window.state.dismiss());
    b.window.frame(1. / 60.);
    b.window.click("note-save");
    b.until("saved note", |r, _| {
        r.book()
            .unwrap()
            .open
            .marks
            .iter()
            .any(|m| m.note == "Keep these words")
    });
}

#[test]
fn returning_to_a_reader_left_while_opening_loads_the_requested_chapter() {
    let mut b = Bench::new(false);
    let r = b.window.state.screen::<Reader>().unwrap();
    let chapter = r.chapter;
    let first = r.loading[&chapter].cancel.clone();
    b.window.state.go(Route::Library);
    assert!(first.is_cancelled());
    b.window.state.step(false);
    b.until("the original chapter", |r, _| {
        r.noted.is_some_and(|spot| spot.chapter == chapter) && r.goal.is_none()
    });
}

#[test]
fn automatic_advance_retries_a_failed_prefetch_and_waits_for_the_chapter() {
    let mut b = Bench::opened(2);
    b.edit(|r, ui, tx| {
        r.set_layout(ui, Mode::Strip);
        let next = r.sides().next.unwrap();
        r.books.remove(&next);
        r.opened(
            ui,
            tx,
            next,
            Err(sumiya_core::Error::new(
                sumiya_core::ErrorKind::Network,
                "offline",
            )),
        );
        r.stage.get_mut().camera.jump([0., f64::MAX]);
        r.toggle_advance();
        r.timers(ui, tx, 0.1, 0.1);
        assert!(r.advance.is_some());
        assert_eq!(r.loading[&next].priority(), Priority::Visible);
        assert_eq!(r.goal.unwrap().chapter, next);
    });
    b.until("the second chapter", |r, _| {
        r.sides().previous.is_some() && r.goal.is_none()
    });
}

#[test]
fn a_chapter_already_on_its_way_takes_the_priority_of_a_page_turn() {
    let mut b = Bench::opened(2);
    b.edit(|r, ui, tx| {
        let next = r.sides().next.unwrap();
        r.books.remove(&next);
        r.fetch(ui, next, Priority::Prefetch);
        let queued = r.loading[&next].clone();
        assert_ne!(queued.priority(), Priority::Visible);
        r.go(ui, tx, next, Aim::First);
        assert_eq!(queued.priority(), Priority::Visible);
    });
}

#[test]
fn a_chapter_with_a_lower_id_is_prefetched_from_the_top_when_it_comes_next() {
    let mut b = Bench::opened(2);
    b.edit(|r, ui, _| {
        r.fetch(ui, r.sides().next.unwrap(), Priority::Adjacent);
    });
    b.until("next book", |r, _| r.books.len() == 2);
    b.edit(|r, ui, _| {
        let next = r.sides().next.unwrap();
        let mut book = r.books.remove(&next).unwrap();
        let small = sumiya_core::ChapterId(r.chapter.0 - 1);
        book.open.chapter.id = small;
        book.open.shapes[0].size = Some((200, 10_000));
        r.books.insert(small, book);
        r.books
            .get_mut(&r.chapter)
            .unwrap()
            .open
            .next
            .as_mut()
            .unwrap()
            .id = small;
        r.prefs.fit = sumiya_core::Fit::Width;
        r.leaf = Leaf::Unit(3);
        r.lay(None);
        let mut requests = super::Requests::default();
        r.wants(ui, &mut requests);
        let first = requests
            .wants
            .iter()
            .find(|w| w.page == PageId::new(small, 0))
            .unwrap();
        assert!(first.target.unwrap().1 > 3 * super::BAND);
        assert_eq!(first.rows.unwrap().0, 0);
    });
}

#[test]
fn scrolling_into_another_chapter_changes_where_preferences_are_saved() {
    let mut b = Bench::opened(2);
    b.edit(|r, ui, _| r.fetch(ui, r.sides().next.unwrap(), Priority::Adjacent));
    b.until("next book", |r, _| r.books.len() == 2);
    b.edit(|r, ui, _| {
        r.set_layout(ui, Mode::Strip);
        let first = r.chapter;
        let next = r.sides().next.unwrap();
        r.set_scope(ui, PreferenceScope::Chapter(first));
        r.change(ui, |p| p.margin = 15);
        let stage = r.stage.get_mut();
        let top = stage.flow.as_ref().unwrap().span(next).unwrap().0;
        stage.camera.jump([0., top]);
        assert!(r.follow_strip(ui));
        assert_eq!(r.chapter, next);
        assert_eq!(
            r.scope,
            PreferenceScope::Manga(r.book().unwrap().open.manga.id)
        );
        assert_ne!(r.prefs.margin, 15);
        r.change(ui, |p| p.margin = 8);
        assert_eq!(r.books[&first].open.preferences.margin, 15);
    });
}

#[test]
fn a_fling_past_a_short_chapter_finishes_each_chapter_crossed() {
    let mut b = Bench::opened(3);
    b.edit(|r, ui, _| r.fetch(ui, r.sides().next.unwrap(), Priority::Adjacent));
    b.until("second chapter", |r, _| r.books.len() == 2);
    b.edit(|r, ui, _| {
        let second = r.sides().next.unwrap();
        r.fetch(
            ui,
            r.books[&second].open.next.as_ref().unwrap().id,
            Priority::Adjacent,
        );
    });
    b.until("third chapter", |r, _| r.books.len() == 3);
    b.edit(|r, ui, _| {
        r.set_layout(ui, Mode::Strip);
        let first = r.chapter;
        let second = r.sides().next.unwrap();
        let third = r.books[&second].open.next.as_ref().unwrap().id;
        let stage = r.stage.get_mut();
        let top = stage.flow.as_ref().unwrap().span(third).unwrap().0;
        stage.camera.jump([0., top]);
        r.follow_strip(ui);
        assert_eq!(r.chapter, third);
        for id in [first, second] {
            assert!(r.app.library().chapter(id).unwrap().finished);
        }
    });
}

#[test]
fn a_closed_chapter_panel_waits_to_refresh_and_a_library_refresh_reloads_marks_and_neighbours() {
    let mut b = Bench::opened(2);
    b.run("reader-chapters");
    b.until("the list", |r, _| r.list.is_some() && !r.listing);
    b.edit(|r, ui, tx| r.set_panel(ui, tx, None));
    let chapter = b.window.state.screen::<Reader>().unwrap().chapter;
    b.app
        .library()
        .add_page_mark(chapter, 0, sumiya_core::MarkKind::Bookmark, "")
        .unwrap();
    b.edit(|r, ui, _| {
        let open = &mut r.books.get_mut(&r.chapter).unwrap().open;
        open.next = None;
        open.marks.clear();
        r.event(ui, &Event::Library);
        r.refresh_chapters(ui);
        assert!(r.list.is_none() && !r.listing);
    });
    b.until("marks and the next chapter", |r, _| {
        !r.book().unwrap().open.marks.is_empty() && r.sides().next.is_some()
    });
    b.edit(|r, ui, _| {
        let open = &mut r.books.get_mut(&r.chapter).unwrap().open;
        open.next = None;
        let manga = open.manga.id;
        r.event(ui, &Event::Chapters(manga, Vec::new()));
    });
    b.until("the new neighbour", |r, _| r.sides().next.is_some());
}

#[test]
fn a_controller_dismisses_a_menu_without_turning_the_page_below_it() {
    use sumiya_platform::pad::{PadButton, PadEvent};
    let mut b = Bench::opened(1);
    b.edit(|r, ui, tx| {
        let (sender, events) = std::sync::mpsc::channel();
        r.pad.events = Some(events);
        ui.overlays().toggle("menu");
        for button in [PadButton::A, PadButton::RightShoulder, PadButton::B] {
            sender
                .send(PadEvent::Pressed {
                    button,
                    repeat: false,
                })
                .unwrap();
        }
        r.pad_tick(ui, tx, 0.02);
        assert!(!ui.window().overlays.busy());
        assert!(r.goal.is_none() && r.leaf == Leaf::Unit(0));
    });
}

#[test]
fn moving_the_comparison_does_not_turn_the_page_underneath() {
    let mut b = Bench::opened(1);
    b.edit(|r, ui, tx| {
        r.compare_with_next();
        r.screenful(ui, tx, true);
        let pages = |r: &Reader| r.compare.as_ref().unwrap().panes[0].page.index;
        assert_eq!(pages(r), 1);
        r.arrow(ui, tx, 1, true);
        assert_eq!(pages(r), 2);
        assert!(r.goal.is_none() && r.leaf == Leaf::Unit(0));
    });
}

#[test]
fn the_lens_switches_versions_and_abandons_obsolete_resamples() {
    let mut b = Bench::new(true);
    b.until("enhanced page", |r, _| {
        is_better(r) && !r.moving && r.settle.is_none()
    });
    b.edit(|r, ui, _| {
        let page = PageId::new(r.chapter, 0);
        r.toggle_lens();
        r.polish_lens(ui);
        let enhanced = &r.lens.made[&page];
        assert!(enhanced.factor.is_some());
        let token = enhanced.cancel.clone();
        r.toggle_original();
        r.polish_lens(ui);
        assert!(token.is_cancelled());
        let plain = &r.lens.made[&page];
        assert!(plain.factor.is_none());
        let token = plain.cancel.clone();
        r.close();
        assert!(token.is_cancelled());
        assert!(r.lens.made.is_empty());
    });
}

#[test]
fn a_failed_comparison_returns_to_the_original_and_can_be_tried_again() {
    let mut b = Bench::new(true);
    b.until("enhanced page", |r, _| is_better(r));
    b.run("reader-compare-side");
    for _ in 0..2 {
        b.edit(|r, ui, _| {
            let compare = r.compare.as_mut().unwrap();
            compare.panes[0].version = Version::Model("unavailable".into());
            r.make_renditions(ui);
        });
        b.until("original", |r, _| {
            let compare = r.compare.as_ref().unwrap();
            compare.panes[0].version == Version::Original && compare.made.is_empty()
        });
    }
    b.edit(|r, ui, tx| {
        r.compare.as_mut().unwrap().panes[0].version = Version::Model("one".into());
        r.make_renditions(ui);
        let token = r
            .compare
            .as_ref()
            .unwrap()
            .made
            .values()
            .next()
            .unwrap()
            .cancel
            .clone();
        r.turn_page(ui, tx, true);
        assert!(token.is_cancelled());
    });
}

#[test]
fn interrupted_enhancements_recover_on_retry_or_a_matching_system_event() {
    struct Paused(&'static str);
    #[async_trait::async_trait]
    impl Enhance for Paused {
        async fn enhance(
            &self,
            _: PageId,
            _: &Picture,
            _: u8,
            _: Option<(f32, f32)>,
            report: &(dyn Fn(f32) + Send + Sync),
            _: &Ctl,
        ) -> Result<Picture> {
            report(0.25);
            Err(sumiya_core::Error::new(sumiya_core::ErrorKind::Busy, "paused").key(self.0))
        }
    }

    for (pause, event) in [
        ("error-gpu-memory", None),
        ("error-gpu-memory", Some(Event::Memory)),
        ("error-gpu-hot", Some(Event::Settings)),
    ] {
        let mut b = Bench::opened(1);
        let page = PageId::new(b.reader().chapter, 0);
        b.edit(move |r, _, _| {
            r.engine.set_enhancer(Some(Arc::new(Paused(pause))));
            r.stale = true;
        });
        b.until("retryable enhancement", |r, _| {
            r.engine.view(page).is_some_and(|v| {
                !v.plain.is_empty()
                    && matches!(v.enhanced, Enhanced::Failed(e) if e.message_key() == pause)
            })
        });
        b.edit(move |r, ui, tx| {
            r.engine.set_enhancer(Some(Arc::new(Flat)));
            if let Some(event) = event {
                r.event(ui, &event);
            } else {
                r.retry(ui, tx, Some(page));
            }
        });
        b.until("same page enhanced", |r, _| is_better(r));
    }
}

#[test]
fn a_manual_request_enhances_only_the_asked_page_while_saving_power() {
    let mut b = Bench::new(true);
    b.edit(|_, ui, _| {
        ui.change(|s| {
            s.power.always_save = true;
            s.upscaling.on_battery = false;
        })
    });
    b.until("plain page", |r, _| r.is_ready(PageId::new(r.chapter, 0)));
    assert!(!b.app.may_enhance());
    assert!(!is_better(b.reader()));
    b.run("reader-upscale");
    b.until("requested enhancement", |r, _| is_better(r));
    b.run("reader-next");
    b.until("next original", |r, _| r.noted.is_some_and(|s| s.page == 1));
    let r = b.reader();
    let next = PageId::new(r.chapter, 1);
    assert!(matches!(
        r.engine.view(next).unwrap().enhanced,
        Enhanced::None
    ));
    assert!(!b.app.settings().upscaling.on_battery);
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
            .is_some_and(|c| c.made.values().filter(|m| m.image.is_some()).count() == 2)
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
fn resizing_a_strip_after_panel_reading_keeps_the_same_zoom_and_place() {
    let mut b = Bench::opened(1);
    b.edit(|r, ui, _| {
        r.change(ui, |p| {
            p.layout = Mode::Single;
            p.guided = true;
        })
    });
    b.until("framed", |r, _| r.guided.is_framed());
    b.edit(|r, ui, _| {
        r.set_layout(ui, Mode::Strip);
        r.stage.get_mut().camera.jump([0., 700.]);
        let before = r.spot().unwrap();
        let original = r.laid_for.get();
        r.fit_window(super::Room::new(1000., 900., 1., 46., 52.));
        r.fit_window(original);
        r.settled();
        assert!(!r.guided.is_framed());
        assert_eq!(r.stage.borrow().camera.zoom(), 1.);
        let after = r.spot().unwrap();
        assert_eq!(after.page, before.page);
        assert!((after.offset - before.offset).abs() < 0.001);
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
    b.edit(|r, _, _| {
        let old = r.stage.borrow().camera.framing();
        r.fit_window(super::Room::new(280., 1100., 1., 0., 0.));
        let resized = r.stage.borrow().camera.framing();
        assert!(resized.middle[0] < 0.5 && resized.middle[1] < 0.5);
        assert!((old.zoom - resized.zoom).abs() > 0.1);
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
                turns: 0,
            });
            let mut requests = super::Requests::default();
            r.wants(ui, &mut requests);
            let rows = |page| {
                requests
                    .wants
                    .iter()
                    .find(|w| w.page == page)
                    .unwrap()
                    .rows
                    .unwrap()
            };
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
            r.text.follow(
                &settings.ai,
                &settings.language,
                r.prefs.style.crop,
                r.prefs.rtl,
            );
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
