//! From what the hand does to what the reader means.
use super::camera::Xy;
use sumiya_core::WheelAction;

/// A turn of the wheel or two fingers on a touchpad, in pixels: positive moves the page
/// right and down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Roll {
    pub by: Xy,
    /// Notches, for a wheel that has them.
    pub ticks: Option<f64>,
    /// A touchpad: many small steps instead of notches.
    pub smooth: bool,
    /// The fingers have just touched down.
    pub began: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Meant {
    Scroll(Xy),
    /// Another page, forward or back.
    Turn(bool),
    /// Zoom by this factor.
    Zoom(f64),
    Nothing,
}

/// Seconds after the page stopped at its edge before the wheel turns it: the same flick
/// must not do both.
const REST: f64 = 0.18;
/// Seconds without movement that end a gesture on a touchpad.
const PAUSE: f64 = 0.18;
/// Pixels of a swipe that turn the page.
const SWIPE: f64 = 65.;

/// Remembers the gesture under way.
#[derive(Clone, Debug, Default)]
pub struct Wheel {
    sum: f64,
    /// When the wheel last moved, and when it last moved the page.
    last: f64,
    scrolled: Option<f64>,
    /// This swipe has already turned a page.
    done: bool,
}
impl Wheel {
    /// `room` tells how many pixels are left on an axis in a direction.
    pub fn feed(
        &mut self,
        now: f64,
        roll: Roll,
        action: WheelAction,
        rtl: bool,
        room: impl Fn(usize, bool) -> f64,
    ) -> Meant {
        let axis = usize::from(roll.by[0].abs() <= roll.by[1].abs());
        let delta = roll.by[axis];
        if roll.began || now - self.last > PAUSE {
            self.sum = 0.;
            self.done = false;
        }
        self.last = now;
        if delta.abs() < 0.01 {
            return Meant::Nothing;
        }
        if action == WheelAction::Zoom && axis == 1 {
            return Meant::Zoom(match roll.ticks {
                Some(ticks) => 1.2f64.powf(ticks),
                None => (delta / 300.).exp(),
            });
        }
        // Moving the page up shows what comes after it.
        let forward = delta < 0.;
        let scrolls = action != WheelAction::Turn || roll.smooth;
        if scrolls && room(axis, forward) > 0.5 {
            self.scrolled = Some(now);
            self.sum = 0.;
            return Meant::Scroll(roll.by);
        }
        if action == WheelAction::Scroll {
            return Meant::Nothing;
        }
        if self.scrolled.is_some_and(|t| now - t < REST) {
            // The tail of the movement that reached the edge.
            self.scrolled = Some(now);
            return Meant::Nothing;
        }
        self.scrolled = None;
        let turn = forward != (axis == 0 && rtl);
        if let Some(ticks) = roll.ticks.filter(|_| !roll.smooth) {
            // Wheels with fine steps send parts of a notch.
            self.sum += ticks;
            if self.sum.abs() < 0.99 {
                return Meant::Nothing;
            }
            self.sum = 0.;
            return Meant::Turn(turn);
        }
        self.sum += delta;
        if self.done || self.sum.abs() < SWIPE {
            return Meant::Nothing;
        }
        self.done = true;
        Meant::Turn(turn)
    }
}

/// The part of the window that was pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Middle,
    /// Turns the page forward or back.
    Turn(bool),
}
/// `width` is the share of the window each side takes, in percent.
pub fn zone(at: Xy, view: Xy, width: u8, vertical: bool, rtl: bool) -> Zone {
    let axis = usize::from(vertical);
    let part = at[axis] / view[axis].max(1.);
    let width = f64::from(width) / 100.;
    let after = part > 1. - width;
    if width <= 0. || !(after || part < width) {
        return Zone::Middle;
    }
    Zone::Turn(after != (rtl && !vertical))
}

/// Turns pages by itself after a while.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Advance {
    /// Seconds the present page has been on screen.
    pub spent: f64,
    pub paused: bool,
}
impl Advance {
    pub fn new() -> Self {
        Self {
            spent: 0.,
            paused: false,
        }
    }
    /// True when it is time for the next page.
    pub fn step(&mut self, dt: f64, stay: f64) -> bool {
        if self.paused {
            return false;
        }
        self.spent += dt;
        if self.spent < stay {
            return false;
        }
        self.spent = 0.;
        true
    }
    /// The reader turned the page: the new one gets its whole time.
    pub fn restart(&mut self) {
        self.spent = 0.;
    }
}

/// A second quick flick in the same direction carries half the remaining speed.
/// As in Rune's touch scroll, speeds here are in points per second.
pub fn chained(speed: Xy, caught: Option<(f64, Xy)>, now: f64) -> Xy {
    let Some((at, previous)) = caught.filter(|(at, _)| now - at <= 0.45) else {
        return speed;
    };
    std::array::from_fn(|i| {
        if now >= at && speed[i].abs() >= 250. && speed[i] * previous[i] > 0. {
            (speed[i] + previous[i] * 0.5).clamp(-8000., 8000.)
        } else {
            speed[i]
        }
    })
}

