//! Where every title of a shelf is: cells in rows, rows under headings. Pure, so that
//! keys, ranges and rubber bands can be tried without a window.
use std::{collections::HashSet, hash::Hash};
use sumiya_core::MangaId;

/// One heading and what is under it. The shelf without groups is a single one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub key: String,
    pub title: String,
    /// Titles under it, shown or folded away.
    pub count: usize,
    pub folded: bool,
    /// Its cells.
    pub from: usize,
    pub to: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Head(usize),
    /// These cells, side by side.
    Cells(usize, usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
    /// Up or down by this many rows.
    Rows(isize),
    Start,
    End,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub cols: usize,
    /// Which title is in each cell, as its place in the shelf. A title that belongs to
    /// two groups has two cells.
    pub cells: Vec<u32>,
    pub sections: Vec<Section>,
    pub lines: Vec<Line>,
}

impl Plan {
    /// `groups` holds the places of the titles, already in order. Without a title of its
    /// own (`headed` false) the only group has no heading.
    pub fn new(
        groups: Vec<(String, String, Vec<u32>)>,
        headed: bool,
        folded: &HashSet<String>,
        cols: usize,
    ) -> Self {
        let cols = cols.max(1);
        let mut plan = Self {
            cols,
            ..Self::default()
        };
        for (key, title, places) in groups {
            if places.is_empty() {
                continue;
            }
            let shut = headed && folded.contains(&key);
            let from = plan.cells.len();
            if headed {
                plan.lines.push(Line::Head(plan.sections.len()));
            }
            let count = places.len();
            if !shut {
                plan.cells.extend(places);
                let to = plan.cells.len();
                plan.lines.extend(
                    (from..to)
                        .step_by(cols)
                        .map(|a| Line::Cells(a, (a + cols).min(to))),
                );
            }
            plan.sections.push(Section {
                key,
                title,
                count,
                folded: shut,
                from,
                to: plan.cells.len(),
            });
        }
        plan
    }
    /// Cells on show; none when every group is folded.
    pub fn count(&self) -> usize {
        self.cells.len()
    }
    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }
    /// The row a cell is in.
    pub fn line_of(&self, cell: usize) -> Option<usize> {
        let at = self.lines.partition_point(|line| match line {
            Line::Head(section) => self.sections[*section].from <= cell,
            Line::Cells(from, _) => *from <= cell,
        });
        // A folded section starts where the next one does.
        self.lines[..at]
            .iter()
            .rposition(|line| matches!(line, Line::Cells(from, to) if (*from..*to).contains(&cell)))
    }
    /// A cell to keep in view when the number of columns changes. Prefer the
    /// keyboard cursor if it is still on screen, otherwise the first complete row.
    /// A tall cover can leave no complete row at all.
    pub(super) fn anchor(
        &self,
        visible: std::ops::Range<usize>,
        whole: std::ops::Range<usize>,
        cursor: Option<usize>,
    ) -> Option<usize> {
        if let Some(cell) = cursor
            && self
                .line_of(cell)
                .is_some_and(|line| visible.contains(&line))
        {
            return Some(cell);
        }
        whole.chain(visible).find_map(|i| match self.lines.get(i)? {
            Line::Cells(from, _) => Some(*from),
            Line::Head(_) => None,
        })
    }
    /// Rows that stick to the top while their titles pass under them.
    pub fn heads(&self) -> Vec<usize> {
        let head = |(i, line): (usize, &Line)| matches!(line, Line::Head(_)).then_some(i);
        self.lines.iter().enumerate().filter_map(head).collect()
    }
    /// Where a key leads from a cell.
    pub fn step(&self, cell: usize, step: Step) -> usize {
        let last = self.count().saturating_sub(1);
        let cell = cell.min(last);
        match step {
            Step::Left => cell.saturating_sub(1),
            Step::Right => (cell + 1).min(last),
            Step::Start => 0,
            Step::End => last,
            Step::Up => self.climb(cell, -1),
            Step::Down => self.climb(cell, 1),
            Step::Rows(n) => self.climb(cell, n),
        }
    }
    /// The same column some rows away, or the nearest there is.
    fn climb(&self, cell: usize, rows: isize) -> usize {
        let Some(mut line) = self.line_of(cell) else {
            return cell;
        };
        let Line::Cells(from, _) = self.lines[line] else {
            return cell;
        };
        let column = cell - from;
        let mut best = cell;
        let mut left = rows.unsigned_abs();
        while left > 0 {
            let next = if rows < 0 {
                line.checked_sub(1)
            } else {
                Some(line + 1).filter(|n| *n < self.lines.len())
            };
            let Some(next) = next else { break };
            line = next;
            if let Line::Cells(from, to) = self.lines[line] {
                best = (from + column).min(to - 1);
                left -= 1;
            }
        }
        best
    }
    /// The cells a rectangle touches, in points from the first one. Cells are as wide as
    /// `(cell, gap)` say. The gap below each row need not be the gap between columns.
    pub fn within(
        &self,
        (x0, y0, x1, y1): (f32, f32, f32, f32),
        (cell, gap): (f32, f32),
        (line, row_gap, head): (f32, f32, f32),
    ) -> Vec<usize> {
        let mut out = Vec::new();
        let mut y = 0.;
        for l in &self.lines {
            let tall = if matches!(l, Line::Head(_)) {
                head
            } else {
                line
            };
            if y > y1 {
                break;
            }
            if let Line::Cells(from, to) = l
                && y + tall - row_gap >= y0
            {
                let left = |i: usize| (i - from) as f32 * (cell + gap);
                out.extend((*from..*to).filter(|i| left(*i) <= x1 && left(*i) + cell >= x0));
            }
            y += tall;
        }
        out
    }
}

