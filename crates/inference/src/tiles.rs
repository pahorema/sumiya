//! Cutting a page into overlapping tiles and putting the results together again.
//!
//! Tiles may come back in any order. Where two overlap, their results fade into each
//! other over a few pixels; the first to arrive is shown whole until the other one
//! does, so every pixel handed out is a finished one or about to become slightly better.
use crate::{analysis::luma_of, models::Arch};
use half::f16;
use std::{
    ops::Range,
    sync::{Arc, LazyLock},
};
use sumiya_core::{Context, ErrorKind, Picture, Result, ensure};

/// Input pixels over which two tiles fade into each other.
const FADE: usize = 16;
/// Tiles start at multiples of this, so that networks working on windows or on halved
/// pictures cut the page in the same places in every tile.
const ALIGN: usize = 16;

/// Input pixels a tile sees without being responsible for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Margins {
    /// Towards the next tile. Two neighbours overlap by twice as much.
    pub border: usize,
    /// Mirrored around the page, so its border gets some context too.
    pub edge: usize,
}

/// A rectangle in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}
impl Area {
    pub fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub fn right(&self) -> u32 {
        self.x + self.width
    }
    pub fn bottom(&self) -> u32 {
        self.y + self.height
    }
    /// How far apart two rectangles are; zero when they share pixels.
    fn gap(&self, other: &Self) -> u32 {
        let apart = |end: u32, start: u32| if end <= start { start - end + 1 } else { 0 };
        let dx = apart(self.right(), other.x).max(apart(other.right(), self.x));
        let dy = apart(self.bottom(), other.y).max(apart(other.bottom(), self.y));
        dx.max(dy)
    }
}