/// A quick flick counts as much as a long drag. A flick back takes it back.
pub fn swiped(moved: f64, speed: f64, width: f64) -> Option<bool> {
    let turn = if speed.abs() > 420. {
        moved.abs() > 24. && speed.signum() == moved.signum()
    } else {
        moved.abs() > width * 0.33
    };
    turn.then_some(moved < 0.)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn notch(ticks: f64) -> Roll {
        Roll {
            by: [0., ticks * 100.],
            ticks: Some(ticks),
            ..Roll::default()
        }
    }
    fn swipe(dx: f64, dy: f64, began: bool) -> Roll {
        Roll {
            by: [dx, dy],
            ticks: None,
            smooth: true,
            began,
        }
    }
    const STUCK: fn(usize, bool) -> f64 = |_, _| 0.;

    #[test]
    fn a_page_that_fits_turns_at_every_notch() {
        let mut w = Wheel::default();
        let act = WheelAction::ScrollThenTurn;
        assert_eq!(w.feed(1., notch(-1.), act, false, STUCK), Meant::Turn(true));
        assert_eq!(
            w.feed(1.05, notch(-1.), act, true, STUCK),
            Meant::Turn(true)
        );
        assert_eq!(
            w.feed(1.1, notch(1.), act, false, STUCK),
            Meant::Turn(false)
        );
        // A fine wheel needs a whole notch.
        assert_eq!(w.feed(3., notch(-0.5), act, false, STUCK), Meant::Nothing);
        assert_eq!(
            w.feed(3.02, notch(-0.5), act, false, STUCK),
            Meant::Turn(true)
        );
        // Sideways it follows the book.
        let side = |t| Roll {
            by: [t * 100., 0.],
            ticks: Some(t),
            ..Roll::default()
        };
        assert_eq!(w.feed(5., side(-1.), act, true, STUCK), Meant::Turn(false));
        assert_eq!(
            w.feed(5., notch(-1.), WheelAction::Scroll, false, STUCK),
            Meant::Nothing
        );
    }
    #[test]
    fn a_long_page_scrolls_first_and_rests_at_its_end() {
        let mut w = Wheel::default();
        let act = WheelAction::ScrollThenTurn;
        let more = |_: usize, forward: bool| if forward { 300. } else { 0. };
        assert_eq!(
            w.feed(0., notch(-1.), act, false, more),
            Meant::Scroll([0., -100.])
        );
        assert_eq!(w.feed(0.1, notch(-1.), act, false, STUCK), Meant::Nothing);
        assert_eq!(w.feed(0.2, notch(-1.), act, false, STUCK), Meant::Nothing);
        assert_eq!(
            w.feed(0.5, notch(-1.), act, false, STUCK),
            Meant::Turn(true)
        );
        assert_eq!(
            w.feed(0.6, notch(-1.), WheelAction::Turn, false, more),
            Meant::Turn(true)
        );
    }
    #[test]
    fn one_swipe_turns_one_page() {
        let mut w = Wheel::default();
        let act = WheelAction::ScrollThenTurn;
        let mut turns = 0;
        for i in 0..60 {
            let e = swipe(-9., 0., i == 0);
            turns += u32::from(matches!(
                w.feed(f64::from(i) * 0.008, e, act, false, STUCK),
                Meant::Turn(true)
            ));
        }
        assert_eq!(turns, 1);
        assert_eq!(
            w.feed(2., swipe(-70., 0., true), act, true, STUCK),
            Meant::Turn(false)
        );
    }
    #[test]
    fn zones_follow_the_book() {
        let view = [1000., 600.];
        assert_eq!(
            zone([100., 300.], view, 25, false, false),
            Zone::Turn(false)
        );
        assert_eq!(zone([100., 300.], view, 25, false, true), Zone::Turn(true));
        assert_eq!(zone([900., 300.], view, 25, false, false), Zone::Turn(true));
        assert_eq!(zone([500., 10.], view, 25, false, false), Zone::Middle);
        assert_eq!(zone([500., 590.], view, 25, true, true), Zone::Turn(true));
        assert_eq!(zone([1., 1.], view, 0, false, false), Zone::Middle);
    }
    #[test]
    fn time_and_flicks() {
        let mut a = Advance::new();
        assert!(!a.step(3., 5.) && a.step(2.5, 5.) && a.spent == 0.);
        a.paused = true;
        assert!(!a.step(60., 5.));
        assert_eq!(swiped(-400., 0., 1000.), Some(true));
        assert_eq!(swiped(60., 900., 1000.), Some(false));
        assert_eq!(swiped(60., -900., 1000.), None);
        assert_eq!(swiped(10., 0., 1000.), None);
    }
    proptest! {
        #[test]
        fn nothing_is_both(
            rolls in proptest::collection::vec((-3.0..3.0f64, -3.0..3.0f64, any::<bool>(), 0.0..0.4f64), 1..80),
            action in 0..4usize, space in 0.0..400.0f64,
        ) {
            let mut w = Wheel::default();
            let (mut now, mut left) = (0., space);
            for (x, y, smooth, wait) in rolls {
                now += wait;
                let roll = Roll { by: [x * 100., y * 100.], ticks: (!smooth).then_some(if x.abs() > y.abs() { x } else { y }), smooth, began: false };
                let meant = w.feed(now, roll, WheelAction::ALL[action], false, |axis, fwd| if axis == 1 && fwd { left } else { 0. });
                match meant {
                    Meant::Scroll(by) => { prop_assert!(left > 0.5); left = (left + by[1]).max(0.); }
                    Meant::Zoom(f) => prop_assert!(f > 0. && WheelAction::ALL[action] == WheelAction::Zoom),
                    Meant::Turn(_) => prop_assert!(WheelAction::ALL[action] != WheelAction::Scroll),
                    Meant::Nothing => {}
                }
            }
        }
    }
}
