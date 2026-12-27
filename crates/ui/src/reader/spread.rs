//! One screenful of a book read page by page: which pages are on it and where, in pixels.
use super::camera::Xy;
use sumiya_core::{ChapterId, Fit, PageId};
use sumiya_reader::layout::{Half, Size, Unit, fit, fit_pair};

/// A page on a sheet. All numbers are whole pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub page: PageId,
    /// Where what is shown of it begins.
    pub x: f64,
    pub y: f64,
    /// The size of the whole page.
    pub w: f64,
    pub h: f64,
    /// Only these columns are shown: where they start, and how many.
    pub columns: Option<(f64, f64)>,
}
impl Placed {
    /// The width that is shown.
    pub fn shown(&self) -> f64 {
        self.columns.map_or(self.w, |c| c.1)
    }
    /// The size to ask the page for.
    pub fn target(&self) -> (u32, u32) {
        (self.w as u32, self.h as u32)
    }
    /// Whether a point on the sheet falls on the visible part of the page.
    pub fn contains(&self, p: Xy) -> bool {
        (self.x..self.x + self.shown()).contains(&p[0]) && (self.y..self.y + self.h).contains(&p[1])
    }
    /// A point of the sheet in fractions of the whole page.
    pub fn fraction(&self, p: Xy) -> Xy {
        let from = self.columns.map_or(0., |c| c.0);
        [
            (p[0] - self.x + from) / self.w.max(1.),
            (p[1] - self.y) / self.h.max(1.),
        ]
    }
}

/// Pages laid out together, and the size of the whole.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spread {
    pub size: Xy,
    pub pages: Vec<Placed>,
}

/// How a unit is to be shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub view: Xy,
    pub fit: Fit,
    pub zoom: f64,
    pub rtl: bool,
    /// Pixels between two facing pages.
    pub gap: f64,
}

/// The shape given to a page nobody has seen yet.
pub const USUAL: Size = (1000, 1500);

pub fn compose(
    chapter: ChapterId,
    unit: Unit,
    size: impl Fn(u32) -> Option<Size>,
    f: Frame,
) -> Spread {
    let size = |page| size(page).unwrap_or(USUAL);
    let whole = |v: f32| f64::from(v).round().max(1.);
    let (vw, vh) = (f.view[0] as f32, f.view[1] as f32);
    let zoom = f.zoom as f32;
    match unit {
        Unit::Page(page) => {
            let (w, h) = fit(size(page), (vw, vh), f.fit, zoom);
            let (w, h) = (whole(w), whole(h));
            Spread {
                size: [w, h],
                pages: vec![Placed {
                    page: PageId::new(chapter, page),
                    x: 0.,
                    y: 0.,
                    w,
                    h,
                    columns: None,
                }],
            }
        }
        Unit::Half(page, half) => {
            let (w, h) = size(page);
            // Laid out as a page of its own, then put back where it is in the whole one.
            let (sw, sh) = fit((w.div_ceil(2), h), (vw, vh), f.fit, zoom);
            let (full, sh) = (whole(sw * w as f32 / w.div_ceil(2) as f32), whole(sh));
            let (from, count) = half.columns(full as u32, f.rtl);
            let columns = (f64::from(from), f64::from(count));
            Spread {
                size: [columns.1, sh],
                pages: vec![Placed {
                    page: PageId::new(chapter, page),
                    x: 0.,
                    y: 0.,
                    w: full,
                    h: sh,
                    columns: Some(columns),
                }],
            }
        }
        Unit::Pair(a, b) => {
            let gap = f.gap.round();
            let pair = fit_pair(
                size(a),
                size(b),
                ((f.view[0] - gap) as f32, vh),
                f.fit,
                zoom,
            );
            let h = whole(pair.height);
            let (wa, wb) = (whole(pair.first), whole(pair.second));
            // The first page read is on the right in books read from the right.
            let (xa, xb) = if f.rtl {
                (wb + gap, 0.)
            } else {
                (0., wa + gap)
            };
            let placed = |page, x, w| Placed {
                page: PageId::new(chapter, page),
                x,
                y: 0.,
                w,
                h,
                columns: None,
            };
            Spread {
                size: [wa + gap + wb, h],
                pages: vec![placed(a, xa, wa), placed(b, xb, wb)],
            }
        }
    }
}

