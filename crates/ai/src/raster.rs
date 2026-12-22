//! Pixels on their way into a network.
use crate::geometry::{Leaning, Rect};
use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer, images::Image, images::ImageRef,
};
use half::f16;
use sumiya_core::{Context, ErrorKind, Picture, Result};

/// Three colours in eight bits, rows top first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Transparent parts of a page show paper.
fn over_white(p: &[u8; 4]) -> [u8; 3] {
    if p[3] == 255 {
        return [p[0], p[1], p[2]];
    }
    let a = u32::from(p[3]);
    [0, 1, 2].map(|i| ((u32::from(p[i]) * a + 255 * (255 - a) + 127) / 255) as u8)
}

impl Rgb {
    pub fn of(picture: &Picture) -> Self {
        Self {
            width: picture.width(),
            height: picture.height(),
            pixels: picture.quads().iter().flat_map(over_white).collect(),
        }
    }
    pub fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let i = (y as usize * self.width as usize + x as usize) * 3;
        [self.pixels[i], self.pixels[i + 1], self.pixels[i + 2]]
    }
    pub fn crop(&self, area: Rect) -> Self {
        let area = area.clipped(self.width, self.height);
        let x0 = (area.x.floor() as u32).min(self.width - 1);
        let y0 = (area.y.floor() as u32).min(self.height - 1);
        let x1 = (area.right().ceil() as u32).clamp(x0 + 1, self.width);
        let y1 = (area.bottom().ceil() as u32).clamp(y0 + 1, self.height);
        let mut pixels = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 3) as usize);
        for y in y0..y1 {
            let row = y as usize * self.width as usize * 3;
            pixels.extend_from_slice(&self.pixels[row + x0 as usize * 3..row + x1 as usize * 3]);
        }
        Self {
            width: x1 - x0,
            height: y1 - y0,
            pixels,
        }
    }
    /// The inside of a leaning rectangle, set straight.
    pub fn straight(&self, area: &Leaning) -> Self {
        if area.is_upright() {
            return self.crop(area.bounds());
        }
        let width = (area.half.0 * 2.).ceil().max(1.) as u32;
        let height = (area.half.1 * 2.).ceil().max(1.) as u32;
        let (ux, uy) = area.along;
        let mut pixels = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                let s = x as f32 + 0.5 - area.half.0;
                let t = y as f32 + 0.5 - area.half.1;
                let px = area.center.0 + s * ux - t * uy - 0.5;
                let py = area.center.1 + s * uy + t * ux - 0.5;
                pixels.extend(self.between(px, py));
            }
        }
        Self {
            width,
            height,
            pixels,
        }
    }
    fn between(&self, x: f32, y: f32) -> [u8; 3] {
        let x = x.clamp(0., self.width as f32 - 1.);
        let y = y.clamp(0., self.height as f32 - 1.);
        let (x0, y0) = (x as u32, y as u32);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let (a, b, c, d) = (
            self.at(x0, y0),
            self.at(x1, y0),
            self.at(x0, y1),
            self.at(x1, y1),
        );
        [0, 1, 2].map(|i| {
            let mix = |p: u8, q: u8| f32::from(p) * (1. - fx) + f32::from(q) * fx;
            (mix(a[i], b[i]) * (1. - fy) + mix(c[i], d[i]) * fy).round() as u8
        })
    }
    /// A quarter turn to the left: what was on top comes to the left.
    pub fn turned(&self) -> Self {
        let (w, h) = (self.width, self.height);
        let mut pixels = Vec::with_capacity(self.pixels.len());
        for y in 0..w {
            for x in 0..h {
                pixels.extend(self.at(w - 1 - y, x));
            }
        }
        Self {
            width: h,
            height: w,
            pixels,
        }
    }
    pub fn resized(&self, width: u32, height: u32) -> Result<Self> {
        if (width, height) == (self.width, self.height) {
            return Ok(self.clone());
        }
        let from = ImageRef::new(self.width, self.height, &self.pixels, PixelType::U8x3)
            .or_kind(ErrorKind::Internal, "picture")?;
        let mut to = Image::new(width, height, PixelType::U8x3);
        let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear));
        Resizer::new()
            .resize(&from, &mut to, &options)
            .or_kind(ErrorKind::Internal, "resizing")?;
        Ok(Self {
            width,
            height,
            pixels: to.into_vec(),
        })
    }
}

