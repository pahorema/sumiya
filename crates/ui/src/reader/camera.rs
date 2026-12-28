//! The part of the page that is on screen, and how it moves.
//!
//! Everything is in pixels of the screen. The camera knows nothing of pages: it has a
//! sheet of a given size, a window on it, and a motion. A frame asks it to advance and
//! reads where things are; nothing else has to be rebuilt while it moves.

/// A point or a size, across and down.
pub type Xy = [f64; 2];

pub const ZOOM_MIN: f64 = 0.25;
pub const ZOOM_MAX: f64 = 8.;

/// How a glide approaches its end: the time in which two thirds of the way are done.
const GLIDE: f64 = 0.055;
const ZOOMING: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Motion {
    Rest,
    /// Towards a place, quickly at first.
    Glide {
        to: Xy,
        tau: f64,
    },
    /// Let go with a speed, in pixels per second, that wears off.
    Fling {
        speed: Xy,
        tau: f64,
    },
    /// At a steady speed until told otherwise.
    Drift {
        speed: Xy,
    },
    /// From one framing to another, zooming on the way.
    Flight {
        from: Framing,
        to: Framing,
        spent: f64,
        lasts: f64,
    },
}

/// What a camera looks at: the middle of the window on the sheet, in fractions of the
/// sheet, and the zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Framing {
    pub middle: Xy,
    pub zoom: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Zooming {
    to: f64,
    /// The point of the window that stays where it is.
    around: Xy,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Camera {
    /// Size of the window.
    view: Xy,
    /// Size of the sheet as it is laid out.
    sheet: Xy,
    /// The sheet's first pixel in the window, seen from the sheet: positive when it has
    /// scrolled out.
    at: Xy,
    /// The zoom the reader chose, 1 when the page fits.
    zoom: f64,
    /// The zoom the sheet was laid out for.
    laid: f64,
    motion: Motion,
    zooming: Option<Zooming>,
    /// Any point of the sheet may be in the middle of the window, also one at its edge:
    /// that is how panels are framed.
    free: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            view: [1.; 2],
            sheet: [1.; 2],
            at: [0.; 2],
            zoom: 1.,
            laid: 1.,
            motion: Motion::Rest,
            zooming: None,
            free: false,
        }
    }
}

impl Camera {
    pub fn view(&self) -> Xy {
        self.view
    }
    pub fn at(&self) -> Xy {
        self.at
    }
    pub fn zoom(&self) -> f64 {
        self.zoom
    }
    /// How much larger the sheet is drawn than it was laid out. 1 at rest.
    pub fn scale(&self) -> f64 {
        self.zoom / self.laid
    }
    pub fn is_moving(&self) -> bool {
        self.motion != Motion::Rest || self.zooming.is_some()
    }
    pub fn is_zooming(&self) -> bool {
        self.zooming.is_some() || matches!(self.motion, Motion::Flight { .. })
    }
    pub fn is_drifting(&self) -> bool {
        matches!(self.motion, Motion::Drift { .. })
    }
    /// Drawn at another size than it was laid out for.
    pub fn is_stretched(&self) -> bool {
        (self.scale() - 1.).abs() > 1e-6
    }
    fn drawn(&self) -> Xy {
        let s = self.scale();
        self.sheet.map(|v| v * s)
    }

    /// Where the sheet's corner is in the window, on a whole pixel.
    pub fn corner(&self) -> Xy {
        let drawn = self.drawn();
        std::array::from_fn(|i| {
            if drawn[i] <= self.view[i] && !self.free {
                ((self.view[i] - drawn[i]) / 2.).floor()
            } else {
                -self.at[i].round()
            }
        })
    }
    /// The point of the sheet, as laid out, under a point of the window.
    pub fn sheet_point(&self, window: Xy) -> Xy {
        let (corner, s) = (self.corner(), self.scale());
        std::array::from_fn(|i| (window[i] - corner[i]) / s)
    }

