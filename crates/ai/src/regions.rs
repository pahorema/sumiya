//! From loose lines to blocks of text in the order they are read.
use crate::{
    balloons::{Shape, What},
    geometry::Rect,
    lines::Found,
};

/// Lines that belong together.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub area: Rect,
    pub balloon: Option<Rect>,
    /// Drawn over the picture instead of inside a balloon.
    pub free: bool,
    pub vertical: bool,
    /// Indices of the lines, in reading order. Pieces of one line are listed together.
    pub lines: Vec<Vec<usize>>,
    /// Small readings beside the lines.
    pub ruby: Vec<Rect>,
}

/// Extent of a line across its text, and along it, as intervals.
fn across(r: &Rect, vertical: bool) -> (f32, f32) {
    if vertical {
        (r.x, r.right())
    } else {
        (r.y, r.bottom())
    }
}
fn along(r: &Rect, vertical: bool) -> (f32, f32) {
    across(r, !vertical)
}
fn overlap(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.1.min(b.1) - a.0.max(b.0)).max(0.)
}
fn length(a: (f32, f32)) -> f32 {
    a.1 - a.0
}

/// Sort lines into blocks. `columns` says that short pieces are more likely part of
/// vertical text, as in Japanese.
pub fn blocks(lines: &[Found], shapes: &[Shape], columns: bool) -> Vec<Block> {
    let bounds: Vec<Rect> = lines.iter().map(|l| l.place.bounds()).collect();
    let texts: Vec<&Shape> = shapes.iter().filter(|s| s.what != What::Balloon).collect();
    let balloons: Vec<Rect> = shapes
        .iter()
        .filter(|s| s.what == What::Balloon)
        .map(|s| s.area)
        .collect();
    let mut taken: Vec<Vec<usize>> = vec![Vec::new(); texts.len()];
    let mut loose: Vec<usize> = Vec::new();
    for (i, b) in bounds.iter().enumerate() {
        let best = (0..texts.len()).max_by(|x, y| {
            b.inside(&texts[*x].area)
                .total_cmp(&b.inside(&texts[*y].area))
        });
        match best.filter(|t| b.inside(&texts[*t].area) >= 0.5) {
            Some(t) => taken[t].push(i),
            None => loose.push(i),
        }
    }
    let mut out = Vec::new();
    for (members, shape) in taken.into_iter().zip(&texts) {
        out.extend(block(
            members,
            lines,
            &bounds,
            &balloons,
            shape.what == What::Free,
            columns,
        ));
    }
    for members in clusters(&loose, lines, &bounds, columns) {
        out.extend(block(members, lines, &bounds, &balloons, true, columns));
    }
    out
}

/// Lines nobody framed: neighbours of the same size and direction go together.
fn clusters(loose: &[usize], lines: &[Found], bounds: &[Rect], columns: bool) -> Vec<Vec<usize>> {
    let tall = |i: usize| {
        let (w, h) = lines[i].place.half;
        h > w * if columns { 0.9 } else { 1.6 }
    };
    let near = |i: usize, j: usize| {
        let vertical = tall(i);
        if vertical != tall(j) {
            return false;
        }
        let (a, b) = (&bounds[i], &bounds[j]);
        let (x, y) = (across(a, vertical), across(b, vertical));
        let (thick, thin) = (length(x).max(length(y)), length(x).min(length(y)));
        let (s, t) = (along(a, vertical), along(b, vertical));
        let beside = x.0.max(y.0) - x.1.min(y.1) < thin * 0.9
            && overlap(s, t) > length(s).min(length(t)) * 0.3;
        let behind = overlap(x, y) > thin * 0.6 && s.0.max(t.0) - s.1.min(t.1) < thin;
        // Ruby is much thinner than what it explains, and close to it.
        beside && (thick < thin * 1.7 || x.0.max(y.0) - x.1.min(y.1) < thin * 0.5)
            || behind && thick < thin * 1.5
    };
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for i in loose {
        let (mut mine, rest): (Vec<_>, Vec<_>) = groups
            .into_iter()
            .partition(|g| g.iter().any(|j| near(*i, *j)));
        let mut joined = vec![*i];
        joined.extend(mine.drain(..).flatten());
        groups = rest;
        groups.push(joined);
    }
    groups
}

fn block(
    members: Vec<usize>,
    lines: &[Found],
    bounds: &[Rect],
    balloons: &[Rect],
    free: bool,
    columns: bool,
) -> Option<Block> {
    let mut votes = (0., 0.);
    for i in &members {
        // At a slant even a very long line can have nearly square page bounds.
        let (w, h) = lines[*i].place.half;
        if h > w * 1.25 {
            votes.0 += h;
        } else if w > h * 1.25 {
            votes.1 += w;
        }
    }
    let vertical = if votes == (0., 0.) {
        columns
    } else {
        votes.0 > votes.1
    };
    let main = without_ruby(&members, bounds, vertical);
    let ruby = members
        .iter()
        .filter(|i| !main.contains(i))
        .map(|i| bounds[*i])
        .collect();
    let area = Rect::around(main.iter().map(|i| bounds[*i]))?;
    let balloon = balloons
        .iter()
        .filter(|b| area.inside(b) > 0.7)
        .min_by(|a, b| a.area().total_cmp(&b.area()))
        .copied();
    Some(Block {
        area,
        free: free && balloon.is_none(),
        balloon,
        vertical,
        lines: rows(main, bounds, vertical),
        ruby,
    })
}

