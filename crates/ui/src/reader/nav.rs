//! Going through a book: what comes next, and the way back from a jump.
use sumiya_core::ChapterId;
use sumiya_reader::layout::Plan;

/// A place worth returning to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub chapter: ChapterId,
    pub page: u32,
    /// How far down the page, 0 to 1.
    pub offset: f32,
}

/// What is on screen in a book read page by page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leaf {
    /// A unit of the plan.
    Unit(u32),
    /// The card after the last page.
    End,
}
/// What the next step in a direction leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Leaf(Leaf),
    /// Into the neighbouring chapter: its beginning going forward, its end going back.
    Chapter(ChapterId),
    /// There is nothing on that side.
    Stop,
}

/// The chapters on both sides, and whether to run on into the next one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sides {
    pub next: Option<ChapterId>,
    pub previous: Option<ChapterId>,
    pub continuous: bool,
}

pub fn step(plan: &Plan, at: Leaf, forward: bool, sides: Sides) -> Step {
    match (at, forward) {
        (Leaf::Unit(unit), true) => match (plan.next(unit), sides.next) {
            (Some(next), _) => Step::Leaf(Leaf::Unit(next)),
            (None, Some(next)) if sides.continuous => Step::Chapter(next),
            _ => Step::Leaf(Leaf::End),
        },
        (Leaf::Unit(unit), false) => match (plan.previous(unit), sides.previous) {
            (Some(previous), _) => Step::Leaf(Leaf::Unit(previous)),
            (None, Some(previous)) if sides.continuous => Step::Chapter(previous),
            _ => Step::Stop,
        },
        (Leaf::End, true) => sides.next.map_or(Step::Stop, Step::Chapter),
        (Leaf::End, false) => match plan.len().checked_sub(1) {
            Some(last) => Step::Leaf(Leaf::Unit(last)),
            None => Step::Stop,
        },
    }
}

const KEEP: usize = 50;
/// Moving this many pages at once is a jump.
pub const JUMP: u32 = 3;

/// The way back from jumps, like the history of a browser.
#[derive(Clone, Debug, Default)]
pub struct Jumps {
    back: Vec<Spot>,
    forward: Vec<Spot>,
}
impl Jumps {
    /// The reader is about to leave `from` for somewhere far.
    pub fn leave(&mut self, from: Spot) {
        self.forward.clear();
        if self
            .back
            .last()
            .is_some_and(|b| b.chapter == from.chapter && b.page == from.page)
        {
            self.back.pop();
        }
        self.back.push(from);
        if self.back.len() > KEEP {
            self.back.remove(0);
        }
    }
    pub fn can(&self, back: bool) -> bool {
        !if back { &self.back } else { &self.forward }.is_empty()
    }
    /// Where to go; `now` is remembered on the other side.
    pub fn go(&mut self, back: bool, now: Spot) -> Option<Spot> {
        let (from, to) = if back {
            (&mut self.back, &mut self.forward)
        } else {
            (&mut self.forward, &mut self.back)
        };
        let spot = from.pop()?;
        to.push(now);
        Some(spot)
    }
}

/// Whether going from one page to another is a jump rather than reading on.
pub fn is_jump(from: Spot, chapter: ChapterId, page: u32) -> bool {
    from.chapter != chapter || from.page.abs_diff(page) > JUMP
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use sumiya_core::{Mode, Preferences};
    use sumiya_reader::layout::PageShape;

    const A: ChapterId = ChapterId(1);
    const B: ChapterId = ChapterId(2);
    fn plan(pages: usize, layout: Mode) -> Plan {
        let prefs = Preferences {
            layout,
            ..Preferences::default()
        };
        Plan::new(&vec![PageShape::from((800, 1200)); pages], &prefs)
    }

    #[test]
    fn chapters_run_on_or_end_with_a_card() {
        let plan = plan(4, Mode::Double);
        let run = Sides {
            next: Some(B),
            previous: Some(A),
            continuous: true,
        };
        let unit = |n| Step::Leaf(Leaf::Unit(n));
        assert_eq!(step(&plan, Leaf::Unit(0), true, run), unit(1));
        assert_eq!(step(&plan, Leaf::Unit(2), true, run), Step::Chapter(B));
        assert_eq!(step(&plan, Leaf::Unit(0), false, run), Step::Chapter(A));
        let stop = Sides {
            continuous: false,
            ..run
        };
        assert_eq!(
            step(&plan, Leaf::Unit(2), true, stop),
            Step::Leaf(Leaf::End)
        );
        assert_eq!(step(&plan, Leaf::Unit(0), false, stop), Step::Stop);
        assert_eq!(step(&plan, Leaf::End, true, stop), Step::Chapter(B));
        assert_eq!(step(&plan, Leaf::End, false, stop), unit(2));
        // The last chapter ends with a card also when chapters run on.
        let last = Sides {
            next: None,
            previous: None,
            continuous: true,
        };
        assert_eq!(
            step(&plan, Leaf::Unit(2), true, last),
            Step::Leaf(Leaf::End)
        );
        assert_eq!(step(&plan, Leaf::End, true, last), Step::Stop);
        assert_eq!(step(&plan, Leaf::Unit(0), false, last), Step::Stop);
        assert_eq!(step(&Plan::default(), Leaf::End, false, last), Step::Stop);
    }
    #[test]
    fn jumps_can_be_taken_back() {
        let spot = |page| Spot {
            chapter: A,
            page,
            offset: 0.5,
        };
        let mut j = Jumps::default();
        j.leave(spot(3));
        j.leave(spot(40));
        assert_eq!(j.go(true, spot(90)), Some(spot(40)));
        assert_eq!(j.go(true, spot(40)), Some(spot(3)));
        assert_eq!(j.go(true, spot(3)), None);
        assert_eq!(j.go(false, spot(3)), Some(spot(40)));
        assert!(j.can(true) && j.can(false));
        j.leave(spot(41));
        assert!(!j.can(false));
        assert!(is_jump(spot(3), A, 7) && !is_jump(spot(3), A, 5) && is_jump(spot(3), B, 3));
    }
    proptest! {
        #[test]
        fn walking_there_and_back(pages in 1..60usize, layout in 0..3usize, continuous: bool, next: bool) {
            let plan = plan(pages, Mode::ALL[layout]);
            let sides = Sides { next: next.then_some(B), previous: None, continuous };
            let mut at = Leaf::Unit(0);
            let mut way = vec![at];
            loop {
                match step(&plan, at, true, sides) {
                    Step::Leaf(leaf) => { at = leaf; way.push(at); }
                    Step::Chapter(c) => { prop_assert_eq!(c, B); break; }
                    Step::Stop => { prop_assert!(!next); break; }
                }
            }
            prop_assert_eq!(way.contains(&Leaf::End), !(next && continuous));
            while let Some(was) = way.pop() {
                prop_assert_eq!(at, was);
                match step(&plan, at, false, sides) {
                    Step::Leaf(leaf) => at = leaf,
                    end => { prop_assert_eq!(end, Step::Stop); prop_assert!(way.is_empty()); }
                }
            }
        }
    }
}
