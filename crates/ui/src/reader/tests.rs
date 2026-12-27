//! The parts of the reader that need something to enhance pages with, or somebody to read
//! them: both come later, so here stand simple ones that only pretend for the test.
use super::{Aim, Goal, Reader, compare::Version, nav::Leaf};
use crate::{
    At, Reading, Route, Ui, shell,
    state::{MAIN, Screen},
};
use rune::{Env, Runtime};
use std::{
    io::Write,
    sync::Arc,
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
        let mut window = Runtime::new(ui, shell::view, window, Env::new(true, 1.));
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
fn a_vertical_swipe_starts_at_an_edge_and_a_landing_centres_the_page() {
    let mut b = Bench::opened(1);
    b.edit(|r, ui, tx| {
        r.change(ui, |p| {
            p.layout = Mode::Vertical;
            p.fit = sumiya_core::Fit::Width;
        });
        assert!(!r.push_page([0., -60.], true));
        r.stage.get_mut().camera.jump([0., f64::MAX]);
        assert!(!r.push_page([0., -120.], false));
        assert!(r.push_page([0., -120.], true));
        assert_eq!(r.pushed.get(), [0., -120.]);
        r.turn_page(ui, tx, true);
    });
    b.until("next page", |r, _| r.leaf == Leaf::Unit(1));
    assert_eq!(
        b.window.state.screen::<Reader>().unwrap().pushed.get(),
        [0.; 2]
    );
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