/// How one side of a page is divided. All in input pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Axis {
    pub length: usize,
    /// Where each tile starts; the first one before the page.
    pub starts: Vec<isize>,
    /// Borders between the parts tiles are responsible for, page ends included.
    pub cuts: Vec<usize>,
}
impl Axis {
    /// Counting tiles for a candidate size needs neither the starts nor the cuts.
    pub(crate) fn origins(
        length: usize,
        side: usize,
        Margins { border, edge }: Margins,
    ) -> impl ExactSizeIterator<Item = isize> {
        // Fixed-size custom networks can take tiles as small as 64. Keep at least
        // one aligned step and room to round the last origin up without pushing
        // the fade past the page edge.
        let step = (side.saturating_sub(2 * border) / ALIGN).max(1) * ALIGN;
        let edge = edge.min((side / (2 * ALIGN)).saturating_sub(1) * ALIGN);
        let span = (length + 2 * edge).saturating_sub(side);
        // One tile with a thin margin beats several with the full one.
        let gaps = if length + edge <= side {
            0
        } else {
            span.div_ceil(step)
        };
        let last = span.next_multiple_of(ALIGN);
        (0..gaps + 1).map(move |i| {
            if gaps == 0 {
                return -(((side - length) / 2) as isize);
            }
            // Distribute the overlap evenly. Rounding down must still leave the
            // last origin within reach; otherwise we would need an extra tile.
            let ideal = span * i / gaps / ALIGN * ALIGN;
            let earliest = last.saturating_sub((gaps - i) * step);
            ideal.max(earliest) as isize - edge as isize
        })
    }
    pub fn new(length: usize, side: usize, margins: Margins) -> Self {
        let starts: Vec<_> = Self::origins(length, side, margins).collect();
        let mut cuts = Vec::with_capacity(starts.len() + 1);
        cuts.push(0);
        cuts.extend(
            starts
                .windows(2)
                .map(|s| ((s[0] + s[1] + side as isize) / 2) as usize),
        );
        cuts.push(length);
        Self {
            length,
            starts,
            cuts,
        }
    }
    pub fn count(&self) -> usize {
        self.starts.len()
    }
    /// Output pixels tile `i` contributes to.
    fn reach(&self, i: usize, factor: usize) -> Range<usize> {
        let half = FADE * factor / 2;
        let from = if i == 0 {
            0
        } else {
            self.cuts[i] * factor - half
        };
        let to = if i + 1 == self.count() {
            self.length * factor
        } else {
            self.cuts[i + 1] * factor + half
        };
        from..to
    }
    /// Output pixels only tile `i` contributes to.
    fn alone(&self, i: usize, factor: usize) -> Range<usize> {
        let half = FADE * factor / 2;
        let reach = self.reach(i, factor);
        let from = if i == 0 { 0 } else { reach.start + 2 * half };
        let to = if i + 1 == self.count() {
            reach.end
        } else {
            reach.end - 2 * half
        };
        from..to.max(from)
    }
    /// How much tile `i` counts at output pixel `at`. The weights of all tiles sum to 1.
    pub fn weight(&self, i: usize, at: usize, factor: usize) -> f32 {
        let span = (FADE * factor) as f32;
        let ramp =
            |cut: usize| ((at as f32 + 0.5 - (cut * factor) as f32) / span + 0.5).clamp(0., 1.);
        let before = if i == 0 { 1. } else { ramp(self.cuts[i]) };
        let after = if i + 1 == self.count() {
            1.
        } else {
            1. - ramp(self.cuts[i + 1])
        };
        before * after
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub side: usize,
    pub factor: usize,
    pub columns: Axis,
    pub rows: Axis,
}
impl Plan {
    pub fn new(width: u32, height: u32, side: usize, margins: Margins, factor: usize) -> Self {
        Self {
            side,
            factor,
            columns: Axis::new(width as usize, side, margins),
            rows: Axis::new(height as usize, side, margins),
        }
    }
    pub fn count(&self) -> usize {
        self.columns.count() * self.rows.count()
    }
    fn place(&self, tile: usize) -> (usize, usize) {
        (tile % self.columns.count(), tile / self.columns.count())
    }
    /// The output pixels a tile touches.
    pub fn area(&self, tile: usize) -> Area {
        let (c, r) = self.place(tile);
        let (x, y) = (
            self.columns.reach(c, self.factor),
            self.rows.reach(r, self.factor),
        );
        Area::new(
            x.start as u32,
            y.start as u32,
            x.len() as u32,
            y.len() as u32,
        )
    }
    /// The best tile to do next: what the reader looks at, then what is closest to it,
    /// then in reading order.
    pub fn next(&self, waiting: &[usize], focus: Option<Area>) -> Option<usize> {
        let Some(focus) = focus else {
            return waiting.iter().copied().min();
        };
        let scale = self.factor as u32;
        let focus = Area::new(
            focus.x * scale,
            focus.y * scale,
            focus.width * scale,
            focus.height * scale,
        );
        waiting
            .iter()
            .copied()
            .min_by_key(|&t| (focus.gap(&self.area(t)), t))
    }
}

/// Numbers in the precision the network wants.
#[derive(Clone, Debug)]
pub(crate) enum Samples {
    Half(Vec<f16>),
    Full(Vec<f32>),
}
impl Samples {
    pub fn new(half: bool, count: usize) -> Self {
        if half {
            Self::Half(vec![f16::ZERO; count])
        } else {
            Self::Full(vec![0.; count])
        }
    }
    pub fn is_half(&self) -> bool {
        matches!(self, Self::Half(_))
    }
    pub fn len(&self) -> usize {
        match self {
            Self::Half(v) => v.len(),
            Self::Full(v) => v.len(),
        }
    }
    /// Change the precision, if it is another one.
    pub fn convert(&mut self, half: bool) {
        match self {
            Self::Half(v) if !half => *self = Self::Full(v.iter().map(|x| x.to_f32()).collect()),
            Self::Full(v) if half => {
                *self = Self::Half(v.iter().map(|x| f16::from_f32(*x)).collect())
            }
            _ => {}
        }
    }
    /// The network produced something that is not a number.
    fn broken(&self) -> bool {
        // Written without early exits so that it runs over many values at once.
        match self {
            Self::Half(v) => v
                .iter()
                .fold(false, |bad, x| bad | (x.to_bits() & 0x7c00 == 0x7c00)),
            Self::Full(v) => v.iter().fold(false, |bad, x| {
                bad | (x.to_bits() & 0x7f80_0000 == 0x7f80_0000)
            }),
        }
    }
    /// Turn a row of three planes into pixels.
    fn colors(&self, planes: [usize; 3], out: &mut [[u8; 4]]) {
        fn row<T: Copy>(v: &[T], planes: [usize; 3], out: &mut [[u8; 4]], byte: impl Fn(T) -> u8) {
            let [red, green, blue] = planes.map(|from| &v[from..from + out.len()]);
            for (((dst, r), g), b) in out.iter_mut().zip(red).zip(green).zip(blue) {
                *dst = [byte(*r), byte(*g), byte(*b), 255];
            }
        }
        match self {
            Self::Half(v) => {
                let table = &*BYTES;
                row(v, planes, out, |x| table[usize::from(x.to_bits())]);
            }
            Self::Full(v) => row(v, planes, out, to_byte),
        }
    }
}
fn to_byte(v: f32) -> u8 {
    (v * 255. + 0.5) as u8
}
/// The byte for every half precision number. Looking it up beats computing it, because
/// all numbers between 0 and 1 fit in the fastest cache.
static BYTES: LazyLock<Box<[u8; 1 << 16]>> = LazyLock::new(|| {
    let mut table = Box::new([0; 1 << 16]);
    for (bits, byte) in (0u16..=u16::MAX).zip(table.iter_mut()) {
        *byte = to_byte(f16::from_bits(bits).to_f32());
    }
    table
});

/// 0–255 as the numbers from 0 to 1 networks expect.
struct Levels<T>([T; 256]);
impl Levels<f16> {
    fn half() -> Self {
        Self(std::array::from_fn(|i| f16::from_f32(i as f32 / 255.)))
    }
}
impl Levels<f32> {
    fn full() -> Self {
        Self(std::array::from_fn(|i| i as f32 / 255.))
    }
}

fn mirror(at: isize, length: usize) -> usize {
    if length <= 1 {
        return 0;
    }
    let period = (2 * length - 2) as isize;
    let i = at.rem_euclid(period);
    i.min(period - i) as usize
}

/// Copy one tile of the page, one plane per channel, into the buffer of the network.
/// Outside the page it continues mirrored.
pub(crate) fn pack(
    picture: &Picture,
    plan: &Plan,
    tile: usize,
    channels: usize,
    gray: bool,
    out: &mut Samples,
) -> Result<()> {
    let area = plan.side * plan.side;
    ensure!(
        matches!(channels, 1 | 3) && out.len() == channels * area,
        Internal,
        "tile buffer of the wrong size"
    );
    let (c, r) = plan.place(tile);
    let origin = (plan.columns.starts[c], plan.rows.starts[r]);
    match out {
        Samples::Half(v) => fill(picture, origin, plan.side, gray, &Levels::half(), v),
        Samples::Full(v) => fill(picture, origin, plan.side, gray, &Levels::full(), v),
    }
    Ok(())
}
fn fill<T: Copy>(
    picture: &Picture,
    (left, top): (isize, isize),
    side: usize,
    gray: bool,
    levels: &Levels<T>,
    out: &mut [T],
) {
    let (w, h) = (picture.width() as usize, picture.height() as usize);
    let area = side * side;
    // The part of a row that lies on the page can be copied without looking at limits.
    let first = left.min(0).unsigned_abs().min(side);
    let last = ((w as isize - left).max(0) as usize).clamp(first, side);
    let edges: Vec<(usize, usize)> = (0..first)
        .chain(last..side)
        .map(|x| (x, mirror(left + x as isize, w)))
        .collect();
    let single = gray || out.len() == area;
    for y in 0..side {
        let line = &picture.quads()[mirror(top + y as isize, h) * w..][..w];
        let inside = &line[(left + first as isize) as usize..][..last - first];
        if single {
            let row = &mut out[y * side..(y + 1) * side];
            // Neutral pictures need no weighting: every channel is the lightness.
            if picture.is_gray() {
                for (dst, p) in row[first..last].iter_mut().zip(inside) {
                    *dst = levels.0[usize::from(p[1])];
                }
            } else {
                for (dst, p) in row[first..last].iter_mut().zip(inside) {
                    *dst = levels.0[luma_of(p) as usize & 255];
                }
            }
            for &(x, from) in &edges {
                row[x] = levels.0[luma_of(&line[from]) as usize & 255];
            }
        } else {
            let (red, rest) = out.split_at_mut(area);
            let (green, blue) = rest.split_at_mut(area);
            let span = y * side..(y + 1) * side;
            let (red, green, blue) = (
                &mut red[span.clone()],
                &mut green[span.clone()],
                &mut blue[span],
            );
            for (((r, g), b), p) in red[first..last]
                .iter_mut()
                .zip(&mut green[first..last])
                .zip(&mut blue[first..last])
                .zip(inside)
            {
                *r = levels.0[usize::from(p[0])];
                *g = levels.0[usize::from(p[1])];
                *b = levels.0[usize::from(p[2])];
            }
            for &(x, from) in &edges {
                let p = line[from];
                red[x] = levels.0[usize::from(p[0])];
                green[x] = levels.0[usize::from(p[1])];
                blue[x] = levels.0[usize::from(p[2])];
            }
        }
    }
    if single && out.len() > area {
        let (plane, rest) = out.split_at_mut(area);
        for copy in rest.chunks_exact_mut(area) {
            copy.copy_from_slice(plane);
        }
    }
}

/// Rows of the result that are kept, compressed and shown together.
struct Band {
    top: usize,
    rows: usize,
    pixels: Option<Arc<[u8]>>,
    /// Tiles that still have to contribute.
    waiting: usize,
}

/// The enlarged page while it is being made.
pub(crate) struct Canvas {
    plan: Plan,
    source: Picture,
    /// The network saw lightness only; colours come from the page itself.
    tinted: bool,
    gray: bool,
    preserve_paper: bool,
    width: usize,
    done: Vec<bool>,
    finished: usize,
    bands: Vec<Band>,
}

impl Canvas {
    /// `source` is what the network sees; its transparency is enlarged separately.
    /// `band` is the largest number of rows held in one piece.
    pub fn new(
        source: Picture,
        plan: Plan,
        gray: bool,
        tinted: bool,
        band: usize,
        arch: Arch,
    ) -> Self {
        let width = plan.columns.length * plan.factor;
        let height = plan.rows.length * plan.factor;
        let mut bands: Vec<Band> = (0..height)
            .step_by(band)
            .map(|top| Band {
                top,
                rows: band.min(height - top),
                pixels: None,
                waiting: 0,
            })
            .collect();
        for r in 0..plan.rows.count() {
            let reach = plan.rows.reach(r, plan.factor);
            for band in &mut bands {
                if band.top < reach.end && reach.start < band.top + band.rows {
                    band.waiting += plan.columns.count();
                }
            }
        }
        Self {
            done: vec![false; plan.count()],
            finished: 0,
            tinted: gray && tinted,
            gray: gray && !tinted,
            preserve_paper: arch == Arch::Esrgan && gray && !tinted && source.is_opaque(),
            source,
            plan,
            width,
            bands,
        }
    }

