//! What is laid out for the window right now: one screenful of pages, or the part of the
//! strip around the window. It turns places into pixels and back; drawing is elsewhere.
use super::{
    camera::{Camera, Framing, Xy},
    flow::{Flow, Mark, Measures, Part, Section, Seen},
    spread::{Placed, Spread},
};
use rune::Live;
use sumiya_core::{Fit, PageId, Preferences};
use sumiya_services::reading::BAND;

/// The height of the window at which a strip is being read, from the top.
pub const LINE: f64 = 0.35;
/// The strip is drawn this much past the window on both sides, as a share of its height,
/// so that a page is already there when it comes into sight.
const OVER: f64 = 0.6;

/// The window, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Room {
    pub size: Xy,
    /// Pixels per point.
    pub scale: f64,
    /// Where the pages go: the corner and the size.
    pub corner: Xy,
    pub area: Xy,
}
impl Room {
    pub fn new(w: f32, h: f32, scale: f32, top: f32, bottom: f32) -> Self {
        let scale = f64::from(scale).max(0.25);
        let px = |v: f32| (f64::from(v) * scale).round();
        let (top, bottom) = (px(top), px(bottom));
        Self {
            size: [px(w), px(h)],
            scale,
            corner: [0., top],
            area: [px(w).max(1.), (px(h) - top - bottom).max(1.)],
        }
    }
    pub fn points(&self, px: f64) -> f32 {
        (px / self.scale) as f32
    }
}

/// Where the reader should be after a new layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keep {
    /// Wherever they are.
    Place,
    /// At the start of what is shown: the top, on the side reading begins from.
    Start,
    End,
    /// This far down, 0 to 1.
    At(f64),
    Framing(Framing),
}

pub struct Stage {
    pub room: Room,
    pub camera: Camera,
    /// Pages of the present screenful, or those of the strip near the window.
    pub sheet: Spread,
    /// Chapters joined, in strip mode.
    pub flow: Option<Flow>,
    /// What of the strip is drawn.
    pub seen: Vec<Seen>,
    /// The strip is far longer than what a screen coordinate can tell apart: positions
    /// are counted from here.
    origin: f64,
    /// Where the reader was put on a page whose size was still a guess. It counts until
    /// they move by themselves.
    pub hold: Option<Mark>,
    pub offset: Live<[f32; 2]>,
    pub stretch: Live<f32>,
}
impl Default for Stage {
    fn default() -> Self {
        Self {
            room: Room::default(),
            camera: Camera::default(),
            sheet: Spread::default(),
            flow: None,
            seen: Vec::new(),
            origin: 0.,
            hold: None,
            offset: Live::new([0.; 2]),
            stretch: Live::new(1.),
        }
    }
}

impl Stage {
    pub fn is_strip(&self) -> bool {
        self.flow.is_some()
    }
    pub fn origin(&self) -> f64 {
        self.origin
    }
    /// Where the reading line is, in the coordinates of the strip.
    pub fn line(&self) -> f64 {
        self.camera.sheet_point([0., self.camera.view()[1] * LINE])[1]
    }

    // ── One screenful ────────────────────────────────────────────────────────────────
    pub fn lay_spread(&mut self, spread: Spread, keep: Keep, rtl: bool) {
        self.flow = None;
        self.seen.clear();
        self.origin = 0.;
        let area = self.room.area;
        let size = spread.size;
        let before = self.camera.framing();
        let (area_before, stretched) = (self.camera.view(), self.camera.is_stretched());
        let was = self.camera.at();
        self.camera.set_view(area);
        // Reading starts at the top, on the side of the first page.
        let side = if rtl { f64::MAX } else { 0. };
        match keep {
            Keep::Place => {
                // The middle of what is looked at stays in the middle, and an edge that was
                // in sight stays in sight.
                let ends = self.sheet.size;
                let at = std::array::from_fn(|i| {
                    if was[i] <= 0.5 {
                        0.
                    } else if was[i] + area_before[i] >= ends[i] - 0.5 && !stretched {
                        size[i]
                    } else {
                        before.middle[i] * size[i] - area[i] / 2.
                    }
                });
                self.camera.show(size, at);
            }
            Keep::Start => self.camera.show(size, [side, 0.]),
            Keep::End => self
                .camera
                .show(size, [size[0] - side.min(size[0]), size[1]]),
            Keep::At(down) => self.camera.show(size, [side, down * size[1]]),
            Keep::Framing(f) => self.camera.show_framed(size, f),
        }
        self.sheet = spread;
        self.publish();
    }