    /// How far the window can go: the least and the most.
    fn range(&self, i: usize) -> (f64, f64) {
        let drawn = self.drawn()[i];
        if self.free {
            let half = self.view[i] / 2.;
            return (-half, drawn - half);
        }
        (0., (drawn - self.view[i]).max(0.))
    }
    fn clamp(&self, at: Xy) -> Xy {
        std::array::from_fn(|i| {
            let (lo, hi) = self.range(i);
            at[i].clamp(lo, hi)
        })
    }
    /// Pixels left to scroll in a direction: -1 or 1 across, -1 or 1 down.
    pub fn room(&self, axis: usize, forward: bool) -> f64 {
        let (lo, hi) = self.range(axis);
        let at = match self.motion {
            Motion::Glide { to, .. } => to[axis],
            _ => self.at[axis],
        };
        (if forward { hi - at } else { at - lo }).max(0.)
    }
    pub fn overflows(&self, axis: usize) -> bool {
        self.drawn()[axis] > self.view[axis] + 0.5
    }

    // ── What is being looked at ──────────────────────────────────────────────────────
    pub fn set_view(&mut self, view: Xy) {
        self.view = view.map(|v| v.max(1.));
        self.at = self.clamp(self.at);
    }
    /// A sheet laid out for the present zoom, seen from a given place.
    pub fn show(&mut self, sheet: Xy, at: Xy) {
        self.sheet = sheet;
        self.laid = self.zoom;
        self.free = false;
        self.at = self.clamp(at);
        self.motion = Motion::Rest;
    }
    /// The same framing on a sheet laid out for the present zoom, during or after a flight.
    pub fn show_framed(&mut self, sheet: Xy, framing: Framing) {
        self.sheet = sheet;
        self.laid = self.zoom;
        self.motion = Motion::Rest;
        self.frame(framing);
    }
    /// The same place on a sheet that was laid out again: what was at `from` is now at
    /// `to`. A motion under way goes on.
    pub fn shift(&mut self, sheet: Xy, from: Xy, to: Xy) {
        self.sheet = sheet;
        let by: Xy = std::array::from_fn(|i| to[i] - from[i]);
        self.at = std::array::from_fn(|i| self.at[i] + by[i]);
        if let Motion::Glide { to, .. } = &mut self.motion {
            for i in 0..2 {
                to[i] += by[i];
            }
        }
        self.at = self.clamp(self.at);
    }
    /// The sheet is now laid out for the present zoom.
    pub fn settle(&mut self) {
        self.laid = self.zoom;
        self.zooming = None;
    }
    pub fn set_zoom(&mut self, zoom: f64) {
        self.zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        self.laid = self.zoom;
        self.zooming = None;
    }