    /// Get the memory of a result that is kept in one piece. Doing it while the first
    /// tile is on the card saves the time from the first pixels shown.
    pub fn reserve(&mut self) {
        if self.bands.len() == 1 {
            row_of(&mut self.bands, self.width, 0);
        }
    }
    /// Add the result of a tile. Returns the bands this tile completed.
    pub fn merge(
        &mut self,
        tile: usize,
        output: &Samples,
        channels: usize,
    ) -> Result<Vec<(usize, Picture)>> {
        let k = self.plan.factor;
        let stride = self.plan.side * k;
        let plane = stride * stride;
        ensure!(
            matches!(channels, 1 | 3) && output.len() == channels * plane,
            Internal,
            "tile result of the wrong size"
        );
        ensure!(
            !output.broken(),
            Gpu,
            "the network returned invalid numbers"
        );
        let (c, r) = self.plan.place(tile);
        let (across, down) = (self.plan.columns.reach(c, k), self.plan.rows.reach(r, k));
        let (calm_x, calm_y) = (self.plan.columns.alone(c, k), self.plan.rows.alone(r, k));
        let left = (across.start as isize - self.plan.columns.starts[c] * k as isize) as usize;
        let top = self.plan.rows.starts[r] * k as isize;
        let own: Vec<f32> = across
            .clone()
            .map(|x| self.plan.columns.weight(c, x, k))
            .collect();

        // Weights of the neighbours that already arrived, for one row at a time.
        let sides: Vec<(usize, Vec<f32>)> = (r.saturating_sub(1)
            ..(r + 2).min(self.plan.rows.count()))
            .flat_map(|nr| {
                (c.saturating_sub(1)..(c + 2).min(self.plan.columns.count()))
                    .map(move |nc| (nc, nr))
            })
            .filter(|&(nc, nr)| {
                (nc, nr) != (c, r) && self.done[nr * self.plan.columns.count() + nc]
            })
            .map(|(nc, nr)| {
                let weights = across
                    .clone()
                    .map(|x| self.plan.columns.weight(nc, x, k))
                    .collect();
                (nr, weights)
            })
            .collect();

        let n = across.len();
        let mut prior = vec![0f32; n];
        let mut bytes = vec![[0u8; 4]; n];
        let mut tint = (self.tinted).then(|| Tint::new(&self.source, across.clone(), k));
        let mut alpha =
            (!self.source.is_opaque()).then(|| Alpha::new(&self.source, across.clone(), k));
        let paper = self
            .preserve_paper
            .then(|| Paper::new(&self.source, &across, &down, k));
        let calm = calm_x.start - across.start..calm_x.end - across.start;

        for y in down.clone() {
            let row = (y as isize - top) as usize * stride + left;
            let step = if channels == 1 { 0 } else { plane };
            output.colors([row, row + step, row + 2 * step], &mut bytes);
            if channels == 3 && (self.gray || self.tinted) {
                level(&mut bytes);
            }
            if let Some(paper) = &paper {
                paper.restore(&self.source, across.start, y, k, &mut bytes);
            }
            if let Some(tint) = &mut tint {
                tint.add(&self.source, y, &mut bytes);
            }
            if let Some(alpha) = &mut alpha {
                alpha.set(&self.source, y, &mut bytes);
            }
            let target = row_of(&mut self.bands, self.width, y);
            let target = &mut target[across.clone()];
            let quiet = calm_y.contains(&y);
            if sides.is_empty() {
                target.copy_from_slice(&bytes);
                continue;
            }
            let wy = self.plan.rows.weight(r, y, k);
            // Between the two horizontal seams the same neighbours contribute
            // with exactly the same weights on every row.
            if !quiet || y == calm_y.start {
                prior.fill(0.);
                for (nr, weights) in &sides {
                    let wn = self.plan.rows.weight(*nr, y, k);
                    if wn > 0. {
                        for (p, w) in prior.iter_mut().zip(weights) {
                            *p += w * wn;
                        }
                    }
                }
            }
            let mut blend = |span: Range<usize>| {
                for x in span {
                    let mine = own[x] * wy;
                    let share = mine / (mine + prior[x]).max(f32::MIN_POSITIVE);
                    for ch in 0..4 {
                        let (old, new) = (f32::from(target[x][ch]), f32::from(bytes[x][ch]));
                        target[x][ch] = (old + (new - old) * share + 0.5) as u8;
                    }
                }
            };
            if quiet {
                blend(0..calm.start);
                blend(calm.end..n);
                target[calm.clone()].copy_from_slice(&bytes[calm.clone()]);
            } else {
                blend(0..n);
            }
        }
        self.done[tile] = true;
        self.finished += 1;
        let mut finished = Vec::new();
        for (i, band) in self.bands.iter_mut().enumerate() {
            if band.top < down.end && down.start < band.top + band.rows {
                band.waiting -= 1;
                if band.waiting == 0 {
                    finished.push(i);
                }
            }
        }
        finished
            .into_iter()
            .map(|i| Ok((i, self.picture(i)?)))
            .collect()
    }
    fn picture(&self, band: usize) -> Result<Picture> {
        let band = &self.bands[band];
        let pixels = band
            .pixels
            .clone()
            .or_kind(ErrorKind::Internal, "band without pixels")?;
        Picture::new(
            self.width as u32,
            band.rows as u32,
            pixels,
            self.source.is_opaque(),
            self.gray,
        )
    }
    /// Let go of a finished band that is stored elsewhere.
    pub fn forget(&mut self, band: usize) {
        self.bands[band].pixels = None;
    }
    pub fn tiles(&self) -> usize {
        self.done.len()
    }
    pub fn finished(&self) -> usize {
        self.finished
    }