/// The small readings beside characters repeat what the line already says.
fn without_ruby(members: &[usize], bounds: &[Rect], vertical: bool) -> Vec<usize> {
    let thickness = |i: usize| length(across(&bounds[i], vertical));
    // The usual thickness, counting long lines more.
    let mut sizes: Vec<(f32, f32)> = members
        .iter()
        .map(|i| (thickness(*i), length(along(&bounds[*i], vertical))))
        .collect();
    sizes.sort_by(|a, b| b.0.total_cmp(&a.0));
    let total: f32 = sizes.iter().map(|s| s.1).sum();
    let mut seen = 0.;
    let usual = sizes
        .iter()
        .find(|s| {
            seen += s.1;
            seen >= total * 0.3
        })
        .map_or(0., |s| s.0);
    members
        .iter()
        .copied()
        .filter(|i| {
            let mine = thickness(*i);
            if mine > usual * 0.68 {
                return true;
            }
            let (x, s) = (across(&bounds[*i], vertical), along(&bounds[*i], vertical));
            !members.iter().any(|j| {
                let (y, t) = (across(&bounds[*j], vertical), along(&bounds[*j], vertical));
                // To the right of a column, above a row.
                let gap = if vertical { x.0 - y.1 } else { y.0 - x.1 };
                let size = length(y);
                j != i
                    && mine < size * 0.68
                    && gap.abs() < size * 0.6
                    && overlap(s, t) > length(s) * 0.6
            })
        })
        .collect()
}

/// Lines in reading order; pieces that lie on one line stay together.
fn rows(mut members: Vec<usize>, bounds: &[Rect], vertical: bool) -> Vec<Vec<usize>> {
    let middle = |i: usize| {
        let (a, b) = across(&bounds[i], vertical);
        (a + b) / 2.
    };
    members.sort_by(|a, b| {
        if vertical {
            middle(*b).total_cmp(&middle(*a))
        } else {
            middle(*a).total_cmp(&middle(*b))
        }
    });
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for i in members {
        let mine = across(&bounds[i], vertical);
        let same = rows.last_mut().filter(|row| {
            row.iter().all(|j| {
                let other = across(&bounds[*j], vertical);
                let (s, t) = (along(&bounds[i], vertical), along(&bounds[*j], vertical));
                overlap(mine, other) > length(mine).min(length(other)) * 0.55
                    && overlap(s, t) < length(s).min(length(t)) * 0.3
            })
        });
        match same {
            Some(row) => row.push(i),
            None => rows.push(vec![i]),
        }
    }
    for row in &mut rows {
        row.sort_by(|a, b| {
            along(&bounds[*a], vertical)
                .0
                .total_cmp(&along(&bounds[*b], vertical).0)
        });
    }
    rows
}

