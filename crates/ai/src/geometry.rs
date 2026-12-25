//! Rectangles on a page, in pixels of the original picture.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn from_corners(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self {
            x: x0,
            y: y0,
            w: (x1 - x0).max(0.),
            h: (y1 - y0).max(0.),
        }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn area(&self) -> f32 {
        self.w * self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }
    pub fn shared(&self, other: &Self) -> f32 {
        let w = self.right().min(other.right()) - self.x.max(other.x);
        let h = self.bottom().min(other.bottom()) - self.y.max(other.y);
        w.max(0.) * h.max(0.)
    }
    /// How much of this lies inside the other, from 0 to 1.
    pub fn inside(&self, other: &Self) -> f32 {
        if self.area() > 0. {
            self.shared(other) / self.area()
        } else {
            0.
        }
    }
    /// Overlap as a part of both together.
    pub fn likeness(&self, other: &Self) -> f32 {
        let shared = self.shared(other);
        let whole = self.area() + other.area() - shared;
        if whole > 0. { shared / whole } else { 0. }
    }
    pub fn joined(&self, other: &Self) -> Self {
        Self::from_corners(
            self.x.min(other.x),
            self.y.min(other.y),
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        )
    }
    pub fn around(list: impl IntoIterator<Item = Self>) -> Option<Self> {
        list.into_iter().reduce(|a, b| a.joined(&b))
    }
    pub fn grown(&self, by: f32) -> Self {
        Self::from_corners(
            self.x - by,
            self.y - by,
            self.right() + by,
            self.bottom() + by,
        )
    }
    pub fn clipped(&self, width: u32, height: u32) -> Self {
        let (w, h) = (width as f32, height as f32);
        Self::from_corners(
            self.x.clamp(0., w),
            self.y.clamp(0., h),
            self.right().clamp(0., w),
            self.bottom().clamp(0., h),
        )
    }
    pub fn moved(&self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            ..*self
        }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
}

/// A rectangle that may lean: centre, half sides and the direction of the first side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Leaning {
    pub center: (f32, f32),
    pub half: (f32, f32),
    /// Unit vector along the first side, within 45 degrees of pointing right.
    pub along: (f32, f32),
}
impl Leaning {
    pub fn upright(r: Rect) -> Self {
        Self {
            center: r.center(),
            half: (r.w / 2., r.h / 2.),
            along: (1., 0.),
        }
    }
    /// From the top left, clockwise as seen when upright.
    pub fn corners(&self) -> [(f32, f32); 4] {
        let (ux, uy) = self.along;
        let (a, b) = self.half;
        [(-a, -b), (a, -b), (a, b), (-a, b)].map(|(s, t)| {
            (
                self.center.0 + s * ux - t * uy,
                self.center.1 + s * uy + t * ux,
            )
        })
    }
    pub fn bounds(&self) -> Rect {
        let c = self.corners();
        let side = |f: fn(f32, f32) -> f32, pick: fn(&(f32, f32)) -> f32, start| {
            c.iter().map(pick).fold(start, f)
        };
        Rect::from_corners(
            side(f32::min, |p| p.0, f32::MAX),
            side(f32::min, |p| p.1, f32::MAX),
            side(f32::max, |p| p.0, f32::MIN),
            side(f32::max, |p| p.1, f32::MIN),
        )
    }
    /// The two rectangles must overlap along both axes of each of them.
    pub fn intersects(&self, other: &Self) -> bool {
        let (u, v) = self.along;
        let (s, t) = other.along;
        let cos = (u * s + v * t).abs();
        let sin = (u * t - v * s).abs();
        let (x, y) = (
            other.center.0 - self.center.0,
            other.center.1 - self.center.1,
        );
        let overlap = |a: &Self, b: &Self| {
            let (ux, uy) = a.along;
            (x * ux + y * uy).abs() < a.half.0 + cos * b.half.0 + sin * b.half.1
                && (y * ux - x * uy).abs() < a.half.1 + sin * b.half.0 + cos * b.half.1
        };
        overlap(self, other) && overlap(other, self)
    }
    pub fn is_upright(&self) -> bool {
        self.along.1.abs() < 0.05
    }
}