/// Which titles, or chapters, are chosen, whatever happens to their places meanwhile.
#[derive(Clone, Debug, PartialEq)]
pub struct Selection<T: Eq + Hash = MangaId> {
    ids: HashSet<T>,
    /// Where a range starts.
    anchor: Option<T>,
    /// Ticks are shown and a press chooses instead of opening, even with nothing chosen.
    pub mode: bool,
}
impl<T: Eq + Hash> Default for Selection<T> {
    fn default() -> Self {
        Self {
            ids: HashSet::new(),
            anchor: None,
            mode: false,
        }
    }
}
impl<T: Copy + Eq + Hash> Selection<T> {
    pub fn is_active(&self) -> bool {
        self.mode || !self.ids.is_empty()
    }
    pub fn len(&self) -> usize {
        self.ids.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
    pub fn has(&self, id: T) -> bool {
        self.ids.contains(&id)
    }
    /// In the order of the shelf.
    pub fn list(&self, order: impl IntoIterator<Item = T>) -> Vec<T> {
        let mut seen = HashSet::new();
        order
            .into_iter()
            .filter(|id| self.ids.contains(id) && seen.insert(*id))
            .collect()
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn toggle(&mut self, id: T) {
        if !self.ids.remove(&id) {
            self.ids.insert(id);
        }
        self.anchor = Some(id);
    }
    /// Everything between the last title touched and this one. `add` keeps the rest.
    pub fn extend(&mut self, order: &[T], to: usize, add: bool) {
        let Some(&id) = order.get(to) else { return };
        let from = self.anchor.and_then(|a| {
            // A title may be in several places: the nearest counts.
            order
                .iter()
                .enumerate()
                .filter(|(_, m)| **m == a)
                .map(|(i, _)| i)
                .min_by_key(|i| i.abs_diff(to))
        });
        let from = from.unwrap_or_else(|| {
            // The previous anchor may be inside a group that was folded.
            self.anchor = Some(id);
            to
        });
        if !add {
            self.ids.clear();
        }
        self.ids.extend(&order[from.min(to)..=from.max(to)]);
    }
    /// Recompute a live rubber band against the selection at pointer down.
    pub(super) fn band(&mut self, ids: impl IntoIterator<Item = T>, keep: Option<&Self>) {
        self.ids.clear();
        self.anchor = None;
        if let Some(before) = keep {
            self.ids.extend(&before.ids);
        }
        self.ids.extend(ids);
    }
    /// Narrowing the shelf must not leave an invisible selection that comes back
    /// when the search is cleared. Folded groups still belong to the result.
    pub(super) fn restrict(&mut self, results: impl Iterator<Item = T>) {
        if self.ids.is_empty() && self.anchor.is_none() {
            return;
        }
        let mut anchor = None;
        self.ids = results
            .filter(|id| {
                if self.anchor.as_ref() == Some(id) {
                    anchor = Some(*id);
                }
                self.ids.contains(id)
            })
            .collect();
        self.anchor = anchor;
    }
    pub fn all(&mut self, ids: impl IntoIterator<Item = T>) {
        self.ids.extend(ids);
    }
    /// Titles that are gone cannot stay chosen.
    pub fn retain(&mut self, exists: impl Fn(T) -> bool) {
        self.ids.retain(|id| exists(*id));
        self.anchor = self.anchor.filter(|id| exists(*id));
    }
}

/// Letters typed one after the other look for a title that starts with them.
#[derive(Clone, Debug, Default)]
pub struct TypeAhead {
    typed: String,
    at: Option<std::time::Instant>,
}
impl TypeAhead {
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(900);
    /// `names` are folded. Typing one letter again and again goes from one title that
    /// starts with it to the next.
    pub fn press<'a>(
        &mut self,
        letter: &str,
        now: std::time::Instant,
        from: Option<usize>,
        names: impl Fn(usize) -> &'a str,
        count: usize,
    ) -> Option<usize> {
        if self.at.is_none_or(|t| now.duration_since(t) > Self::PAUSE) {
            self.typed.clear();
        }
        self.at = Some(now);
        self.typed.push_str(letter);
        let again =
            self.typed.chars().count() > 1 && self.typed.chars().all(|c| self.typed.starts_with(c));
        let first = self.typed.chars().next()?.to_string();
        let search = |text: &str, start: usize| {
            (0..count)
                .map(|n| (start + n) % count)
                .find(|i| names(*i).starts_with(text))
        };
        let here = from.unwrap_or(0).min(count.saturating_sub(1));
        // A longer word may still fit the title already reached.
        let start = here + usize::from(from.is_some() && self.typed.chars().count() == 1);
        search(&self.typed, start).or_else(|| {
            if again {
                search(&first, here + 1)
            } else {
                None
            }
        })
    }
    pub fn is_typing(&self, now: std::time::Instant) -> bool {
        !self.typed.is_empty()
            && self
                .at
                .is_some_and(|t| now.duration_since(t) <= Self::PAUSE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::time::{Duration, Instant};

    fn plan(sizes: &[usize], folded: &[usize], cols: usize) -> Plan {
        let mut next = 0;
        let groups = sizes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                next += n;
                (
                    format!("g{i}"),
                    String::new(),
                    ((next - n) as u32..next as u32).collect(),
                )
            })
            .collect();
        let folded = folded.iter().map(|i| format!("g{i}")).collect();
        Plan::new(groups, true, &folded, cols)
    }

    #[test]
    fn arrows_keep_their_column() {
        // 0 1 2 / 3 4 | 5 6 7 / 8 | 9
        let p = plan(&[5, 4, 1], &[], 3);
        assert_eq!(p.lines.len(), 3 + 2 + 2 + 1);
        assert_eq!(p.step(2, Step::Down), 4);
        assert_eq!(p.step(1, Step::Down), 4);
        assert_eq!(p.step(4, Step::Down), 6);
        assert_eq!(p.step(7, Step::Down), 8);
        assert_eq!(p.step(8, Step::Down), 9);
        assert_eq!(p.step(9, Step::Down), 9);
        assert_eq!(p.step(6, Step::Up), 4);
        assert_eq!(p.step(1, Step::Up), 1);
        assert_eq!(p.step(4, Step::Right), 5);
        assert_eq!(p.step(1, Step::Rows(3)), 8);
        assert_eq!(p.step(9, Step::Rows(-99)), 0);
        assert_eq!((p.step(4, Step::Start), p.step(4, Step::End)), (0, 9));
    }
    #[test]
    fn folded_groups_are_passed_over() {
        let p = plan(&[4, 7, 2], &[1], 3);
        assert_eq!(p.count(), 6);
        assert_eq!(p.heads(), [0, 3, 4]);
        assert_eq!(p.sections[1].count, 7);
        assert_eq!(p.step(3, Step::Down), 4);
        assert_eq!(p.line_of(4), Some(5));
        let shut = plan(&[2, 2], &[0, 1], 3);
        assert_eq!(
            (shut.count(), shut.line_of(0), shut.step(0, Step::Down)),
            (0, None, 0)
        );
        assert!(!shut.is_empty());
    }
    proptest! {
        #[test]
        fn every_cell_is_in_one_row(
            sizes in proptest::collection::vec(0usize..30, 0..6), folded in proptest::collection::vec(0usize..6, 0..3), cols in 1usize..9
        ) {
            let p = plan(&sizes, &folded, cols);
            let mut seen = 0;
            for (i, line) in p.lines.iter().enumerate() {
                if let Line::Cells(from, to) = *line {
                    prop_assert_eq!(from, seen);
                    prop_assert!(to > from && to - from <= cols);
                    for cell in from..to {
                        prop_assert_eq!(p.line_of(cell), Some(i));
                        for step in [Step::Left, Step::Right, Step::Up, Step::Down, Step::Rows(4), Step::Start, Step::End] {
                            prop_assert!(p.step(cell, step) < p.count());
                        }
                    }
                    seen = to;
                }
            }
            prop_assert_eq!(seen, p.count());
        }
    }

    #[test]
    fn reflow_keeps_the_visible_title_not_the_row_number() {
        let wide = plan(&[12, 4, 8], &[1], 4);
        let narrow = plan(&[12, 4, 8], &[1], 2);
        // Rows 2 and 3 contain cells 4..8 and 8..12. The next two rows are headings.
        let cell = wide.anchor(2..6, 3..5, Some(0)).unwrap();
        assert_eq!(cell, 8);
        assert_eq!(narrow.line_of(cell), Some(5));
        assert_eq!(wide.anchor(2..6, 3..5, Some(6)), Some(6));
        assert_eq!(wide.anchor(2..3, 0..0, None), Some(4));
        assert_eq!(wide.anchor(4..6, 4..6, None), None);
    }
    #[test]
    fn a_rubber_band_takes_what_it_touches() {
        // Headings of 40, rows of 100, cells of 50 with 10 between them.
        let p = plan(&[4, 2], &[], 3);
        let within = |rect| p.within(rect, (50., 10.), (100., 12., 40.));
        assert!(within((0., 129., 200., 139.)).is_empty());
        assert_eq!(within((0., 45., 20., 60.)), [0]);
        assert_eq!(within((55., 45., 200., 160.)), [1, 2]);
        assert_eq!(within((0., 45., 200., 160.)), [0, 1, 2, 3]);
        assert_eq!(within((0., 0., 500., 500.)), [0, 1, 2, 3, 4, 5]);
        assert!(within((51., 45., 59., 60.)).is_empty());
        assert!(within((0., 0., 500., 30.)).is_empty());
    }

    fn ids(list: &[i64]) -> Vec<MangaId> {
        list.iter().copied().map(MangaId).collect()
    }
    #[test]
    fn ranges_start_at_the_last_title_touched() {
        let order = ids(&[10, 11, 12, 13, 14, 11]);
        let mut s = Selection::<MangaId>::default();
        s.extend(&order, 1, false);
        assert_eq!(s.list(order.clone()), ids(&[11]));
        s.extend(&order, 3, false);
        assert_eq!(s.list(order.clone()), ids(&[11, 12, 13]));
        s.extend(&order, 0, false);
        assert_eq!(s.list(order.clone()), ids(&[10, 11]));
        s.toggle(MangaId(14));
        s.extend(&order, 3, true);
        assert_eq!(s.list(order.clone()), ids(&[10, 11, 13, 14]));
        s.toggle(MangaId(10));
        assert!(!s.has(MangaId(10)));
        s.retain(|id| id != MangaId(10) && id != MangaId(14));
        s.extend(&order, 2, false);
        assert_eq!(s.list(order), ids(&[12]));
    }
    #[test]
    fn narrowing_selection_drops_hidden_titles_and_their_range_anchor() {
        let order = ids(&[10, 11, 12, 13]);
        let mut s = Selection::default();
        s.toggle(order[1]);
        s.toggle(order[3]);
        s.restrict(order[..3].iter().copied());
        assert_eq!(s.list(order.iter().copied()), ids(&[11]));
        s.extend(&order, 0, false);
        assert_eq!(s.list(order), ids(&[10]));
    }
    #[test]
    fn a_folded_anchor_starts_a_new_range_and_a_band_replaces_it() {
        let mut s = Selection::default();
        s.toggle(4);
        s.extend(&[1, 2, 3], 0, false);
        s.extend(&[1, 2, 3], 1, false);
        assert_eq!(s.list([1, 2, 3, 4]), [1, 2]);
        let before = s.clone();
        s.band([3, 4], Some(&before));
        s.band([4], Some(&before));
        assert_eq!(s.list([1, 2, 3, 4]), [1, 2, 4]);
        s.extend(&[1, 2, 3, 4], 3, false);
        assert_eq!(s.list([1, 2, 3, 4]), [4]);
    }
    #[test]
    fn typing_finds_titles() {
        let names = ["akira", "banana fish", "berserk", "bleach", "city"];
        let now = Instant::now();
        let mut t = TypeAhead::default();
        let mut press = |letter: &str, after: u64, from: Option<usize>| {
            t.press(
                letter,
                now + Duration::from_millis(after),
                from,
                |i| names[i],
                names.len(),
            )
        };
        assert_eq!(press("b", 0, None), Some(1));
        assert_eq!(press("e", 100, Some(1)), Some(2));
        assert_eq!(press("b", 2000, Some(2)), Some(3));
        assert_eq!(press("b", 2100, Some(3)), Some(1));
        assert_eq!(press("z", 5000, Some(1)), None);
        assert_eq!(press("a", 9000, Some(4)), Some(0));
    }
}