    /// What a finished tile looks like now, as far as it is still in memory.
    pub fn view(&self, tile: usize) -> Result<Vec<(Area, Picture)>> {
        let area = self.plan.area(tile);
        let mut out = Vec::new();
        for band in &self.bands {
            let from = (area.y as usize).max(band.top);
            let to = (area.bottom() as usize).min(band.top + band.rows);
            let Some(pixels) = band.pixels.as_ref().filter(|_| from < to) else {
                continue;
            };
            let bytes = area.width as usize * 4;
            let mut part = Vec::with_capacity(bytes * (to - from));
            for y in from - band.top..to - band.top {
                let at = (y * self.width + area.x as usize) * 4;
                part.extend_from_slice(&pixels[at..at + bytes]);
            }
            out.push((
                Area::new(area.x, from as u32, area.width, (to - from) as u32),
                Picture::new(
                    area.width,
                    (to - from) as u32,
                    part,
                    self.source.is_opaque(),
                    self.gray,
                )?,
            ));
        }
        Ok(out)
    }
    pub fn done(&self) -> Vec<usize> {
        (0..self.done.len()).filter(|t| self.done[*t]).collect()
    }
}

fn row_of(bands: &mut [Band], width: usize, y: usize) -> &mut [[u8; 4]] {
    let index = bands.partition_point(|b| b.top + b.rows <= y);
    let band = &mut bands[index];
    let size = band.rows * width * 4;
    let pixels = band
        .pixels
        .get_or_insert_with(|| std::iter::repeat_n(0, size).collect());
    let from = (y - band.top) * width * 4;
    // A copy is only made if somebody still holds an earlier version of this band.
    let raw = Arc::make_mut(pixels);
    raw[from..from + width * 4].as_chunks_mut::<4>().0
}

/// MangaJaNai can invent a dotted screen on flat grey, out of phase across tiles.
/// Protect only the centres of uniform 3×3 patches, then interpolate that mask
/// at output pixel centres. This leaves real lines, dots and ramps to the network.
struct Paper {
    mask: Vec<u8>,
    width: usize,
    top: usize,
}
impl Paper {
    fn new(source: &Picture, across: &Range<usize>, down: &Range<usize>, k: usize) -> Self {
        // One mask sample beyond every edge, including internal tile boundaries.
        let width = across.len() / k + 2;
        let height = down.len() / k + 2;
        let top = down.start / k;
        let w = source.width() as usize;
        let h = source.height() as usize;
        let mut mask = Vec::with_capacity(width * height);
        let pixels = source.quads();
        for row in 0..height {
            let y = (top + row).saturating_sub(1).min(h - 1);
            for col in 0..width {
                let x = (across.start / k + col).saturating_sub(1).min(w - 1);
                let shade = pixels[y * w + x];
                let flat = (y.saturating_sub(1)..=(y + 1).min(h - 1)).all(|r| {
                    let line = &pixels[r * w..][x.saturating_sub(1)..=(x + 1).min(w - 1)];
                    line.iter().all(|p| *p == shade)
                });
                mask.push(u8::from(flat));
            }
        }
        Self { mask, width, top }
    }

