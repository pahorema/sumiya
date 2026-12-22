//! Measures the reader in a real window, with its ordinary work going on behind it.
//!
//! `MANGA_MEASURE_UI=1` with `MANGA_SCREEN=read/ID` opens one window, goes through four
//! exercises without a pause and closes it: back and forth between two pages, on through
//! the book, a strip moved on every frame, a strip under a brisk wheel. It takes a few
//! seconds. Every sample is a line of CSV; summaries come last. A sample ends when Rune
//! says that the frame was drawn, which is not yet when the monitor shows it.
use super::{Aim, Reader, act, nav::Leaf};
use crate::Ui;
use rune::{App, FrameStage, StageBoundary, Tx};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};
use sumiya_core::{AutoMode, Mode, PageId, PageTransition};
use sumiya_renderer::Textures;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Turns,
    Read,
    Scroll,
    Wheel,
}
const ALL: [What; 4] = [What::Turns, What::Read, What::Scroll, What::Wheel];
impl What {
    fn name(self) -> &'static str {
        match self {
            Self::Turns => "turn",
            Self::Read => "read",
            Self::Scroll => "scroll",
            Self::Wheel => "wheel",
        }
    }
    fn samples(self) -> usize {
        match self {
            Self::Turns => 32,
            Self::Read => 48,
            Self::Scroll | Self::Wheel => 360,
        }
    }
    fn is_paged(self) -> bool {
        matches!(self, Self::Turns | Self::Read)
    }
}
/// The whole run, whatever happens: nobody should have to close a window by hand.
const LIMIT: Duration = Duration::from_secs(14);
/// Between two looks at whether the next page is ready.
const BEAT: Duration = Duration::from_millis(40);

/// Where the measure is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Course {
    leg: usize,
    /// The reader has been set up for this leg.
    set: bool,
    done: usize,
}
impl Course {
    fn what(&self) -> Option<What> {
        ALL.get(self.leg).copied()
    }
    /// One more sample. True when it was the last of its leg.
    fn count(&mut self) -> bool {
        self.done += 1;
        let full = self.what().is_some_and(|w| self.done >= w.samples());
        if full {
            *self = Self {
                leg: self.leg + 1,
                ..Self::default()
            };
        }
        full
    }
}

struct Sample {
    what: What,
    /// The page, or how far down the strip.
    at: f64,
    ms: f64,
    upload: f64,
}
fn print(samples: &[Sample], hz: f64) {
    let stats = Textures::stats();
    println!("event,n,at,ms,hz,upload_ms");
    for (i, s) in samples.iter().enumerate() {
        println!(
            "{},{i},{:.2},{:.4},{hz},{:.4}",
            s.what.name(),
            s.at,
            s.ms,
            s.upload
        );
    }
    for what in ALL {
        let mut ms: Vec<f64> = samples
            .iter()
            .filter(|s| s.what == what)
            .map(|s| s.ms)
            .collect();
        if ms.is_empty() {
            println!("summary,{},no samples", what.name());
            continue;
        }
        ms.sort_by(f64::total_cmp);
        let at = |q: f64| ms[((ms.len() as f64 * q).ceil() as usize).clamp(1, ms.len()) - 1];
        let over = |hz: f64| ms.iter().filter(|v| **v > 1000. / hz * 1.2).count();
        println!(
            "summary,{},samples {},median {:.3},p95 {:.3},p99 {:.3},max {:.3},late at 240 Hz {},at 144 Hz {},at 60 Hz {}",
            what.name(),
            ms.len(),
            at(0.5),
            at(0.95),
            at(0.99),
            at(1.),
            over(240.),
            over(144.),
            over(60.)
        );
    }
    println!(
        "textures,{},{} bytes,{hz} Hz",
        stats.resident, stats.resident_bytes
    );
}

impl Reader {
    /// Every leg begins at the first page, with nothing else to do for the graphics card.
    fn set_up(&mut self, ui: &mut Ui, tx: &mut Tx, what: What) {
        ui.change(|s| s.upscaling.mode = AutoMode::Off);
        let mut prefs = self.prefs.clone();
        prefs.layout = if what.is_paged() {
            Mode::Single
        } else {
            Mode::Strip
        };
        prefs.split = false;
        prefs.guided = false;
        prefs.transition = PageTransition::None;
        self.measured(ui, prefs);
        self.go(ui, tx, self.chapter, Aim::First);
    }
    /// What the next step shows is ready.
    fn is_settled(&self, what: What) -> bool {
        let Leaf::Unit(at) = self.leaf else {
            return false;
        };
        let ready = |i: u32| self.is_ready(PageId::new(self.chapter, i));
        let beside = match what {
            What::Turns if at > 0 => at - 1,
            _ => at + 1,
        };
        self.goal.is_none() && !self.moving && self.settle.is_none() && ready(at) && ready(beside)
    }
}