/// Where in a page the reader is, 0 to 1, to be saved: the first pixel row on screen, and
/// for the second half of a page half a page more.
pub fn offset(unit: Unit, scrolled: f64) -> f32 {
    let scrolled = scrolled.clamp(0., 1.) as f32;
    match unit {
        Unit::Half(_, Half::First) => scrolled * 0.499,
        Unit::Half(_, Half::Second) => 0.5 + scrolled * 0.499,
        _ => scrolled,
    }
}
/// The way back: whether it is the second half, and how far down.
pub fn restore(unit: Unit, offset: f32) -> (bool, f64) {
    let offset = f64::from(offset.clamp(0., 1.));
    match unit {
        Unit::Half(..) => (offset >= 0.5, (offset % 0.5) / 0.499),
        _ => (false, offset),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const C: ChapterId = ChapterId(1);
    fn frame(fit: Fit, rtl: bool) -> Frame {
        Frame {
            view: [1920., 988.],
            fit,
            zoom: 1.,
            rtl,
            gap: 0.,
        }
    }

    #[test]
    fn a_pair_faces_the_right_way() {
        let size = |_| Some((800, 1200));
        let ltr = compose(C, Unit::Pair(3, 4), size, frame(Fit::Page, false));
        assert_eq!(ltr.size, [1318., 988.]);
        assert_eq!((ltr.pages[0].x, ltr.pages[1].x), (0., 659.));
        let rtl = compose(
            C,
            Unit::Pair(3, 4),
            size,
            Frame {
                gap: 12.,
                ..frame(Fit::Page, true)
            },
        );
        assert_eq!((rtl.pages[0].x, rtl.pages[1].x), (671., 0.));
        assert_eq!(rtl.size[0], 1330.);
    }
    #[test]
    fn halves_together_are_the_page() {
        let size = |_| Some((1601, 1200));
        for rtl in [false, true] {
            let [a, b] = [Half::First, Half::Second]
                .map(|h| compose(C, Unit::Half(0, h), size, frame(Fit::Page, rtl)).pages[0]);
            assert_eq!((a.w, a.h), (b.w, b.h));
            let (ca, cb) = (a.columns.unwrap(), b.columns.unwrap());
            assert_eq!(ca.1 + cb.1, a.w);
            assert_eq!(ca.0 == 0., !rtl);
            // A point keeps its place in the whole page.
            assert!((b.fraction([0., 0.])[0] - cb.0 / b.w).abs() < 1e-9);
        }
    }
    #[test]
    fn places_survive_saving() {
        for unit in [
            Unit::Page(3),
            Unit::Half(3, Half::First),
            Unit::Half(3, Half::Second),
            Unit::Pair(3, 4),
        ] {
            for at in [0., 0.25, 0.7, 1.] {
                let (second, back) = restore(unit, offset(unit, at));
                assert_eq!(second, matches!(unit, Unit::Half(_, Half::Second)));
                assert!((back - at).abs() < 1e-3, "{unit:?} {at} {back}");
            }
        }
    }
    proptest! {
        #[test]
        fn whole_pages_stay_inside(
            w in 1..9000u32, h in 1..9000u32, w2 in 1..9000u32, vw in 200..4000u32, vh in 200..2200u32, gap in 0..64u32,
        ) {
            let f = Frame { view: [f64::from(vw), f64::from(vh)], gap: f64::from(gap), ..frame(Fit::Page, true) };
            for unit in [Unit::Page(0), Unit::Pair(0, 1), Unit::Half(0, Half::Second)] {
                let s = compose(C, unit, |p| Some(if p == 0 { (w, h) } else { (w2, h) }), f);
                prop_assert!(s.size[0] <= f.view[0] + 2. && s.size[1] <= f.view[1] + 1., "{s:?}");
                for p in &s.pages {
                    for v in [p.x, p.y, p.w, p.h] { prop_assert_eq!(v.fract(), 0.); }
                    prop_assert!(p.x + p.shown() <= s.size[0] && p.h >= 1.);
                }
            }
        }
    }
}