    fn restore(&self, source: &Picture, left: usize, y: usize, k: usize, dst: &mut [[u8; 4]]) {
        // Twice the factor represents the half-pixel offsets exactly.
        let span = (2 * k) as u16;
        let full = span * span;
        let at = (y / k - self.top + usize::from(y % k >= k / 2)) * self.width;
        let v = ((2 * (y % k) + 1 + k) % (2 * k)) as u16;
        let column = |x: usize| {
            u16::from(self.mask[at + x]) * (span - v)
                + u16::from(self.mask[at + self.width + x]) * v
        };
        let row = &source.quads()[y / k * source.width() as usize + left / k..];
        let (mut a, mut b) = (column(0), column(1));
        for (i, (group, pixel)) in dst.chunks_exact_mut(k).zip(row).enumerate() {
            let c = column(i + 2);
            if a | b | c != 0 {
                let tone = luma_of(pixel) as u8;
                if a == span && b == span && c == span {
                    group.fill([tone, tone, tone, 255]);
                } else {
                    for (j, p) in group.iter_mut().enumerate() {
                        let (lo, hi) = if j < k / 2 { (a, b) } else { (b, c) };
                        let u = ((2 * j + 1 + k) % (2 * k)) as u16;
                        let weight = lo * (span - u) + hi * u;
                        let value = (u16::from(p[0]) * (full - weight)
                            + u16::from(tone) * weight
                            + full / 2)
                            / full;
                        *p = [value as u8, value as u8, value as u8, 255];
                    }
                }
            }
            (a, b) = (b, c);
        }
    }
}

/// Make the three channels equal: networks for gray pages differ by a hair among them.
fn level(row: &mut [[u8; 4]]) {
    for p in row {
        let sum = u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2]) + 1;
        let v = ((u32::from(sum) * 21_846) >> 16) as u8;
        *p = [v, v, v, 255];
    }
}

/// The colour of the page itself, enlarged softly. The eye does not see that colour is
/// less sharp than lightness; television has relied on it for seventy years.
struct Tint {
    /// Input column and share of the next one, for every output column.
    steps: Vec<(usize, usize, f32)>,
    factor: usize,
    left: usize,
    row: Vec<[f32; 3]>,
}
impl Tint {
    fn new(source: &Picture, across: Range<usize>, factor: usize) -> Self {
        let w = source.width() as usize;
        let steps: Vec<_> = across.map(|x| between(x, factor, w)).collect();
        let left = steps[0].0;
        let end = steps[steps.len() - 1].1 + 1;
        Self {
            steps,
            factor,
            left,
            row: vec![[0.; 3]; end - left],
        }
    }
    fn add(&mut self, source: &Picture, y: usize, out: &mut [[u8; 4]]) {
        let (w, h) = (source.width() as usize, source.height() as usize);
        let (upper, lower, share) = between(y, self.factor, h);
        let line = |y: usize| &source.quads()[y * w + self.left..];
        for ((dst, a), b) in self.row.iter_mut().zip(line(upper)).zip(line(lower)) {
            let (la, lb) = (luma_of(a), luma_of(b));
            for ch in 0..3 {
                let (a, b) = (i16::from(a[ch]) - la, i16::from(b[ch]) - lb);
                dst[ch] = f32::from(a) + f32::from(b - a) * share;
            }
        }
        for (dst, &(a, b, t)) in out.iter_mut().zip(&self.steps) {
            let (a, b) = (self.row[a - self.left], self.row[b - self.left]);
            for ch in 0..3 {
                let shade = a[ch] + (b[ch] - a[ch]) * t;
                dst[ch] = (f32::from(dst[ch]) + shade + 0.5) as u8;
            }
        }
    }
}
/// The two input pixels around an output pixel, and how close it is to the second.
fn between(at: usize, factor: usize, length: usize) -> (usize, usize, f32) {
    let position = ((at as f32 + 0.5) / factor as f32 - 0.5).clamp(0., (length - 1) as f32);
    let first = position as usize;
    (first, (first + 1).min(length - 1), position - first as f32)
}

