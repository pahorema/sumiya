//! Making pictures smaller by averaging the area each new pixel covers.
use crate::image::canvas;
use std::sync::Arc;
use sumiya_core::{Picture, Result};

/// The size that fits in a square of `side`, never larger than the original.
pub fn thumbnail_size((w, h): (u32, u32), side: u32) -> (u32, u32) {
    let long = w.max(h);
    if long <= side {
        return (w, h);
    }
    let shrink = |n: u32| {
        let exact = (u64::from(n) * u64::from(side) + u64::from(long) / 2) / u64::from(long);
        (exact as u32).max(1)
    };
    (shrink(w), shrink(h))
}

/// The part of each source position that falls into each target position, times
/// `target / source`, so the weights of one target add up to one.
struct Spans(Vec<(u32, Vec<f32>)>);
impl Spans {
    fn new(source: u32, target: u32) -> Self {
        let ratio = f64::from(source) / f64::from(target);
        Self(
            (0..target)
                .map(|i| {
                    let from = f64::from(i) * ratio;
                    let to = (f64::from(i + 1) * ratio).min(f64::from(source));
                    let first = from.floor() as u32;
                    let last = (to.ceil() as u32).clamp(first + 1, source.max(first + 1));
                    let weights = (first..last)
                        .map(|p| {
                            let covered = to.min(f64::from(p + 1)) - from.max(f64::from(p));
                            (covered.max(0.) / ratio) as f32
                        })
                        .collect();
                    (first, weights)
                })
                .collect(),
        )
    }
}

/// Takes the rows of a picture one at a time, so the full picture never has to exist.
///
/// Rows are summed first and columns after: adding whole rows together is what the
/// processor does best, and few columns are left to do once rows have become few.
pub(crate) struct Reducer {
    columns: Spans,
    rows: Spans,
    /// Position in `rows` and the next source row.
    target: usize,
    source: u32,
    /// Colours are weighted by alpha while they are summed.
    transparent: bool,
    line: Vec<f32>,
    sums: Vec<f32>,
    out: Arc<[u8]>,
    size: (u32, u32),
}
impl Reducer {
    pub fn new(from: (u32, u32), to: (u32, u32), transparent: bool) -> Self {
        let samples = from.0 as usize * 4;
        Self {
            columns: Spans::new(from.0, to.0),
            rows: Spans::new(from.1, to.1),
            target: 0,
            source: 0,
            transparent,
            line: vec![0.; if transparent { samples } else { 0 }],
            sums: vec![0.; samples],
            out: canvas(to.0, to.1),
            size: to,
        }
    }
    pub fn push(&mut self, row: &[u8]) {
        if self.transparent {
            for (line, p) in self
                .line
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(row.as_chunks::<4>().0)
            {
                let a = f32::from(p[3]);
                *line = [
                    a * f32::from(p[0]),
                    a * f32::from(p[1]),
                    a * f32::from(p[2]),
                    a,
                ];
            }
        }
        let at = self.source;
        self.source += 1;
        // A source row can lie across two target rows.
        while let Some((first, weights)) = self.rows.0.get(self.target) {
            let Some(w) = at
                .checked_sub(*first)
                .and_then(|i| weights.get(i as usize))
                .copied()
            else {
                break;
            };
            let done = at + 1 == first + weights.len() as u32;
            if self.transparent {
                for (sum, v) in self.sums.iter_mut().zip(&self.line) {
                    *sum += w * v;
                }
            } else {
                for (sum, v) in self.sums.iter_mut().zip(row) {
                    *sum += w * f32::from(*v);
                }
            }
            if !done {
                break;
            }
            self.flush();
        }
    }
    fn flush(&mut self) {
        let stride = self.size.0 as usize * 4;
        let from = self.target * stride;
        self.target += 1;
        let Some(out) = Arc::get_mut(&mut self.out) else {
            return;
        };
        let sums = self.sums.as_chunks::<4>().0;
        for (p, (first, weights)) in out[from..from + stride]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&self.columns.0)
        {
            let mut acc = [0.; 4];
            for (sum, w) in sums[*first as usize..].iter().zip(weights) {
                for c in 0..4 {
                    acc[c] += w * sum[c];
                }
            }
            let round = |v: f32| (v + 0.5) as u8;
            *p = if self.transparent {
                let a = acc[3].max(f32::MIN_POSITIVE);
                [
                    round(acc[0] / a),
                    round(acc[1] / a),
                    round(acc[2] / a),
                    round(acc[3]),
                ]
            } else {
                [round(acc[0]), round(acc[1]), round(acc[2]), 255]
            };
        }
        self.sums.fill(0.);
    }
    pub fn finish(self, opaque: bool, gray: bool) -> Result<Picture> {
        let opaque = opaque || Picture::all_opaque(&self.out);
        Picture::new(self.size.0, self.size.1, self.out, opaque, gray)
    }
}

/// A copy that fits in a square of `side`; the picture itself when it already does.
pub fn shrink(picture: &Picture, side: u32) -> Result<Picture> {
    shrink_to(picture, thumbnail_size(picture.size(), side.max(1)))
}

pub(super) fn shrink_to(picture: &Picture, to: (u32, u32)) -> Result<Picture> {
    if to == picture.size() {
        return Ok(picture.clone());
    }
    let mut reducer = Reducer::new(picture.size(), to, !picture.is_opaque());
    for y in 0..picture.height() {
        reducer.push(picture.row(y));
    }
    reducer.finish(picture.is_opaque(), picture.is_gray())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn sizes_fit_and_keep_the_shape(w in 1..30_000u32, h in 1..48_000u32, side in 1..3000u32) {
            let (x, y) = thumbnail_size((w, h), side);
            prop_assert!(x >= 1 && y >= 1 && x.max(y) <= side);
            prop_assert!(x <= w && y <= h);
        }
        #[test]
        fn weights_add_up_and_a_flat_colour_stays(
            w in 1..90u32, h in 1..90u32, side in 1..60u32, color: [u8; 4],
        ) {
            for (_, weights) in Spans::new(w, side.min(w)).0 {
                prop_assert!((weights.iter().sum::<f32>() - 1.).abs() < 1e-3);
            }
            let color = [color[0], color[1], color[2], color[3].max(8)];
            let flat = Picture::solid(w, h, color).unwrap();
            let small = shrink(&flat, side).unwrap();
            prop_assert_eq!(small.size(), thumbnail_size((w, h), side));
            for p in small.quads() {
                for c in 0..4 {
                    prop_assert!(p[c].abs_diff(color[c]) <= 1, "{:?} {:?}", p, color);
                }
            }
        }
    }

    #[test]
    fn halves_are_averages_and_clear_pixels_do_not_stain() {
        let p = Picture::inspect(4, 2, [0, 0, 0, 255, 100, 100, 100, 255].repeat(4)).unwrap();
        let s = shrink(&p, 2).unwrap();
        assert_eq!((s.size(), s.pixel(0, 0)), ((2, 1), [50, 50, 50, 255]));
        let p = Picture::inspect(2, 2, [255, 0, 0, 0, 0, 0, 200, 255].repeat(2)).unwrap();
        assert_eq!(shrink(&p, 1).unwrap().pixel(0, 0), [0, 0, 200, 128]);
    }
}