    // ── Moving ───────────────────────────────────────────────────────────────────────
    pub fn stop(&mut self) {
        self.motion = Motion::Rest;
        self.zooming = None;
    }
    pub fn jump(&mut self, at: Xy) {
        self.motion = Motion::Rest;
        self.at = self.clamp(at);
    }
    /// Follow the hand.
    pub fn pan(&mut self, by: Xy) {
        if !matches!(self.motion, Motion::Drift { .. }) {
            self.motion = Motion::Rest;
        }
        self.at = self.clamp([self.at[0] + by[0], self.at[1] + by[1]]);
    }
    /// Glide by some pixels, on top of a glide that has not ended.
    pub fn glide(&mut self, by: Xy, smoothness: f64) {
        let from = match self.motion {
            Motion::Glide { to, .. } => to,
            _ => self.at,
        };
        self.glide_to([from[0] + by[0], from[1] + by[1]], smoothness);
    }
    /// `smoothness` goes from 0, which jumps, to 1, which floats.
    pub fn glide_to(&mut self, to: Xy, smoothness: f64) {
        let to = self.clamp(to);
        if smoothness <= 0. {
            self.jump(to);
            return;
        }
        self.motion = Motion::Glide {
            to,
            tau: GLIDE * (0.4 + 1.6 * smoothness),
        };
    }
    /// The speed still left when a finger catches the sheet.
    pub fn coasting(&self) -> Option<Xy> {
        match self.motion {
            Motion::Fling { speed, .. } => Some(speed),
            _ => None,
        }
    }
    /// Let go while moving at `speed` pixels per second.
    pub fn fling(&mut self, speed: Xy, inertia: f64) {
        let speed: Xy = std::array::from_fn(|i| {
            if self.room(i, speed[i] > 0.) > 0. {
                speed[i]
            } else {
                0.
            }
        });
        let fast = speed[0].hypot(speed[1]) > 60.;
        self.motion = if fast && inertia > 0. {
            Motion::Fling {
                speed,
                tau: 0.08 + 0.55 * inertia,
            }
        } else {
            Motion::Rest
        };
    }
    /// Move at a steady speed; zero stops.
    pub fn drift(&mut self, speed: Xy) {
        self.motion = if speed == [0.; 2] {
            Motion::Rest
        } else {
            Motion::Drift { speed }
        };
    }
    /// Zoom towards a point of the window. Steps add up while the zoom is under way.
    pub fn zoom_by(&mut self, factor: f64, around: Xy, animate: bool) {
        let from = self.zooming.map_or(self.zoom, |z| z.to);
        self.zoom_to(from * factor, around, animate);
    }
    pub fn zoom_to(&mut self, zoom: f64, around: Xy, animate: bool) {
        let to = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        self.motion = Motion::Rest;
        self.zooming = Some(Zooming { to, around });
        if !animate {
            self.zoom_now(to, around);
            self.zooming = None;
        }
    }
    fn zoom_now(&mut self, zoom: f64, around: Xy) {
        // The true corner, not the one on a whole pixel: roundings would add up.
        let drawn = self.drawn();
        let corner: Xy = std::array::from_fn(|i| {
            if drawn[i] <= self.view[i] && !self.free {
                (self.view[i] - drawn[i]) / 2.
            } else {
                -self.at[i]
            }
        });
        let ratio = zoom / self.zoom;
        self.zoom = zoom;
        // What is under the point stays under it, except where the sheet is centred.
        self.at = self.clamp(std::array::from_fn(|i| {
            (around[i] - corner[i]) * ratio - around[i]
        }));
    }

    // ── Framings, for panels ─────────────────────────────────────────────────────────
    pub fn framing(&self) -> Framing {
        let point = self.sheet_point([self.view[0] / 2., self.view[1] / 2.]);
        Framing {
            middle: std::array::from_fn(|i| point[i] / self.sheet[i].max(1.)),
            zoom: self.zoom,
        }
    }
    /// The framing that fills the window with a rectangle of the sheet, given in
    /// fractions: its corner and its size.
    pub fn framing_of(&self, corner: Xy, size: Xy) -> Framing {
        // The sheet at zoom 1.
        let sheet = self.sheet.map(|v| v / self.laid);
        let zoom = (0..2)
            .map(|i| self.view[i] / (sheet[i] * size[i]).max(1.))
            .fold(f64::MAX, f64::min)
            .clamp(ZOOM_MIN, ZOOM_MAX);
        Framing {
            middle: std::array::from_fn(|i| corner[i] + size[i] / 2.),
            zoom,
        }
    }
    fn frame(&mut self, f: Framing) {
        self.zoom = f.zoom;
        let drawn = self.drawn();
        self.free = true;
        self.at = std::array::from_fn(|i| f.middle[i] * drawn[i] - self.view[i] / 2.);
    }
    pub fn fly(&mut self, to: Framing, lasts: f64) {
        self.zooming = None;
        if lasts <= 0. {
            self.motion = Motion::Rest;
            self.frame(to);
            return;
        }
        self.motion = Motion::Flight {
            from: self.framing(),
            to,
            spent: 0.,
            lasts,
        };
    }