/// How a network wants its colours.
#[derive(Clone, Copy, Debug)]
pub struct Colours {
    pub mean: [f32; 3],
    pub spread: [f32; 3],
    /// Blue first.
    pub reversed: bool,
}
impl Colours {
    /// The averages of the photographs most networks were trained on.
    pub const PHOTO: Self = Self {
        mean: [0.485, 0.456, 0.406],
        spread: [0.229, 0.224, 0.225],
        reversed: false,
    };
    pub const PLAIN: Self = Self {
        mean: [0.; 3],
        spread: [1.; 3],
        reversed: false,
    };
    pub const CENTRED: Self = Self {
        mean: [0.5; 3],
        spread: [0.5; 3],
        reversed: true,
    };
    #[must_use]
    pub const fn blue_first(mut self) -> Self {
        self.reversed = true;
        self
    }
    /// Write a picture into the top left of three planes of `width` by `height`.
    pub fn fill<T: Copy>(
        &self,
        picture: &Rgb,
        planes: &mut [T],
        width: usize,
        height: usize,
        as_number: fn(f32) -> T,
    ) {
        for channel in 0..3 {
            let source = if self.reversed { 2 - channel } else { channel };
            let table: Vec<T> = (0..=255u8)
                .map(|v| {
                    as_number((f32::from(v) / 255. - self.mean[channel]) / self.spread[channel])
                })
                .collect();
            let plane = &mut planes[channel * width * height..(channel + 1) * width * height];
            let rows = picture.pixels.chunks_exact(picture.width as usize * 3);
            for (to, from) in plane.chunks_exact_mut(width).zip(rows) {
                for (t, f) in to.iter_mut().zip(from.as_chunks::<3>().0) {
                    *t = table[usize::from(f[source])];
                }
            }
        }
    }
}
pub fn half(v: f32) -> f16 {
    f16::from_f32(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Rgb {
        Rgb {
            width: 3,
            height: 2,
            pixels: (0..18).collect(),
        }
    }
    #[test]
    fn turning_and_cutting() {
        let t = sample().turned();
        assert_eq!((t.width, t.height), (2, 3));
        // The right column becomes the top row.
        assert_eq!((t.at(0, 0), t.at(1, 0)), ([6, 7, 8], [15, 16, 17]));
        assert_eq!(t.at(0, 2), [0, 1, 2]);
        let c = sample().crop(Rect::new(1., 1., 50., 50.));
        assert_eq!((c.width, c.height, c.at(0, 0)), (2, 1, [12, 13, 14]));
        assert_eq!(sample().crop(Rect::new(90., 90., 1., 1.)).pixels.len(), 3);
        assert_eq!(over_white(&[0, 0, 0, 0]), [255; 3]);
    }
    #[test]
    fn planes_and_order() {
        let mut planes = vec![9f32; 3 * 4 * 2];
        Colours::PLAIN
            .blue_first()
            .fill(&sample(), &mut planes, 4, 2, |v| v * 255.);
        assert_eq!(&planes[..4], [2., 5., 8., 9.]);
        assert_eq!(planes[16], 0.);
    }
    #[test]
    fn a_leaning_cut_keeps_what_is_there() {
        let mut page = Rgb {
            width: 60,
            height: 60,
            pixels: vec![255; 60 * 60 * 3],
        };
        for i in 10..50 {
            for d in 0..3 {
                let at = ((i + d) * 60 + i) * 3;
                page.pixels[at..at + 3].fill(0);
            }
        }
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let cut = page.straight(&Leaning {
            center: (30., 31.),
            half: (20., 4.),
            along: (half, half),
        });
        assert_eq!((cut.width, cut.height), (40, 8));
        assert!(cut.at(20, 4)[0] < 80 && cut.at(20, 0)[0] > 200);
    }
}