/// Corners of the smallest convex shape around some points, in order.
fn hull(mut points: Vec<(i32, i32)>) -> Vec<(i32, i32)> {
    points.sort_unstable();
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let turn = |o: (i32, i32), a: (i32, i32), b: (i32, i32)| {
        i64::from(a.0 - o.0) * i64::from(b.1 - o.1) - i64::from(a.1 - o.1) * i64::from(b.0 - o.0)
    };
    let mut out: Vec<(i32, i32)> = Vec::new();
    for pass in 0..2 {
        let start = out.len();
        let mut step = |p: (i32, i32)| {
            while out.len() >= start + 2 && turn(out[out.len() - 2], out[out.len() - 1], p) <= 0 {
                out.pop();
            }
            out.push(p);
        };
        if pass == 0 {
            points.iter().copied().for_each(&mut step);
        } else {
            points.iter().rev().copied().for_each(&mut step);
        }
        out.pop();
    }
    out
}
/// The rectangle of least area around some points.
pub fn tightest(points: Vec<(i32, i32)>) -> Option<Leaning> {
    let hull = hull(points);
    let first = *hull.first()?;
    let flat = |list: &[(i32, i32)]| {
        let xs = list.iter().map(|p| p.0);
        let ys = list.iter().map(|p| p.1);
        let (x0, x1) = (
            xs.clone().min().unwrap_or(first.0),
            xs.max().unwrap_or(first.0),
        );
        let (y0, y1) = (
            ys.clone().min().unwrap_or(first.1),
            ys.max().unwrap_or(first.1),
        );
        Rect::from_corners(x0 as f32, y0 as f32, x1 as f32, y1 as f32)
    };
    let mut best = Leaning::upright(flat(&hull));
    // Straight text is much more common than text that leans by a hair.
    let mut least = best.half.0 * best.half.1 * 4. * 0.9;
    for (i, a) in hull.iter().enumerate() {
        let b = hull[(i + 1) % hull.len()];
        let (dx, dy) = ((b.0 - a.0) as f32, (b.1 - a.1) as f32);
        let length = dx.hypot(dy);
        if length < 1. {
            continue;
        }
        let (mut ux, mut uy) = (dx / length, dy / length);
        // The same rectangle seen from the side closest to pointing right.
        for _ in 0..3 {
            if ux < uy.abs() - 1e-6 || ux < 0. {
                (ux, uy) = (-uy, ux);
            }
        }
        let (mut s0, mut s1, mut t0, mut t1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for p in &hull {
            let (x, y) = (p.0 as f32, p.1 as f32);
            let (s, t) = (x * ux + y * uy, y * ux - x * uy);
            s0 = s0.min(s);
            s1 = s1.max(s);
            t0 = t0.min(t);
            t1 = t1.max(t);
        }
        let area = (s1 - s0) * (t1 - t0);
        if area < least {
            least = area;
            let (s, t) = ((s0 + s1) / 2., (t0 + t1) / 2.);
            best = Leaning {
                center: (s * ux - t * uy, s * uy + t * ux),
                half: ((s1 - s0) / 2., (t1 - t0) / 2.),
                along: (ux, uy),
            };
        }
    }
    Some(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_leaning_box_is_found() {
        let (sin, cos) = 0.35f32.sin_cos();
        let points: Vec<(i32, i32)> = (0..=200)
            .flat_map(|s| [(s, 0), (s, 30)])
            .map(|(s, t)| (s as f32, t as f32))
            .map(|(s, t)| {
                (
                    (500. + s * cos - t * sin).round() as i32,
                    (300. + s * sin + t * cos).round() as i32,
                )
            })
            .collect();
        let found = tightest(points).unwrap();
        assert!(
            (found.half.0 - 100.).abs() < 2. && (found.half.1 - 15.).abs() < 2.,
            "{found:?}"
        );
        assert!((found.along.1 - sin).abs() < 0.02 && !found.is_upright());
        assert_eq!(tightest(vec![]), None);
        assert!(tightest(vec![(4, 4)]).unwrap().is_upright());
    }
    proptest! {
        #[test]
        fn every_point_stays_inside(points in proptest::collection::vec((0..400i32, 0..400i32), 1..40)) {
            let found = tightest(points.clone()).unwrap();
            let (ux, uy) = found.along;
            prop_assert!((ux.hypot(uy) - 1.).abs() < 1e-3 && ux >= 0.7);
            for (x, y) in points {
                let (dx, dy) = (x as f32 - found.center.0, y as f32 - found.center.1);
                prop_assert!((dx * ux + dy * uy).abs() <= found.half.0 + 0.6);
                prop_assert!((dy * ux - dx * uy).abs() <= found.half.1 + 0.6);
            }
        }
        #[test]
        fn overlap_is_fair(a in rect(), b in rect()) {
            prop_assert!((a.likeness(&b) - b.likeness(&a)).abs() < 1e-4);
            prop_assert!((0. ..=1.0001).contains(&a.inside(&b)));
            prop_assert!(a.joined(&b).area() + 0.1 >= a.area().max(b.area()));
        }
    }
    prop_compose! {
        fn rect()(x in 0f32..500., y in 0f32..500., w in 1f32..300., h in 1f32..300.) -> Rect {
            Rect::new(x, y, w, h)
        }
    }
}