/// Transparency, enlarged with a Catmull-Rom filter.
struct Alpha {
    steps: Vec<([usize; 4], [f32; 4])>,
    factor: usize,
    left: usize,
    row: Vec<f32>,
}
impl Alpha {
    fn new(source: &Picture, across: Range<usize>, factor: usize) -> Self {
        let w = source.width() as usize;
        let steps: Vec<_> = across.map(|x| cubic(x, factor, w)).collect();
        // Filter only the columns touched by this tile, including the two
        // outer taps of the cubic. A whole row here would cost once per tile.
        let left = steps[0].0[0];
        let end = steps[steps.len() - 1].0[3] + 1;
        Self {
            steps,
            factor,
            left,
            row: vec![0.; end - left],
        }
    }
    fn set(&mut self, source: &Picture, y: usize, out: &mut [[u8; 4]]) {
        let (w, h) = (source.width() as usize, source.height() as usize);
        let (rows, weights) = cubic(y, self.factor, h);
        self.row.fill(0.);
        for (from, weight) in rows.into_iter().zip(weights) {
            for (dst, p) in self
                .row
                .iter_mut()
                .zip(&source.quads()[from * w + self.left..])
            {
                *dst += f32::from(p[3]) * weight;
            }
        }
        for (dst, (columns, weights)) in out.iter_mut().zip(&self.steps) {
            let sum: f32 = columns
                .iter()
                .zip(weights)
                .map(|(&x, w)| self.row[x - self.left] * w)
                .sum();
            dst[3] = (sum + 0.5).clamp(0., 255.) as u8;
        }
    }
}
fn cubic(at: usize, factor: usize, length: usize) -> ([usize; 4], [f32; 4]) {
    let position = (at as f32 + 0.5) / factor as f32 - 0.5;
    let first = position.floor();
    let t = position - first;
    let limit = length as isize - 1;
    let columns = [-1, 0, 1, 2].map(|d| (first as isize + d).clamp(0, limit) as usize);
    let weights = [
        ((-0.5 * t + 1.) * t - 0.5) * t,
        (1.5 * t - 2.5) * t * t + 1.,
        ((-1.5 * t + 2.) * t + 0.5) * t,
        (0.5 * t - 0.5) * t * t,
    ];
    (columns, weights)
}