    /// Let `dt` seconds pass. Returns whether anything moved.
    pub fn step(&mut self, dt: f64) -> bool {
        let dt = dt.clamp(0., 0.1);
        let before = (self.at, self.zoom);
        if let Some(z) = self.zooming {
            // Zoom is felt as a ratio, so it is the ratio that wears off.
            let left = (z.to / self.zoom).ln();
            if left.abs() < 0.0008 {
                self.zoom_now(z.to, z.around);
                self.zooming = None;
            } else {
                let next = self.zoom * (left * (1. - (-dt / ZOOMING).exp())).exp();
                self.zoom_now(next, z.around);
            }
        }
        match self.motion {
            Motion::Rest => {}
            Motion::Glide { to, tau } => {
                let part = 1. - (-dt / tau).exp();
                let to = self.clamp(to);
                self.at = std::array::from_fn(|i| self.at[i] + (to[i] - self.at[i]) * part);
                if (0..2).all(|i| (to[i] - self.at[i]).abs() < 0.4) {
                    self.at = to;
                    self.motion = Motion::Rest;
                }
            }
            Motion::Fling { speed, tau } => {
                let wear = (-dt / tau).exp();
                let to: Xy = std::array::from_fn(|i| self.at[i] + speed[i] * tau * (1. - wear));
                let next = self.clamp(to);
                // Against an edge the speed is gone.
                let speed: Xy = std::array::from_fn(|i| {
                    if next[i] == to[i] {
                        speed[i] * wear
                    } else {
                        0.
                    }
                });
                self.at = next;
                self.motion = if speed[0].hypot(speed[1]) < 12. {
                    Motion::Rest
                } else {
                    Motion::Fling { speed, tau }
                };
            }
            Motion::Drift { speed } => {
                self.at = self.clamp([self.at[0] + speed[0] * dt, self.at[1] + speed[1] * dt]);
            }
            Motion::Flight {
                from,
                to,
                spent,
                lasts,
            } => {
                let spent = spent + dt;
                if spent >= lasts {
                    self.motion = Motion::Rest;
                    self.frame(to);
                } else {
                    let t = spent / lasts;
                    let eased = t * t * (3. - 2. * t);
                    let zoom = from.zoom * (to.zoom / from.zoom).powf(eased);
                    // Zooming in, most of the way across is done while far away.
                    let across = if (to.zoom - from.zoom).abs() < 1e-9 {
                        eased
                    } else {
                        (1. / from.zoom - 1. / zoom) / (1. / from.zoom - 1. / to.zoom)
                    };
                    let middle = std::array::from_fn(|i| {
                        from.middle[i] + (to.middle[i] - from.middle[i]) * across
                    });
                    self.motion = Motion::Flight {
                        from,
                        to,
                        spent,
                        lasts,
                    };
                    self.frame(Framing { middle, zoom });
                }
            }
        }
        before != (self.at, self.zoom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn camera(sheet: Xy) -> Camera {
        let mut c = Camera::default();
        c.set_view([1000., 800.]);
        c.show(sheet, [0., 0.]);
        c
    }
    fn run(c: &mut Camera, hz: f64) -> f64 {
        let mut t = 0.;
        while c.is_moving() {
            c.step(1. / hz);
            t += 1. / hz;
            assert!(t < 10., "never ends: {c:?}");
        }
        t
    }

    #[test]
    fn small_sheets_are_centred_on_whole_pixels() {
        let c = camera([601., 700.]);
        assert_eq!(c.corner(), [199., 50.]);
        assert!(!c.overflows(0) && !c.overflows(1));
    }
    #[test]
    fn wheel_steps_add_up_and_stop_at_the_edge() {
        for hz in [60., 144., 240.] {
            let mut c = camera([1000., 5000.]);
            c.glide([0., 100.], 0.5);
            c.step(1. / hz);
            c.glide([0., 100.], 0.5);
            let took = run(&mut c, hz);
            assert_eq!(c.at(), [0., 200.]);
            assert!(took < 0.8, "{took}");
            c.glide([0., 1e6], 0.5);
            assert_eq!(c.room(1, true), 0.);
            run(&mut c, hz);
            assert_eq!(c.at(), [0., 4200.]);
        }
    }
    #[test]
    fn a_flick_goes_as_far_at_any_frame_rate() {
        let mut ends = Vec::new();
        for hz in [30., 60., 240.] {
            let mut c = camera([1000., 50_000.]);
            c.fling([0., 3000.], 0.5);
            run(&mut c, hz);
            ends.push(c.at()[1]);
        }
        assert!(ends.iter().all(|e| (e - ends[0]).abs() < 12.), "{ends:?}");
        assert!(ends[0] > 700.);
        let mut c = camera([1000., 50_000.]);
        c.fling([0., 3000.], 0.);
        assert!(!c.is_moving());
    }
    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let mut c = camera([1000., 800.]);
        let around = [700., 200.];
        let under = c.sheet_point(around);
        c.zoom_by(2., around, true);
        while c.is_moving() {
            c.step(1. / 240.);
            let now = c.sheet_point(around);
            assert!((now[0] - under[0]).abs() < 1.1 && (now[1] - under[1]).abs() < 1.1);
        }
        assert!((c.zoom() - 2.).abs() < 1e-9 && c.is_stretched());
        c.settle();
        assert!(!c.is_stretched());
        // Back to the size that fits: centred again, whatever the pointer does.
        c.show([2000., 1600.], c.at());
        c.zoom_by(0.5, [0., 0.], false);
        c.show([1000., 800.], [0., 0.]);
        assert_eq!(c.corner(), [0., 0.]);
    }
    #[test]
    fn panels_are_framed_and_left_smoothly() {
        let mut c = camera([800., 800.]);
        let f = c.framing_of([0.5, 0.], [0.5, 0.25]);
        assert_eq!((f.middle, f.zoom), ([0.75, 0.125], 2.5));
        c.fly(f, 0.3);
        let mut last = c.zoom();
        while c.is_moving() {
            c.step(1. / 120.);
            assert!(c.zoom() >= last);
            last = c.zoom();
        }
        let now = c.framing();
        assert!(
            (now.middle[0] - 0.75).abs() < 0.002 && (now.middle[1] - 0.125).abs() < 0.002,
            "{now:?}"
        );
    }
    #[test]
    fn a_sheet_that_grows_above_does_not_move_what_is_seen() {
        let mut c = camera([1000., 5000.]);
        c.jump([0., 1000.]);
        c.glide([0., 300.], 0.5);
        c.shift([1000., 7000.], [0., 1000.], [0., 3000.]);
        assert_eq!(c.at(), [0., 3000.]);
        run(&mut c, 120.);
        assert_eq!(c.at(), [0., 3300.]);
    }
    proptest! {
        #[test]
        fn the_window_never_leaves_the_sheet(
            w in 10..5000u32, h in 10..90_000u32,
            moves in proptest::collection::vec((0..6u8, -4000..4000i32, -4000..4000i32), 1..40),
        ) {
            let mut c = camera([f64::from(w), f64::from(h)]);
            for (what, x, y) in moves {
                let by = [f64::from(x), f64::from(y)];
                match what {
                    0 => c.pan(by),
                    1 => c.glide(by, 0.5),
                    2 => c.fling(by, 0.7),
                    3 => c.zoom_by(1. + by[0] / 8000., [500., 400.], true),
                    4 => c.drift(by),
                    _ => c.stop(),
                }
                for _ in 0..20 {
                    c.step(1. / 90.);
                    let (corner, drawn) = (c.corner(), c.drawn());
                    for i in 0..2 {
                        if drawn[i] > c.view()[i] {
                            prop_assert!(corner[i] <= 0.5 && corner[i] + drawn[i] >= c.view()[i] - 1.5, "{c:?}");
                        } else {
                            prop_assert!(corner[i] >= 0. && corner[i] + drawn[i] <= c.view()[i] + 1.);
                        }
                    }
                    prop_assert!(c.zoom() >= ZOOM_MIN && c.zoom() <= ZOOM_MAX);
                }
            }
        }
    }
}
