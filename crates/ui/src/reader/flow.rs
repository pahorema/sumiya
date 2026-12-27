//! Chapters joined into one strip without an end.
//!
//! Only a few chapters are here at a time; others join at the ends as the reader gets
//! near them, and far ones leave. A [`Mark`] names a place by what is there, so it means
//! the same before and after any of that.
use sumiya_core::{ChapterId, PageId};
use sumiya_reader::layout::{Anchor, Cell, Size, StripLayout};

/// Something in the strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Page(PageId),
    /// Between two chapters.
    Break {
        before: ChapterId,
        after: ChapterId,
    },
    /// After the last page there is.
    End(ChapterId),
}
/// A place that survives a new layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub part: Part,
    /// From 0 to 1.
    pub fraction: f32,
}
/// A part in sight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    pub part: Part,
    pub top: f64,
    pub height: f64,
}

/// One chapter of the strip.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub chapter: ChapterId,
    pub sizes: Vec<Option<Size>>,
}
/// In pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measures {
    pub width: f64,
    pub gap: f64,
    /// Height of what stands between two chapters.
    pub between: f64,
    /// Height of the card at the end; zero for none.
    pub end: f64,
}

#[derive(Clone, Debug)]
pub struct Flow {
    sections: Vec<Section>,
    measures: Measures,
    parts: Vec<Part>,
    /// The cell each section starts at.
    starts: Vec<u32>,
    strip: StripLayout,
}

impl Flow {
    pub fn new(sections: Vec<Section>, measures: Measures) -> Self {
        let mut flow = Self {
            sections,
            measures,
            parts: Vec::new(),
            starts: Vec::new(),
            strip: StripLayout::new(Vec::new(), 1., 0.),
        };
        flow.arrange();
        flow
    }
    fn arrange(&mut self) {
        let m = self.measures;
        let mut cells = Vec::new();
        self.parts.clear();
        self.starts.clear();
        for (i, section) in self.sections.iter().enumerate() {
            if i > 0 {
                self.parts.push(Part::Break {
                    before: self.sections[i - 1].chapter,
                    after: section.chapter,
                });
                cells.push(Cell::Fixed(m.between as f32));
            }
            self.starts.push(cells.len() as u32);
            for (page, size) in (0..).zip(&section.sizes) {
                self.parts
                    .push(Part::Page(PageId::new(section.chapter, page)));
                cells.push(Cell::Page(*size));
            }
        }
        if let Some(last) = self.sections.last()
            && m.end > 0.
        {
            self.parts.push(Part::End(last.chapter));
            cells.push(Cell::Fixed(m.end as f32));
        }
        self.strip = StripLayout::new(cells, m.width.round() as f32, m.gap.round() as f32);
    }

    pub fn measures(&self) -> Measures {
        self.measures
    }
    pub fn height(&self) -> f64 {
        self.strip.total()
    }
    pub fn has(&self, chapter: ChapterId) -> bool {
        self.sections.iter().any(|s| s.chapter == chapter)
    }

    /// The next chapter on a forward scroll, including one crossed in a single frame.
    pub fn next_towards(&self, from: ChapterId, to: ChapterId) -> Option<ChapterId> {
        let i = self.sections.iter().position(|s| s.chapter == from)?;
        let ahead = &self.sections[i + 1..];
        ahead
            .iter()
            .any(|s| s.chapter == to)
            .then(|| ahead[0].chapter)
    }

    /// Other chapters or other measures. Take a [`Mark`] first to find the place again.
    pub fn rebuild(&mut self, sections: Vec<Section>, measures: Measures) -> bool {
        if self.sections == sections && self.measures == measures {
            return false;
        }
        self.sections = sections;
        self.measures = measures;
        self.arrange();
        true
    }
    /// Apply a batch of new sizes, ignoring chapters that have since left the strip.
    pub fn learn(&mut self, sizes: &[(PageId, Size)]) -> bool {
        self.strip
            .set_sizes(sizes.iter().filter_map(|&(page, size)| {
                let i = self
                    .sections
                    .iter()
                    .position(|s| s.chapter == page.chapter)?;
                *self.sections[i].sizes.get_mut(page.index as usize)? = Some(size);
                Some((self.starts[i] + page.index, size))
            }))
    }

