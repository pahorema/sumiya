//! Which pages to have ready, and in what order, from how the reader is moving.
use std::{collections::VecDeque, time::Duration};
use sumiya_core::{ChapterId, PageId, Priority};

/// Turns remembered to judge the pace.
const MEMORY: usize = 12;
/// Faster than this and the reader is looking for a place, not reading.
const FLICK: Duration = Duration::from_millis(260);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// Nothing to go by yet.
    Unknown,
    /// One page stays for about this long.
    Steady(Duration),
    /// Racing through pages or dragging the slider.
    Searching,
}

/// Remembers how the reader has been moving.
#[derive(Clone, Debug, Default)]
pub struct Movement {
    /// Seconds between turns and their direction, newest last.
    turns: VecDeque<(f64, i8)>,
    last: Option<f64>,
}
impl Movement {
    /// The reader went from one page to another at `now` (seconds on any clock).
    pub fn turned(&mut self, now: f64, from: i64, to: i64) {
        let step = to - from;
        if step == 0 {
            return;
        }
        if step.abs() > 3 {
            // A jump says nothing about the pace, but the past no longer applies.
            self.turns.clear();
            self.last = Some(now);
            return;
        }
        if let Some(last) = self.last {
            // A pause to answer the door is not reading speed.
            let gap = (now - last).clamp(0., 180.);
            self.turns.push_back((gap, step.signum() as i8));
            if self.turns.len() > MEMORY {
                self.turns.pop_front();
            }
        }
        self.last = Some(now);
    }
    /// The slider is being dragged.
    pub fn scrubbing(&mut self, now: f64) {
        self.turns.clear();
        self.turns.extend([(0.1, 1), (0.1, 1)]);
        self.last = Some(now);
    }
    pub fn forward(&self) -> bool {
        // The two latest turns decide: going back once to check something does not
        // reverse the direction of reading.
        let recent: i32 = self
            .turns
            .iter()
            .rev()
            .take(2)
            .map(|t| i32::from(t.1))
            .sum();
        recent > -2
    }
    pub fn pace(&self, now: f64) -> Pace {
        if self.last.is_some_and(|last| now - last > 1.5) && self.fast() {
            return Pace::Unknown;
        }
        if self.fast() {
            return Pace::Searching;
        }
        let mut gaps = [0.; MEMORY];
        let mut count = 0;
        for &(gap, _) in &self.turns {
            if gap >= FLICK.as_secs_f64() {
                gaps[count] = gap;
                count += 1;
            }
        }
        if count == 0 {
            return Pace::Unknown;
        }
        gaps[..count].sort_unstable_by(f64::total_cmp);
        Pace::Steady(Duration::from_secs_f64(gaps[count / 2]))
    }
    fn fast(&self) -> bool {
        self.turns.len() >= 2
            && self
                .turns
                .iter()
                .rev()
                .take(2)
                .all(|t| t.0 < FLICK.as_secs_f64())
    }
}

/// A neighbouring chapter, if there is one, and how many pages it has if known.
pub type Neighbour = Option<(ChapterId, Option<u32>)>;

#[derive(Clone, Debug)]
pub struct Situation<'a> {
    pub chapter: ChapterId,
    pub pages: u32,
    /// Pages on screen, in reading order. Never empty.
    pub visible: &'a [u32],
    pub next: Neighbour,
    pub previous: Neighbour,
    pub pace: Pace,
    pub forward: bool,
    /// What the reader asked to have ready at least.
    pub preload: u32,
    /// Typical time to make one page ready.
    pub cost: Duration,
    /// How many decoded pages fit in memory.
    pub capacity: u32,
}