/// One beat of the measure: set up a leg, turn a page, or start a strip moving.
fn beat(ui: &mut Ui, tx: &mut Tx) {
    let mut course = ui.course.get();
    let Some(what) = course.what() else { return };
    if !course.set {
        let mut open = false;
        act(ui, |r, ui| {
            open = r.book().is_some() && r.laid_for.get().area[0] > 1.;
            if open {
                r.set_up(ui, tx, what);
            }
        });
        ui.turned.set(None);
        course.set = open;
        ui.course.set(course);
        return;
    }
    if ui.turned.get().is_some() || (!what.is_paged() && course.done > 0) {
        return;
    }
    if !what.is_paged() {
        if super::showing(ui).is_some_and(|r| r.is_settled(what)) {
            step(ui, tx, what, 0);
        }
        return;
    }
    let start = Instant::now();
    let mut turned = false;
    act(ui, |r, ui| {
        if r.is_settled(what) {
            r.turn_page(ui, tx, what == What::Read || r.leaf == Leaf::Unit(0));
            turned = r.goal.is_none();
        }
    });
    // Only what was shown at once is a turn; the clock starts with the key.
    ui.turned.set(turned.then_some(start));
}

/// Take over the window when a measure was asked for.
pub fn attach(app: App<Ui>) -> App<Ui> {
    if std::env::var("MANGA_MEASURE_UI").is_ok_and(|v| v == "start") {
        return app;
    }
    if std::env::var_os("MANGA_MEASURE_UI").is_none() {
        return app;
    }
    let clock = app.handle();
    std::thread::spawn(move || {
        let start = Instant::now();
        while start.elapsed() < LIMIT {
            std::thread::sleep(BEAT);
            clock.update(beat);
        }
        eprintln!("the measure did not end in {} s", LIMIT.as_secs());
        clock.quit();
    });
    let hz = Rc::new(Cell::new(0.));
    let upload = Rc::new(Cell::new(0.));
    let (rate, timing) = (hz.clone(), upload.clone());
    let mut begun = None;
    let driver = app.handle();
    let mut samples: Vec<Sample> = Vec::with_capacity(ALL.iter().map(|w| w.samples()).sum());
    let mut previous: Option<Instant> = None;
    app.on_frame_stage(move |event| {
        if event.stage() == FrameStage::Upload {
            match event.boundary() {
                StageBoundary::Begin => begun = Some(event.at()),
                StageBoundary::End => {
                    if let Some(start) = begun.take() {
                        timing
                            .set(event.at().saturating_duration_since(start).as_secs_f64() * 1000.);
                    }
                }
            }
        }
    })
    .on_frame_encoded(move |frame| {
        if let Some(value) = frame.refresh_hz() {
            rate.set(value);
        }
    })
    .on_frame_drawn(move |window| {
        let ui = &window.state;
        let mut course = ui.course.get();
        let Some(what) = course.what() else { return };
        let (Some(start), Some(reader)) = (ui.turned.take(), super::showing(ui)) else {
            return;
        };
        let now = Instant::now();
        let at = match reader.leaf {
            Leaf::Unit(page) if what.is_paged() => f64::from(page + 1),
            _ => reader.stage.borrow().camera.at()[1],
        };
        // A turn lasts from the key to its frame, a movement from one frame to the next.
        let since = if what.is_paged() {
            Some(start)
        } else {
            previous.replace(now)
        };
        let mut last = false;
        if let Some(since) = since {
            let ms = now.saturating_duration_since(since).as_secs_f64() * 1000.;
            samples.push(Sample {
                what,
                at,
                ms,
                upload: upload.replace(0.),
            });
            last = course.count();
            ui.course.set(course);
        }
        if last {
            previous = None;
            if course.what().is_none() {
                // Writing happens outside of what is measured.
                print(&samples, hz.get());
                driver.quit();
            }
        } else if !what.is_paged() {
            let n = course.done.max(1);
            driver.update(move |ui, tx| step(ui, tx, what, n));
        }
    })
}

/// Where the strip is on a frame of the sweep: twice down and back, over twelve windows.
/// Never the same pixel twice in a row, or there would be no frame to wait for.
fn sweep(n: usize, before: f64, window: f64) -> f64 {
    let t = std::f64::consts::TAU * (n + 1) as f64 / 180.;
    let at = (window * 6. * (1. - t.cos())).round();
    if at == before.round() { at + 1. } else { at }
}
/// Move the strip for the next frame.
fn step(ui: &mut Ui, tx: &mut Tx, what: What, n: usize) {
    act(ui, |r, ui| {
        let smooth = r.smoothness(ui).max(0.25);
        let camera = &mut r.stage.get_mut().camera;
        if what == What::Scroll {
            let to = sweep(n, camera.at()[1], camera.view()[1]);
            camera.jump([camera.at()[0], to]);
        } else if n.is_multiple_of(12) {
            // Twenty notches a second.
            camera.glide([0., 120.], smooth);
        }
        r.moving = true;
        r.wake(tx);
        ui.turned.set(Some(Instant::now()));
    });
    tx.live_only();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_sweep_moves_on_every_frame() {
        let mut at = 0.;
        let mut far: f64 = 0.;
        for n in 0..What::Scroll.samples() {
            let next = sweep(n, at, 780.);
            assert!((next - at).abs() >= 1. && next >= 0., "{n}: {at} {next}");
            at = next;
            far = far.max(at);
        }
        assert!(far > 9000.);
    }
    #[test]
    fn legs_follow_one_another() {
        let mut course = Course::default();
        let mut legs = Vec::new();
        while let Some(what) = course.what() {
            course.set = true;
            if course.count() {
                legs.push(what);
                assert!(!course.set && course.done == 0);
            }
        }
        assert_eq!(legs, ALL);
    }
}