/// The order in which areas of a page are read: along the blank rows and columns that
/// separate them, from the side the book starts from.
pub fn order(areas: &[Rect], rtl: bool) -> Vec<usize> {
    let mut out = Vec::with_capacity(areas.len());
    arrange((0..areas.len()).collect(), areas, rtl, &mut out);
    out
}
fn arrange(mut list: Vec<usize>, areas: &[Rect], rtl: bool, out: &mut Vec<usize>) {
    if list.len() < 2 {
        out.extend(list);
        return;
    }
    for rows in [true, false] {
        let span = |i: usize| {
            if rows {
                (areas[i].y, areas[i].bottom())
            } else {
                (areas[i].x, areas[i].right())
            }
        };
        list.sort_by(|a, b| span(*a).0.total_cmp(&span(*b).0));
        let mut end = f32::MIN;
        for at in 0..list.len() {
            let (from, to) = span(list[at]);
            // Blocks may overlap a little.
            if at > 0 && from >= end - (to - from) * 0.12 {
                let rest = list.split_off(at);
                let (first, second) = if rows || !rtl {
                    (list, rest)
                } else {
                    (rest, list)
                };
                arrange(first, areas, rtl, out);
                arrange(second, areas, rtl, out);
                return;
            }
            end = end.max(to);
        }
    }
    // Interlocked: higher first, and the side of the book decides between neighbours.
    let key = |i: usize| {
        areas[i].y + areas[i].h * 0.3 + 0.4 * if rtl { -areas[i].right() } else { areas[i].x }
    };
    list.sort_by(|a, b| key(*a).total_cmp(&key(*b)));
    out.extend(list);
}
/// Like [`order`], one panel after the other. `panels` are in reading order.
pub fn order_in(areas: &[Rect], panels: &[Rect], rtl: bool) -> Vec<usize> {
    if panels.is_empty() {
        return order(areas, rtl);
    }
    let home = |r: &Rect| {
        let best = (0..panels.len())
            .max_by(|a, b| r.inside(&panels[*a]).total_cmp(&r.inside(&panels[*b])))?;
        (r.inside(&panels[best]) > 0.2).then_some(best)
    };
    let homes: Vec<Option<usize>> = areas.iter().map(home).collect();
    let mut out = Vec::with_capacity(areas.len());
    // What lies outside every panel comes before the first panel that starts below it.
    let mut outside: Vec<usize> = (0..areas.len()).filter(|i| homes[*i].is_none()).collect();
    for (p, panel) in panels.iter().enumerate() {
        let (before, rest): (Vec<_>, Vec<_>) = outside
            .into_iter()
            .partition(|i| areas[*i].center().1 < panel.y);
        outside = rest;
        for group in [
            before,
            (0..areas.len()).filter(|i| homes[*i] == Some(p)).collect(),
        ] {
            arrange(group, areas, rtl, &mut out);
        }
    }
    arrange(outside, areas, rtl, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Leaning;
    use proptest::prelude::*;

    fn line(x: f32, y: f32, w: f32, h: f32) -> Found {
        Found {
            place: Leaning::upright(Rect::new(x, y, w, h)),
            sure: 0.9,
        }
    }
    #[test]
    fn a_balloon_with_ruby() {
        // Two columns, the right one with a small reading beside it.
        let lines = [
            line(100., 50., 30., 200.),
            line(131., 80., 13., 40.),
            line(50., 50., 30., 150.),
        ];
        let speech = Shape {
            what: What::Speech,
            area: Rect::new(40., 40., 110., 220.),
            sure: 0.9,
        };
        let balloon = Shape {
            what: What::Balloon,
            area: Rect::new(10., 10., 200., 300.),
            sure: 0.9,
        };
        let found = blocks(&lines, &[speech, balloon], true);
        assert_eq!(found.len(), 1);
        assert!(found[0].vertical && !found[0].free);
        assert_eq!(found[0].lines, [[0], [2]]);
        assert_eq!(found[0].balloon, Some(balloon.area));
        // The same without anyone framing them.
        let found = blocks(&lines, &[], true);
        assert_eq!(
            (found.len(), found[0].lines.len(), found[0].free),
            (1, 2, true)
        );
    }
    #[test]
    fn slanted_text_keeps_its_direction_when_straightened() {
        for (half, columns) in [((60., 8.), true), ((8., 60.), false)] {
            let found = Found {
                place: Leaning {
                    center: (80., 80.),
                    half,
                    along: (0.75, 0.6614378),
                },
                sure: 1.,
            };
            let blocks = blocks(&[found], &[], columns);
            assert_eq!(blocks[0].vertical, !columns);
        }
    }

    #[test]
    fn rows_and_pieces() {
        let lines = [
            line(10., 10., 100., 20.),
            line(130., 11., 60., 20.),
            line(10., 36., 160., 20.),
            line(10., 400., 90., 20.),
        ];
        let found = blocks(&lines, &[], false);
        assert_eq!(found.len(), 2);
        let first = found.iter().find(|b| b.area.y < 100.).unwrap();
        assert!(!first.vertical);
        assert_eq!(first.lines, [vec![0, 1], vec![2]]);
    }
    #[test]
    fn from_the_right_or_from_the_left() {
        let areas = [
            Rect::new(0., 0., 40., 40.),
            Rect::new(60., 0., 40., 40.),
            Rect::new(0., 60., 100., 40.),
        ];
        assert_eq!(order(&areas, true), [1, 0, 2]);
        assert_eq!(order(&areas, false), [0, 1, 2]);
        let panels = [Rect::new(0., 50., 100., 60.), Rect::new(0., 0., 100., 45.)];
        assert_eq!(order_in(&areas, &panels, true), [2, 1, 0]);
    }
    proptest! {
        #[test]
        fn nothing_is_lost(
            raw in proptest::collection::vec((0f32..900., 0f32..900., 5f32..200., 5f32..200.), 0..20),
            rtl: bool, columns: bool,
        ) {
            let areas: Vec<Rect> = raw.iter().map(|(x, y, w, h)| Rect::new(*x, *y, *w, *h)).collect();
            for mut found in [order(&areas, rtl), order_in(&areas, &areas[..areas.len().min(3)], rtl)] {
                found.sort_unstable();
                prop_assert_eq!(found, (0..areas.len()).collect::<Vec<_>>());
            }
            let lines: Vec<Found> = raw.iter().map(|(x, y, w, h)| line(*x, *y, *w, *h)).collect();
            let mut seen: Vec<usize> = blocks(&lines, &[], columns).into_iter().flat_map(|b| b.lines).flatten().collect();
            let count = seen.len();
            seen.sort_unstable();
            seen.dedup();
            // A line is in one block at most; only ruby may be missing.
            prop_assert_eq!(count, seen.len());
        }
    }
}