/// The pages to have, most urgent first. The visible ones always come first.
pub fn plan(s: &Situation<'_>, out: &mut Vec<(PageId, Priority)>) {
    out.clear();
    out.extend(
        s.visible
            .iter()
            .map(|i| (PageId::new(s.chapter, *i), Priority::Visible)),
    );
    let (Some(&first), Some(&last)) = (s.visible.first(), s.visible.last()) else {
        return;
    };
    let room = (s.capacity as usize).saturating_sub(out.len()).max(1);
    let (ahead, behind) = match s.pace {
        // Work for pages that fly past would only delay the one they stop at.
        Pace::Searching => (1, 0),
        Pace::Unknown => (s.preload.max(1), 1),
        Pace::Steady(stay) => {
            // Enough to absorb one page that takes three times as long as usual.
            let needed =
                (s.cost.as_secs_f64() * 3. / stay.as_secs_f64().max(0.05)).ceil() as u32 + 1;
            (s.preload.max(needed).min(24), if s.forward { 1 } else { 2 })
        }
    };
    let after = |n: u32| -> Option<PageId> {
        let i = last + n;
        if i < s.pages {
            return Some(PageId::new(s.chapter, i));
        }
        let (chapter, pages) = s.next?;
        let i = i - s.pages;
        // Without its length only the beginning is certain to exist.
        (i < pages.unwrap_or(2)).then_some(PageId::new(chapter, i))
    };
    let before = |n: u32| -> Option<PageId> {
        if n <= first {
            return Some(PageId::new(s.chapter, first - n));
        }
        let (chapter, pages) = s.previous?;
        let back = n - first;
        pages
            .and_then(|p| p.checked_sub(back))
            .map(|i| PageId::new(chapter, i))
    };
    let mut push = |page: Option<PageId>, near: bool| {
        if let Some(page) = page {
            let priority = if near {
                Priority::Adjacent
            } else {
                Priority::Prefetch
            };
            out.push((page, priority));
        }
    };
    // A pair on screen means the next turn shows two pages.
    let unit = s.visible.len().clamp(1, 2) as u32;
    for n in 1..=ahead.max(behind) {
        let near = n <= unit && s.pace != Pace::Searching;
        let (lead, trail): (Option<PageId>, Option<PageId>) = if s.forward {
            (after(n), before(n))
        } else {
            (before(n), after(n))
        };
        if n <= ahead {
            push(lead, near);
        }
        if n <= behind {
            push(trail, near && n == 1);
        }
    }
    out.truncate(s.visible.len() + room);
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn situation() -> Situation<'static> {
        Situation {
            chapter: ChapterId(1),
            pages: 20,
            visible: &[5],
            next: Some((ChapterId(2), Some(18))),
            previous: Some((ChapterId(3), Some(10))),
            pace: Pace::Unknown,
            forward: true,
            preload: 3,
            cost: Duration::from_millis(80),
            capacity: 60,
        }
    }
    fn pages(s: &Situation<'_>) -> Vec<(i64, u32)> {
        let mut out = Vec::new();
        plan(s, &mut out);
        out.iter().map(|(p, _)| (p.chapter.0, p.index)).collect()
    }

    #[test]
    fn ahead_first_then_behind() {
        assert_eq!(
            pages(&situation()),
            [(1, 5), (1, 6), (1, 4), (1, 7), (1, 8)]
        );
        let back = Situation {
            forward: false,
            ..situation()
        };
        assert_eq!(pages(&back), [(1, 5), (1, 4), (1, 6), (1, 3), (1, 2)]);
    }
    #[test]
    fn runs_on_into_the_next_chapter() {
        let end = Situation {
            visible: &[18, 19],
            ..situation()
        };
        assert_eq!(
            pages(&end),
            [(1, 18), (1, 19), (2, 0), (1, 17), (2, 1), (2, 2)]
        );
        let unknown = Situation {
            visible: &[19],
            next: Some((ChapterId(2), None)),
            preload: 6,
            ..situation()
        };
        assert_eq!(pages(&unknown), [(1, 19), (2, 0), (1, 18), (2, 1)]);
        let start = Situation {
            visible: &[0],
            forward: false,
            ..situation()
        };
        assert_eq!(pages(&start)[1], (3, 9));
    }
    #[test]
    fn slow_pages_are_started_earlier() {
        let online = Situation {
            pace: Pace::Steady(Duration::from_secs(4)),
            cost: Duration::from_secs(5),
            ..situation()
        };
        assert!(pages(&online).len() >= 6);
        let searching = Situation {
            pace: Pace::Searching,
            ..online
        };
        assert_eq!(pages(&searching), [(1, 5), (1, 6)]);
    }
    #[test]
    fn pace_from_turns() {
        let mut m = Movement::default();
        assert_eq!(m.pace(0.), Pace::Unknown);
        for i in 0..6 {
            m.turned(f64::from(i) * 4., i64::from(i), i64::from(i) + 1);
        }
        assert_eq!(m.pace(20.), Pace::Steady(Duration::from_secs(4)));
        assert!(m.forward());
        m.turned(24., 6, 5);
        assert!(m.forward());
        m.turned(28., 5, 4);
        assert!(!m.forward());
        for i in 0..3 {
            m.turned(28.1 + f64::from(i) * 0.1, i64::from(i), i64::from(i) + 1);
        }
        assert_eq!(m.pace(28.4), Pace::Searching);
        // Once the pages stop flying, the usual work resumes.
        assert_eq!(m.pace(30.), Pace::Unknown);
    }
    proptest! {
        #[test]
        fn plans_are_unique_and_real(
            pages in 1..60u32, at in 0..60u32, pair in any::<bool>(), forward in any::<bool>(),
            preload in 0..20u32, cost in 0..9000u64, stay in 1..30u64, capacity in 0..80u32,
            next in proptest::option::of(proptest::option::of(1..40u32)),
        ) {
            let at = at.min(pages - 1);
            let mut visible = vec![at];
            if pair && at + 1 < pages { visible.push(at + 1); }
            let s = Situation {
                chapter: ChapterId(1), pages, visible: &visible,
                next: next.map(|n| (ChapterId(2), n)), previous: None,
                pace: Pace::Steady(Duration::from_secs(stay)), forward, preload,
                cost: Duration::from_millis(cost), capacity,
            };
            let mut p = Vec::new();
            plan(&s, &mut p);
            let ids: std::collections::HashSet<_> = p.iter().map(|x| x.0).collect();
            prop_assert_eq!(ids.len(), p.len());
            prop_assert_eq!(p.iter().filter(|x| x.1 == Priority::Visible).count(), visible.len());
            for (page, _) in p {
                let length = if page.chapter.0 == 1 { pages } else { next.flatten().unwrap_or(2) };
                prop_assert!(page.index < length);
            }
        }
    }
}