    // ── The strip ────────────────────────────────────────────────────────────────────
    /// How wide the strip is, in pixels.
    pub fn column(&self, prefs: &Preferences, original: Option<u32>) -> f64 {
        let [w, h] = self.room.area;
        let room = w * (1. - 2. * f64::from(prefs.margin) / 100.);
        let width = match (prefs.fit, original) {
            (Fit::Width, _) => room,
            (Fit::Original, Some(original)) => f64::from(original),
            // As wide as is comfortable: a strip across a whole wide screen would show a
            // forehead at a time.
            _ => room.min(h * 1.05).min(1150. * self.room.scale),
        };
        (width.round() * self.camera.zoom()).round().max(16.)
    }
    pub fn measures(&self, prefs: &Preferences, width: f64, between: f32, end: f32) -> Measures {
        let px = |v: f32| (f64::from(v) * self.room.scale).round();
        Measures {
            width,
            gap: px(f32::from(prefs.gap)),
            between: px(between),
            end: px(end),
        }
    }
    /// Lay the strip out again. Without a place to go to, what is read stays where it is.
    pub fn lay_flow(&mut self, sections: Vec<Section>, measures: Measures, to: Option<f64>) {
        let area = self.room.area;
        let line = area[1] * LINE;
        let place = self.flow.as_ref().and_then(|flow| {
            let at = self.line();
            let mut mark = flow.mark_at(at)?;
            // A waiting end card can become a much shorter separator. Preserve
            // the last page's position, not a fraction of the temporary card.
            let extra = if matches!(mark.part, Part::End(_)) {
                mark.fraction = 0.;
                at - flow.offset_of(mark)?
            } else {
                0.
            };
            Some((mark, extra))
        });
        let was = self.camera.at();
        match &mut self.flow {
            Some(flow) => {
                flow.rebuild(sections, measures);
            }
            None => self.flow = Some(Flow::new(sections, measures)),
        }
        let Some(flow) = &self.flow else { return };
        let size = [measures.width, flow.height()];
        self.camera.set_view(area);
        match (
            to,
            place.and_then(|(m, extra)| Some(flow.offset_of(m)? + extra)),
        ) {
            (Some(y), _) => self.camera.show(size, [(size[0] - area[0]) / 2., y]),
            (None, Some(y)) => {
                if self.camera.is_stretched() {
                    self.camera.settle();
                }
                self.camera
                    .shift(size, self.camera.at(), [was[0], y - line]);
            }
            (None, None) => self.camera.show(size, [(size[0] - area[0]) / 2., 0.]),
        }
        self.look();
        self.publish();
    }
    /// Anchor once, before the batch changes even the guessed heights of other pages.
    pub fn learn(&mut self, sizes: &[(PageId, (u32, u32))]) -> bool {
        let line = self.line();
        let Some(flow) = &mut self.flow else {
            return false;
        };
        let mark = flow.mark_at(line);
        let top = mark.and_then(|m| match m.part {
            Part::Page(page) if sizes.iter().any(|s| s.0 == page) => flow.top_of(page),
            _ => None,
        });
        if !flow.learn(sizes) {
            return false;
        }
        let place = match (mark, top) {
            // The page under the eye was a guess: what counts is how far down it one is,
            // unless a place on it was asked for.
            (
                Some(
                    m @ Mark {
                        part: Part::Page(page),
                        ..
                    },
                ),
                Some(top),
            ) => match self.hold {
                Some(hold) if hold.part == m.part => flow.offset_of(hold),
                _ => flow.top_of(page).map(|now| now + line - top),
            },
            (Some(m), _) => flow.offset_of(m),
            _ => None,
        };
        if let Some(y) = place {
            let at = self.camera.at();
            let s = self.camera.scale();
            let sheet = [flow.measures().width, flow.height()];
            self.camera
                .shift(sheet, at, [at[0], at[1] + (y - line) * s]);
        }
        true
    }
    /// What of the strip is near the window now. Returns whether it is something else than
    /// before: only then does anything have to be drawn anew.
    pub fn look(&mut self) -> bool {
        let Some(flow) = &self.flow else { return false };
        let area = self.room.area;
        let around = |share: f64| {
            let over = area[1] * share;
            let from = self.camera.sheet_point([0., -over])[1];
            let to = self.camera.sheet_point([0., area[1] + over])[1];
            flow.seen(from.max(0.), to)
        };
        // Pages that have gone out of sight cost nothing where they are. Only one that is
        // about to come in, and is not there yet, is worth drawing everything again.
        let width = flow.measures().width;
        let size = [width, flow.height()];
        if self.sheet.size == size {
            let mut near = around(OVER / 2.);
            if near.len() != 0 && near.all(|s| self.seen.contains(&s)) {
                return false;
            }
            if around(OVER).eq(self.seen.iter().copied()) {
                return false;
            }
        }
        self.seen.clear();
        self.seen.extend(around(OVER));
        self.origin = self.seen.first().map_or(0., |s| s.top);
        self.sheet.size = size;
        self.sheet.pages.clear();
        self.sheet
            .pages
            .extend(self.seen.iter().filter_map(|s| match s.part {
                Part::Page(page) => Some(Placed {
                    page,
                    x: 0.,
                    y: s.top,
                    w: width,
                    h: s.height,
                    columns: None,
                }),
                _ => None,
            }));
        true
    }