    fn cell(&self, part: Part) -> Option<u32> {
        match part {
            Part::Page(page) => {
                let i = self
                    .sections
                    .iter()
                    .position(|s| s.chapter == page.chapter)?;
                let last = (self.sections[i].sizes.len() as u32).checked_sub(1)?;
                Some(self.starts[i] + page.index.min(last))
            }
            // The end of a chapter turns into a break when the next one arrives, and back.
            Part::End(chapter)
            | Part::Break {
                before: chapter, ..
            } => {
                let i = self.sections.iter().position(|s| s.chapter == chapter)?;
                let next = self.starts[i] + self.sections[i].sizes.len() as u32;
                Some(next.min((self.parts.len() as u32).checked_sub(1)?))
            }
        }
    }
    pub fn mark_at(&self, y: f64) -> Option<Mark> {
        let anchor = self.strip.anchor_at(y);
        Some(Mark {
            part: *self.parts.get(anchor.cell as usize)?,
            fraction: anchor.fraction,
        })
    }
    pub fn offset_of(&self, mark: Mark) -> Option<f64> {
        let cell = self.cell(mark.part)?;
        Some(self.strip.offset_of(Anchor {
            cell,
            fraction: mark.fraction,
        }))
    }
    pub fn top_of(&self, page: PageId) -> Option<f64> {
        self.offset_of(Mark {
            part: Part::Page(page),
            fraction: 0.,
        })
    }
    /// The page at a height, or the nearest one when there is none, and how far into it.
    pub fn page_at(&self, y: f64) -> Option<(PageId, f32)> {
        let mark = self.mark_at(y)?;
        match mark.part {
            Part::Page(page) => Some((page, mark.fraction)),
            Part::End(chapter)
            | Part::Break {
                before: chapter, ..
            } => {
                let section = self.sections.iter().find(|s| s.chapter == chapter)?;
                let last = (section.sizes.len() as u32).checked_sub(1)?;
                Some((PageId::new(chapter, last), 1.))
            }
        }
    }
    /// Where a chapter begins and where its last page ends.
    pub fn span(&self, chapter: ChapterId) -> Option<(f64, f64)> {
        let i = self.sections.iter().position(|s| s.chapter == chapter)?;
        let first = self.starts[i];
        let last = (first + self.sections[i].sizes.len() as u32).checked_sub(1)?;
        Some((
            self.strip.top(first),
            self.strip.top(last) + f64::from(self.strip.height(last)),
        ))
    }
    /// What shows at least one pixel between two heights.
    pub fn seen(&self, from: f64, to: f64) -> impl ExactSizeIterator<Item = Seen> + '_ {
        self.strip
            .visible(from, (to - from) as f32)
            .map(|cell| Seen {
                part: self.parts[cell as usize],
                top: self.strip.top(cell),
                height: f64::from(self.strip.height(cell)),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const M: Measures = Measures {
        width: 800.,
        gap: 0.,
        between: 100.,
        end: 0.,
    };
    fn section(chapter: i64, sizes: &[Option<Size>]) -> Section {
        Section {
            chapter: ChapterId(chapter),
            sizes: sizes.to_vec(),
        }
    }
    fn page(chapter: i64, index: u32) -> PageId {
        PageId::new(ChapterId(chapter), index)
    }

    #[test]
    fn chapters_join_without_moving_what_is_seen() {
        let tall = Some((800, 2000));
        let mut flow = Flow::new(vec![section(2, &[tall, tall])], Measures { end: 300., ..M });
        assert_eq!(flow.height(), 4300.);
        let mark = flow.mark_at(2500.).unwrap();
        assert_eq!(
            mark,
            Mark {
                part: Part::Page(page(2, 1)),
                fraction: 0.25
            }
        );
        // One arrives above, one below.
        flow.rebuild(
            vec![
                section(1, &[tall]),
                section(2, &[tall, tall]),
                section(3, &[tall]),
            ],
            M,
        );
        assert_eq!(flow.offset_of(mark), Some(2000. + 100. + 2500.));
        assert_eq!(flow.span(ChapterId(2)), Some((2100., 6100.)));
        let seen: Vec<_> = flow.seen(6050., 6300.).map(|s| s.part).collect();
        assert_eq!(
            seen,
            [
                Part::Page(page(2, 1)),
                Part::Break {
                    before: ChapterId(2),
                    after: ChapterId(3)
                },
                Part::Page(page(3, 0)),
            ]
        );
        assert_eq!(flow.page_at(6150.), Some((page(2, 1), 1.)));
        // Reading the end card while the next chapter arrives.
        let end = Mark {
            part: Part::End(ChapterId(2)),
            fraction: 0.5,
        };
        assert_eq!(flow.offset_of(end), Some(6150.));
    }
    #[test]
    fn sizes_learned_above_are_made_up_for() {
        let mut flow = Flow::new(vec![section(1, &[None, None, Some((800, 1200)), None])], M);
        let mark = flow
            .mark_at(flow.top_of(page(1, 2)).unwrap() + 600.)
            .unwrap();
        assert!(flow.learn(&[(page(1, 0), (800, 12_000))]));
        assert!(!flow.learn(&[(page(1, 0), (800, 12_000)), (page(9, 0), (1, 1))]));
        let top = flow.top_of(page(1, 2)).unwrap();
        assert_eq!(flow.offset_of(mark), Some(top + 600.));
        assert!(top > 12_000.);
    }
    #[test]
    fn nothing_and_empty_chapters() {
        let flow = Flow::new(Vec::new(), M);
        assert!(flow.mark_at(5.).is_none() && flow.seen(0., 100.).next().is_none());
        let flow = Flow::new(vec![section(1, &[])], Measures { end: 50., ..M });
        assert_eq!(flow.page_at(10.), None);
        assert_eq!(flow.top_of(page(1, 0)), None);
    }
    proptest! {
        #[test]
        fn a_place_is_found_again(
            pages in proptest::collection::vec(proptest::collection::vec(
                proptest::option::of((200..2000u32, 200..20_000u32)), 1..12), 1..5),
            at in 0.0..1.0f64, keep in 0..5usize, gap in 0..40u32,
            learned in proptest::collection::vec((0..5i64, 0..12u32, 200..2000u32, 200..20_000u32), 0..10),
        ) {
            let all: Vec<Section> = (0..).zip(&pages).map(|(i, s)| section(i, s)).collect();
            let m = Measures { gap: f64::from(gap), ..M };
            let keep = keep.min(all.len() - 1);
            let mut flow = Flow::new(vec![all[keep].clone()], m);
            let mark = flow.mark_at(flow.height() * at).unwrap();
            let into = |flow: &Flow| flow.offset_of(mark).unwrap() - flow.span(ChapterId(keep as i64)).unwrap().0;
            let before = into(&flow);
            flow.rebuild(all, m);
            // Pages nobody has seen are guessed from the others, so only a chapter whose
            // sizes are all known stays exactly the same.
            if pages[keep].iter().all(Option::is_some) {
                prop_assert!((into(&flow) - before).abs() < 0.51);
            }
            for (chapter, index, w, h) in learned {
                flow.learn(&[(page(chapter, index), (w, h))]);
                let y = flow.offset_of(mark).unwrap();
                let mut seen = flow.seen(y - 0.5, y + 0.5);
                prop_assert!(seen.len() == 0 || seen.any(|s| s.part == mark.part) || mark.fraction == 1. || mark.fraction == 0.);
            }
            // Parts follow one another on whole pixels.
            let seen: Vec<_> = flow.seen(0., flow.height()).collect();
            for pair in seen.windows(2) {
                prop_assert_eq!(pair[1].top, pair[0].top + pair[0].height + f64::from(gap));
                prop_assert_eq!(pair[1].top.fract(), 0.);
            }
        }
    }
}