/// Transparent pixels often hide a colour that has nothing to do with the picture.
/// Give them the colour of the nearest visible one, or the network draws an outline.
pub(crate) fn bleed(picture: &Picture) -> Result<Picture> {
    if picture.is_opaque() || picture.quads().iter().all(|p| p[3] != 0) {
        return Ok(picture.clone());
    }
    let w = picture.width() as usize;
    let mut out = picture.pixels().clone();
    let pixels = Arc::make_mut(&mut out).as_chunks_mut::<4>().0;
    let mut seen = false;
    let copy_colors = |empty: &mut [[u8; 4]], from: &[[u8; 4]]| {
        for (dst, src) in empty.iter_mut().zip(from) {
            dst[..3].copy_from_slice(&src[..3]);
        }
    };
    for at in (0..pixels.len()).step_by(w) {
        let (above, rest) = pixels.split_at_mut(at);
        let line = &mut rest[..w];
        let mut previous: Option<usize> = None;
        for x in 0..w {
            if line[x][3] == 0 {
                continue;
            }
            let fill = previous.map_or(0, |p| p + 1)..x;
            for hole in fill {
                // Halfway between two visible pixels the colour changes sides.
                let from = match previous {
                    Some(p) if hole - p <= x - hole => p,
                    _ => x,
                };
                let [r, g, b, _] = line[from];
                line[hole] = [r, g, b, 0];
            }
            previous = Some(x);
        }
        match previous {
            Some(p) => {
                for hole in p + 1..w {
                    let [r, g, b, _] = line[p];
                    line[hole] = [r, g, b, 0];
                }
                // Leading empty rows need the first visible one. From then on
                // the row just above always has the right colours.
                if !seen {
                    for empty in above.chunks_exact_mut(w) {
                        copy_colors(empty, line);
                    }
                    seen = true;
                }
            }
            None if seen => copy_colors(line, &above[at - w..]),
            None => {}
        }
    }
    if !seen {
        pixels.fill([255, 255, 255, 0]);
    }
    Picture::new(
        picture.width(),
        picture.height(),
        out,
        false,
        !seen || picture.is_gray(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const MARGINS: Margins = Margins {
        border: 32,
        edge: 16,
    };

    fn page(w: u32, h: u32, opaque: bool) -> Picture {
        let mut raw = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let a = if opaque { 255 } else { (x + y) as u8 | 1 };
                raw.extend_from_slice(&[(x * 5) as u8, (y * 3) as u8, (x * y) as u8, a]);
            }
        }
        Picture::new(w, h, raw, opaque, false).unwrap()
    }
    /// A network that repeats every pixel.
    fn repeat(input: &Samples, side: usize, k: usize) -> Samples {
        let Samples::Half(v) = input else {
            unreachable!()
        };
        let mut out = Vec::with_capacity(v.len() * k * k);
        for plane in v.chunks_exact(side * side) {
            for y in 0..side * k {
                for x in 0..side * k {
                    out.push(plane[y / k * side + x / k]);
                }
            }
        }
        Samples::Half(out)
    }
    fn enlarge(
        page: &Picture,
        side: usize,
        k: usize,
        order: &[usize],
        band: usize,
    ) -> Vec<Picture> {
        let plan = Plan::new(page.width(), page.height(), side, MARGINS, k);
        let mut canvas = Canvas::new(page.clone(), plan.clone(), false, false, band, Arch::Span);
        let mut bands = Vec::new();
        let mut waiting: Vec<usize> = (0..plan.count()).collect();
        for step in order.iter().copied().chain(0..plan.count()) {
            if waiting.is_empty() {
                break;
            }
            let tile = waiting.swap_remove(step % waiting.len());
            let mut input = Samples::new(true, 3 * side * side);
            pack(page, &plan, tile, 3, false, &mut input).unwrap();
            bands.extend(canvas.merge(tile, &repeat(&input, side, k), 3).unwrap());
        }
        bands.sort_by_key(|(i, _)| *i);
        assert_eq!(canvas.finished(), canvas.tiles());
        bands.into_iter().map(|(_, p)| p).collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(400))]
        #[test]
        fn weights_sum_to_one(length in 1..6000usize, side in 12..64usize, at in 0..24_000usize, k in prop_oneof![Just(1usize), Just(2), Just(4)]) {
            let side = side * 16;
            let axis = Axis::new(length, side, MARGINS);
            let at = at % (length * k);
            let sum: f32 = (0..axis.count()).map(|i| axis.weight(i, at, k)).sum();
            prop_assert!((sum - 1.).abs() < 1e-5, "{sum}");
            // Exactly the tiles that reach a pixel have a weight there.
            for i in 0..axis.count() {
                let inside = axis.reach(i, k).contains(&at);
                prop_assert_eq!(axis.weight(i, at, k) > 0., inside);
                if axis.alone(i, k).contains(&at) {
                    prop_assert_eq!(axis.weight(i, at, k), 1.);
                }
            }
        }
        #[test]
        fn tiles_cover_the_page_with_margins(length in 1..9000usize, side in 12..64usize) {
            let side = side * 16;
            let axis = Axis::new(length, side, MARGINS);
            prop_assert_eq!((axis.cuts[0], *axis.cuts.last().unwrap()), (0, length));
            for (i, start) in axis.starts.iter().enumerate() {
                let end = start + side as isize;
                prop_assert!(axis.cuts[i] < axis.cuts[i + 1]);
                let border = |last: bool| if last { 0 } else { MARGINS.border as isize };
                prop_assert!(*start + border(i == 0) <= axis.cuts[i] as isize);
                prop_assert!(end - border(i + 1 == axis.count()) >= axis.cuts[i + 1] as isize);
            }
            prop_assert!(axis.count() == 1 || axis.starts.iter().all(|s| s % 16 == 0));
        }
        #[test]
        fn mirrored_positions_exist(at in -5000..5000isize, length in 1..900usize) {
            let i = mirror(at, length);
            prop_assert!(i < length);
            if (0..length as isize).contains(&at) { prop_assert_eq!(i as isize, at); }
        }
    }
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(12))]
        #[test]
        fn any_order_gives_the_same_page(w in 1..420u32, h in 1..420u32, order in proptest::collection::vec(any::<usize>(), 0..30)) {
            let page = page(w, h, true);
            let whole = enlarge(&page, 192, 2, &order, usize::MAX / 2);
            prop_assert_eq!(whole.len(), 1);
            for y in (0..h * 2).step_by(7) {
                for x in 0..w * 2 {
                    prop_assert_eq!(whole[0].pixel(x, y), page.pixel(x / 2, y / 2));
                }
            }
            let bands = enlarge(&page, 192, 2, &order, 256);
            let joined: Vec<u8> = bands.iter().flat_map(|b| b.pixels().iter().copied()).collect();
            prop_assert!(joined == whole[0].pixels()[..]);
        }
    }

    #[test]
    fn flat_paper_survives_seams_without_replacing_ink_or_dots() {
        let mut pixels = vec![[128, 128, 128, 255]; 128 * 128];
        for y in 0..128 {
            pixels[y * 128 + 32] = [0, 0, 0, 255];
            for x in 96..128 {
                if (x + y) % 2 == 0 {
                    pixels[y * 128 + x] = [126, 126, 126, 255];
                }
            }
        }
        let source = Picture::inspect(128, 128, pixels.as_flattened()).unwrap();
        for k in [2, 4] {
            let plan = Plan::new(
                128,
                128,
                96,
                Margins {
                    border: 16,
                    edge: 16,
                },
                k,
            );
            let mut canvas = Canvas::new(source.clone(), plan, true, false, 512, Arch::Esrgan);
            let mut result = Vec::new();
            for tile in [3, 0, 2, 1] {
                let output = Samples::Full(vec![1.; (96 * k).pow(2)]);
                result.extend(canvas.merge(tile, &output, 1).unwrap());
            }
            let page = &result[0].1;
            for x in [0, 12, 48, 63, 64, 65, 80] {
                for y in 0..page.height() {
                    assert_eq!(page.pixel(x * k as u32, y)[0], 128);
                }
            }
            for x in [32, 99, 100, 127] {
                assert_eq!(page.pixel(x * k as u32, 0)[0], 255);
            }
            // Both sides of the actual stroke retain the network's antialiasing.
            assert_eq!(page.pixel(32 * k as u32 - 1, 0)[0], 255);
            assert_eq!(page.pixel(33 * k as u32, 0)[0], 255);
        }
    }

    #[test]
    fn four_way_seams_fade_even_when_diagonals_arrive_first() {
        let source = Picture::solid(128, 128, [0, 0, 0, 255]).unwrap();
        let margins = Margins {
            border: 16,
            edge: 16,
        };
        let plan = Plan::new(128, 128, 96, margins, 4);
        let mut canvas = Canvas::new(source, plan, true, false, 512, Arch::Custom);
        let values = [0u8, 64, 128, 255];
        let mut bands = Vec::new();
        for tile in [3, 0, 2, 1] {
            let v = f32::from(values[tile]) / 255.;
            let output = Samples::Full(vec![v; 384 * 384]);
            bands.extend(canvas.merge(tile, &output, 1).unwrap());
        }
        let picture = &bands[0].1;
        // A 16-pixel fade at 4x is 64 pixels wide, centred on 256.
        let ramp = |at: u32| ((at as f32 + 0.5 - 224.) / 64.).clamp(0., 1.);
        for y in [0, 223, 224, 255, 256, 287, 288, 511] {
            for x in 0..512 {
                let (u, v) = (ramp(x), ramp(y));
                let expected = 64. * u * (1. - v) + (128. + 127. * u) * v;
                // The canvas rounds to a byte after each arrival.
                let actual = picture.pixel(x, y)[0];
                assert!(
                    actual.abs_diff(expected.round() as u8) <= 1,
                    "{x},{y}: {actual}"
                );
            }
        }
    }

    #[test]
    fn small_fixed_networks_cover_the_page_without_clipping_the_fade() {
        let margins = Margins {
            border: 48,
            edge: 48,
        };
        for side in [64, 80, 95, 96, 97, 111, 112, 113, 127, 128, 255] {
            for length in 1..=side * 3 {
                let axis = Axis::new(length, side, margins);
                for (i, &start) in axis.starts.iter().enumerate() {
                    let reach = axis.reach(i, 1);
                    assert!(reach.start < reach.end && reach.end <= length);
                    assert!(reach.start as isize >= start);
                    assert!(reach.end as isize <= start + side as isize);
                    if i != 0 {
                        let step = (start - axis.starts[i - 1]) as usize;
                        assert!(step >= ALIGN && step.is_multiple_of(ALIGN));
                        assert_eq!(axis.reach(i - 1, 1).end - reach.start, FADE);
                    }
                }
            }
        }
    }

    #[test]
    fn transparent_rows_borrow_colour_but_not_opacity() {
        let blank = [1, 2, 3, 0];
        let red = [210, 0, 0, 99];
        let blue = [0, 0, 205, 255];
        let mut pixels = [blank; 3 * 9];
        pixels[3 * 3 + 1] = red;
        pixels[3 * 6] = blue;
        let original = Picture::inspect(3, 9, pixels.as_flattened()).unwrap();
        let clean = bleed(&original).unwrap();
        for y in 0..9 {
            for x in 0..3 {
                let mut expected = if y < 6 { red } else { blue };
                expected[3] = original.pixel(x, y)[3];
                assert_eq!(clean.pixel(x, y), expected);
            }
        }
        assert_eq!(original.pixel(1, 0), blank);
    }

    #[test]
    fn tiled_tint_and_transparency_match_the_whole_row() {
        let source = page(411, 19, false);
        let enlarged = |side| {
            let plan = Plan::new(source.width(), source.height(), side, MARGINS, 2);
            let mut canvas =
                Canvas::new(source.clone(), plan.clone(), true, true, 999, Arch::Esrgan);
            let mut input = Samples::new(true, side * side);
            let mut bands = Vec::new();
            for tile in (0..plan.count()).rev() {
                pack(&source, &plan, tile, 1, true, &mut input).unwrap();
                bands.extend(canvas.merge(tile, &repeat(&input, side, 2), 1).unwrap());
            }
            bands.remove(0).1
        };
        let (tiled, whole) = (enlarged(192), enlarged(512));
        assert!(tiled == whole);
    }

    #[test]
    fn transparency_is_enlarged_on_its_own() {
        let mut raw = vec![0u8; 40 * 40 * 4];
        for (i, p) in raw.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            // Red on the left, invisible green on the right.
            *p = if i % 40 < 20 {
                [200, 0, 0, 255]
            } else {
                [0, 255, 0, 0]
            };
        }
        let page = Picture::new(40, 40, raw, false, false).unwrap();
        let clean = bleed(&page).unwrap();
        assert_eq!(clean.pixel(30, 9), [200, 0, 0, 0]);
        let out = enlarge(&clean, 192, 2, &[], usize::MAX / 2).remove(0);
        assert!(!out.is_opaque());
        assert_eq!(out.pixel(4, 4), [200, 0, 0, 255]);
        assert_eq!(out.pixel(76, 40)[3], 0);
        let edge = out.pixel(39, 40)[3];
        assert!((100..255).contains(&edge), "{edge}");
        let nothing = Picture::solid(9, 9, [3, 4, 5, 0]).unwrap();
        assert_eq!(bleed(&nothing).unwrap().pixel(1, 1), [255, 255, 255, 0]);
    }
    #[test]
    fn a_tinted_page_keeps_the_colour_of_its_paper() {
        let page = Picture::solid(64, 64, [230, 214, 180, 255]).unwrap();
        let plan = Plan::new(64, 64, 192, MARGINS, 2);
        let mut input = Samples::new(true, 3 * 192 * 192);
        pack(&page, &plan, 0, 3, true, &mut input).unwrap();
        for (tinted, expected) in [(true, [230, 214, 180, 255]), (false, [215, 215, 215, 255])] {
            let mut canvas =
                Canvas::new(page.clone(), plan.clone(), true, tinted, 999, Arch::Esrgan);
            let out = canvas
                .merge(0, &repeat(&input, 192, 2), 3)
                .unwrap()
                .remove(0)
                .1;
            assert_eq!(out.is_gray(), !tinted);
            for (a, b) in out.pixel(70, 70).into_iter().zip(expected) {
                assert!(a.abs_diff(b) <= 1, "{:?}", out.pixel(70, 70));
            }
        }
    }
    #[test]
    fn what_is_on_screen_comes_first() {
        let plan = Plan::new(800, 12_000, 512, MARGINS, 2);
        let all: Vec<usize> = (0..plan.count()).collect();
        assert_eq!(plan.next(&all, None), Some(0));
        let focus = Area::new(0, 6000, 800, 900);
        let first = plan.next(&all, Some(focus)).unwrap();
        let area = plan.area(first);
        assert!(area.y <= 12_000 && area.bottom() > 12_000, "{area:?}");
        assert_eq!(plan.next(&[], Some(focus)), None);
    }
    #[test]
    fn invalid_numbers_are_refused() {
        let page = page(50, 50, true);
        let plan = Plan::new(50, 50, 192, MARGINS, 2);
        let mut canvas = Canvas::new(page, plan, false, false, 999, Arch::Span);
        let mut out = vec![f16::from_f32(0.5); 3 * 384 * 384];
        out[7777] = f16::NAN;
        assert!(canvas.merge(0, &Samples::Half(out), 3).is_err());
        let mut out = vec![0.5f32; 3 * 384 * 384];
        out[7] = f32::INFINITY;
        assert!(canvas.merge(0, &Samples::Full(out), 3).is_err());
        assert!(canvas.merge(0, &Samples::Full(vec![0.; 9]), 3).is_err());
    }
}