    // ── Both ─────────────────────────────────────────────────────────────────────────
    /// Hand the camera's position to the screen. Nothing else is needed for a frame that
    /// only moves.
    pub fn publish(&mut self) {
        let corner = self.camera.corner();
        let s = self.camera.scale();
        let r = &self.room;
        self.offset.set([
            r.points(corner[0]),
            r.points((corner[1] + self.origin * s).round()),
        ]);
        self.stretch.set(s as f32);
    }
    /// The rows of a page that are in the window, in pixels of its present size, and the
    /// same with some more on both sides.
    pub fn rows(&self, p: &Placed, more: f64) -> (u32, u32) {
        let area = self.room.area;
        let top = self.camera.sheet_point([0., -more * area[1]])[1] - p.y;
        let bottom = self.camera.sheet_point([0., (1. + more) * area[1]])[1] - p.y;
        (
            top.clamp(0., p.h) as u32,
            bottom.clamp(0., p.h).ceil() as u32,
        )
    }
    pub fn is_seen(&self, p: &Placed) -> bool {
        let (from, to) = self.rows(p, 0.);
        to > from
    }
    /// Which bands of its pages the window needs. Changes only every now and then while
    /// scrolling, which is when the engine has to hear about it.
    pub fn bands(&self) -> impl Iterator<Item = (PageId, u32, u32)> + '_ {
        self.sheet.pages.iter().map(|p| {
            let (from, to) = self.rows(p, 1.);
            (p.page, from / BAND, to.div_ceil(BAND))
        })
    }
    /// The page under a point of the area.
    pub fn page_under(&self, at: Xy) -> Option<(&Placed, Xy)> {
        let p = self.camera.sheet_point(at);
        self.sheet
            .pages
            .iter()
            .find(|page| page.contains(p))
            .map(|page| (page, page.fraction(p)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::spread::{Frame, compose};
    use sumiya_core::ChapterId;
    use sumiya_reader::layout::Unit;

    fn stage(w: f32, h: f32, scale: f32) -> Stage {
        Stage {
            room: Room::new(w, h, scale, 46., 46.),
            ..Stage::default()
        }
    }
    fn strip(s: &mut Stage, sizes: &[Option<(u32, u32)>], to: Option<f64>) {
        let prefs = Preferences {
            fit: Fit::Smart,
            gap: 8,
            ..Preferences::default()
        };
        let m = s.measures(&prefs, s.column(&prefs, None), 100., 300.);
        s.lay_flow(
            vec![Section {
                chapter: ChapterId(1),
                sizes: sizes.to_vec(),
            }],
            m,
            to,
        );
    }

    #[test]
    fn everything_lands_on_pixels() {
        for (w, h, scale) in [
            (1920., 1080., 1.),
            (1707., 960., 1.5),
            (1097., 617.3, 1.75),
            (1920., 1080., 2.),
        ] {
            let mut s = stage(w, h, scale);
            let f = Frame {
                view: s.room.area,
                fit: Fit::Page,
                zoom: 1.,
                rtl: true,
                gap: 0.,
            };
            s.lay_spread(
                compose(ChapterId(1), Unit::Pair(0, 1), |_| Some((801, 1207)), f),
                Keep::Start,
                true,
            );
            let [x, y] = s.offset.get();
            for v in [x, y] {
                let px = f64::from(v) * f64::from(scale);
                assert!((px - px.round()).abs() < 0.01, "{px} at {scale}");
            }
            strip(&mut s, &[Some((800, 12_000)); 6], Some(30_001.));
            for y in [10., 5000.3, 71.7] {
                s.camera.pan([0., y]);
                s.look();
                s.publish();
                let px = f64::from(s.offset.get()[1]) * f64::from(scale);
                assert!((px - px.round()).abs() < 0.02, "{px} at {scale}");
            }
        }
    }
    #[test]
    fn a_strip_is_a_comfortable_column() {
        let prefs = Preferences {
            fit: Fit::Smart,
            ..Preferences::default()
        };
        assert_eq!(stage(1920., 1080., 1.).column(&prefs, None), 1037.);
        assert_eq!(stage(3440., 1440., 1.).column(&prefs, None), 1150.);
        assert_eq!(stage(1080., 1920., 1.).column(&prefs, None), 1080.);
        assert_eq!(stage(1920., 1080., 2.).column(&prefs, None), 2075.);
        let wide = Preferences {
            fit: Fit::Width,
            margin: 10,
            ..prefs.clone()
        };
        assert_eq!(stage(1920., 1080., 1.).column(&wide, None), 1536.);
        let own = Preferences {
            fit: Fit::Original,
            ..prefs
        };
        assert_eq!(stage(1920., 1080., 1.).column(&own, Some(800)), 800.);
    }
    #[test]
    fn reading_goes_on_where_it_was_after_a_resize() {
        let sizes = [Some((800, 3000)); 20];
        let mut s = stage(1920., 1080., 1.);
        strip(&mut s, &sizes, Some(20_000.));
        let before = s.flow.as_ref().unwrap().page_at(s.line()).unwrap();
        for (w, h) in [(700., 1000.), (3440., 1440.), (720., 520.), (1920., 1080.)] {
            s.room = Room::new(w, h, 1., 46., 46.);
            strip(&mut s, &sizes, None);
            let now = s.flow.as_ref().unwrap().page_at(s.line()).unwrap();
            assert_eq!(now.0, before.0);
            assert!((now.1 - before.1).abs() < 0.002, "{now:?} {before:?}");
        }
    }
    #[test]
    fn the_next_chapter_replaces_the_wait_card_without_a_second_motion() {
        let mut s = stage(900., 540., 1.);
        let first = Section {
            chapter: ChapterId(1),
            sizes: vec![Some((900, 2000))],
        };
        let next = Section {
            chapter: ChapterId(2),
            sizes: vec![Some((900, 2400))],
        };
        let m = Measures {
            width: 900.,
            gap: 0.,
            between: 100.,
            end: 460.,
        };
        s.lay_flow(vec![first.clone()], m, Some(1980.));
        let last = s.camera.corner()[1] + 2000.;
        s.lay_flow(vec![first, next], m, None);
        assert_eq!(s.camera.corner()[1] + 2000., last);
        assert!(!s.camera.is_moving());
        assert!(s.camera.room(1, true) >= 2400.);
    }

    #[test]
    fn resizing_at_the_bottom_keeps_the_edge_of_a_refitted_page() {
        let mut s = stage(400., 800., 1.);
        let page = |size| Spread {
            size,
            ..Spread::default()
        };
        s.lay_spread(page([400., 2000.]), Keep::End, false);
        s.room = Room::new(700., 1100., 1., 46., 46.);
        s.lay_spread(page([700., 3500.]), Keep::Place, false);
        assert_eq!(s.camera.room(1, true), 0.);
    }

    #[test]
    fn zoom_on_a_strip_settles_without_a_jump() {
        let sizes = [Some((800, 3000)); 20];
        let mut s = stage(1920., 1080., 1.);
        strip(&mut s, &sizes, Some(20_000.));
        s.camera.zoom_by(1.7, [900., 346.], false);
        s.look();
        let line = s.flow.as_ref().unwrap().page_at(s.line()).unwrap();
        assert!(s.camera.is_stretched());
        strip(&mut s, &sizes, None);
        assert!(!s.camera.is_stretched());
        let now = s.flow.as_ref().unwrap().page_at(s.line()).unwrap();
        assert!(
            now.0 == line.0 && (now.1 - line.1).abs() < 0.001,
            "{now:?} {line:?}"
        );
        assert_eq!(s.sheet.size[0], (1037f64 * 1.7).round());
    }
    #[test]
    fn scrolling_draws_anew_once_for_each_page() {
        let mut s = stage(1360., 880., 1.);
        strip(&mut s, &[Some((1114, 1600)); 60], None);
        let (mut drawn, mut frames) = (0, 0);
        while s.camera.room(1, true) > 0. {
            s.camera.pan([0., 41.]);
            drawn += u32::from(s.look());
            frames += 1;
            // Whatever is in the window is always among what is drawn.
            let (top, bottom) = (s.camera.at()[1], s.camera.at()[1] + s.room.area[1]);
            for part in s.flow.as_ref().unwrap().seen(top, bottom) {
                assert!(s.seen.contains(&part));
            }
        }
        assert!(drawn <= 62 && frames > 1500, "{drawn} of {frames}");
    }
    #[test]
    fn a_guess_becomes_a_page() {
        let page = PageId::new(ChapterId(1), 1);
        let mut s = stage(1000., 900., 1.);
        strip(&mut s, &[Some((800, 1200)), None, None], None);
        let top = s.flow.as_ref().unwrap().top_of(page).unwrap();
        // Its top is in sight: that is what stays.
        s.camera.jump([0., top - 100.]);
        let before = s.camera.at()[1];
        assert!(s.learn(&[(page, (800, 12_000))]));
        assert!((s.camera.at()[1] - before).abs() < 1e-6);
        // Resumed half way down: half way down it is, once the page is known.
        strip(&mut s, &[Some((800, 1200)), None, None], None);
        let mark = Mark {
            part: Part::Page(page),
            fraction: 0.5,
        };
        let y = s.flow.as_ref().unwrap().offset_of(mark).unwrap();
        s.camera.jump([0., y - s.camera.view()[1] * LINE]);
        s.hold = Some(mark);
        s.learn(&[
            (PageId::new(ChapterId(1), 0), (800, 7200)),
            (page, (800, 12_000)),
        ]);
        let now = s.flow.as_ref().unwrap().page_at(s.line()).unwrap();
        assert!(now.0 == page && (now.1 - 0.5).abs() < 0.001, "{now:?}");
    }
    #[test]
    fn learning_a_size_above_moves_nothing_in_sight() {
        let mut s = stage(1000., 900., 1.);
        let mut sizes = vec![None; 12];
        sizes[8] = Some((800, 4000));
        strip(&mut s, &sizes, None);
        let top = s
            .flow
            .as_ref()
            .unwrap()
            .top_of(PageId::new(ChapterId(1), 8))
            .unwrap();
        s.camera.jump([0., top + 500.]);
        s.look();
        let place = |s: &Stage| {
            let p = s.sheet.pages.iter().find(|p| p.page.index == 8).unwrap();
            p.y + s.camera.corner()[1]
        };
        let before = place(&s);
        assert!(s.learn(&[(PageId::new(ChapterId(1), 2), (800, 15_000))]));
        s.look();
        assert_eq!(place(&s), before);
        assert!(!s.look());
    }
}
