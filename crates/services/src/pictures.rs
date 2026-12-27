//! Pictures made for the interface out of covers and pages.
use crate::{App, reading::PageBytes};
use std::path::{Path, PathBuf};
use sumiya_core::{
    Context, Ctl, ErrorKind, MangaId, PageId, PageMark, Picture, Priority, Result, ensure,
};

/// The wash of colour behind the head of a title's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Backdrop {
    pub width: u32,
    pub height: u32,
    /// Colour of the page, `0xRRGGBB`: the wash fades into it.
    pub ground: u32,
    /// The faintest ink that has to stay readable on top.
    pub ink: u32,
}

fn to_linear(v: u8) -> f32 {
    let v = f32::from(v) / 255.;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
fn to_srgb(v: f32) -> f32 {
    let v = v.clamp(0., 1.);
    255. * if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}
fn split(rgb: u32) -> [f32; 3] {
    [16, 8, 0].map(|s| to_linear((rgb >> s & 255) as u8))
}
fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}
/// A small field of colours, blurred until no shape of the cover is left.
struct Wash {
    w: usize,
    h: usize,
    cells: Vec<[f32; 3]>,
}
impl Wash {
    fn new(cover: &Picture, aspect: f32) -> Self {
        let (w, h) = (48usize, ((48. / aspect).round() as usize).clamp(8, 96));
        let (cw, ch) = cover.size();
        // A band of the cover as wide as it is, from the upper part, where the faces are.
        let band = (cw as f32 / aspect).min(ch as f32);
        let top = (ch as f32 - band) * 0.3;
        let mut cells = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let (x0, x1) = (x * cw as usize / w, ((x + 1) * cw as usize).div_ceil(w));
                let y0 = (top + band * y as f32 / h as f32) as usize;
                let y1 = ((top + band * (y + 1) as f32 / h as f32).ceil() as usize).max(y0 + 1);
                let mut sum = [0f32; 3];
                let mut n = 0f32;
                for sy in y0..y1.min(ch as usize) {
                    for sx in x0..x1.min(cw as usize) {
                        let p = cover.pixel(sx as u32, sy as u32);
                        let a = f32::from(p[3]) / 255.;
                        for (s, v) in sum.iter_mut().zip(p) {
                            *s += to_linear(v) * a;
                        }
                        n += a;
                    }
                }
                cells.push(if n > 0. { sum.map(|v| v / n) } else { [0.2; 3] });
            }
        }
        let mut wash = Self { w, h, cells };
        for _ in 0..3 {
            wash.blur(4, true);
            wash.blur(4, false);
        }
        // Blurring mixes every cover towards grey: give the colours their strength back.
        for cell in &mut wash.cells {
            let l = luminance(*cell);
            *cell = cell.map(|v| (l + (v - l) * 1.7).max(0.));
        }
        wash
    }
    fn blur(&mut self, radius: isize, across: bool) {
        let (w, h) = (self.w as isize, self.h as isize);
        let source = self.cells.clone();
        for y in 0..h {
            for x in 0..w {
                let mut sum = [0f32; 3];
                for d in -radius..=radius {
                    let (sx, sy) = if across { (x + d, y) } else { (x, y + d) };
                    let cell = source[(sy.clamp(0, h - 1) * w + sx.clamp(0, w - 1)) as usize];
                    for (s, v) in sum.iter_mut().zip(cell) {
                        *s += v;
                    }
                }
                self.cells[(y * w + x) as usize] = sum.map(|v| v / (2 * radius + 1) as f32);
            }
        }
    }
    /// Between the cells the colour turns smoothly. `u` and `v` go from 0 to 1.
    fn at(&self, u: f32, v: f32) -> [f32; 3] {
        let place = |t: f32, n: usize| {
            let t = (t * n as f32 - 0.5).clamp(0., n as f32 - 1.);
            let i = (t as usize).min(n - 2);
            let f = t - i as f32;
            (i, f * f * (3. - 2. * f))
        };
        let ((x, fx), (y, fy)) = (place(u, self.w), place(v, self.h));
        let cell = |x: usize, y: usize| self.cells[y * self.w + x];
        let mix =
            |a: [f32; 3], b: [f32; 3], t: f32| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
        mix(
            mix(cell(x, y), cell(x + 1, y), fx),
            mix(cell(x, y + 1), cell(x + 1, y + 1), fx),
            fy,
        )
    }
}

/// Paint the backdrop of a cover. Text in `look.ink` keeps a contrast of 4.5 anywhere.
pub(crate) fn backdrop(cover: &Picture, look: Backdrop) -> Result<Picture> {
    let (w, h) = (look.width, look.height);
    ensure!(
        (16..=4096).contains(&w) && (16..=4096).contains(&h),
        Invalid,
        "backdrop of {w}×{h}"
    );
    let wash = Wash::new(cover, w as f32 / h as f32);
    let ground = split(look.ground);
    let ink = luminance(split(look.ink));
    let below = luminance(ground);
    let dark = below < ink;
    // On paper a dark cover would only leave dirt: its hue is what counts there.
    let pastel = |c: [f32; 3]| {
        let most = c.iter().copied().fold(0.02, f32::max);
        c.map(|v| 0.5 + 0.5 * v / most)
    };
    // The brightest, or the darkest, the ground may become under that ink.
    let limit = if dark {
        ((ink + 0.05) / 4.5 - 0.05).max(below)
    } else {
        // Paper turns dirty long before it turns dark.
        ((ink + 0.05) * 6. - 0.05).min(below)
    };
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    let mut noise = 0x9e37_79b9u32;
    for y in 0..h {
        let v = (y as f32 + 0.5) / h as f32;
        // Strongest at the top, gone at the bottom.
        let fade = ((1. - v) / 0.9).clamp(0., 1.);
        let strength = if dark { 0.72 } else { 0.55 } * fade * fade * (3. - 2. * fade);
        for x in 0..w {
            let color = wash.at((x as f32 + 0.5) / w as f32, v);
            let color = if dark { color } else { pastel(color) };
            let mut mixed: [f32; 3] =
                std::array::from_fn(|i| ground[i] + (color[i] - ground[i]) * strength);
            // Bright covers are held back more and more as they near the limit: a plain
            // stop there would draw a line across the wash.
            let (far, most) = (luminance(mixed) - below, limit - below);
            if far.signum() == most.signum() && far != 0. {
                let t = most / (most.abs() + far.abs()) * far.signum();
                mixed = std::array::from_fn(|i| (ground[i] + (mixed[i] - ground[i]) * t).max(0.));
            }
            for v in mixed {
                // Steps between neighbouring greys would show on so soft a slope.
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                let jitter = (noise >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
                out.push((to_srgb(v) + jitter).round().clamp(0., 255.) as u8);
            }
            out.push(255);
        }
    }
    Picture::inspect(w, h, out)
}

impl App {
    pub async fn backdrop(&self, id: MangaId, look: Backdrop, ctl: &Ctl) -> Result<Picture> {
        let cover = self.cover(id, 96, ctl).await?;
        self.exec().cpu(ctl, move || backdrop(&cover, look)).await
    }

    /// A page made small: `side` pixels along its longer side.
    pub async fn page_thumbnail(&self, page: PageId, side: u32, ctl: &Ctl) -> Result<Picture> {
        let bytes = self.bytes(page, ctl).await?;
        self.exec()
            .cpu(ctl, move || sumiya_reader::decode_scaled(&bytes, side))
            .await
    }
    /// A whole page as it is stored, to copy it or to make a cover of it.
    pub async fn page_bytes(&self, page: PageId) -> Result<Vec<u8>> {
        Ok(self
            .bytes(page, &Ctl::new(Priority::Visible))
            .await?
            .to_vec())
    }

    /// Write marked pages into a folder, as they are stored. Nothing there is replaced.
    pub async fn export_marks(&self, marks: Vec<PageMark>, folder: PathBuf) -> Result<u32> {
        let ctl = Ctl::new(Priority::Adjacent);
        let mut count = 0;
        for mark in marks {
            let bytes = self
                .bytes(PageId::new(mark.chapter, mark.page), &ctl)
                .await?;
            let folder = folder.clone();
            self.exec()
                .disk(&ctl, move || {
                    let kind = sumiya_reader::ImageFormat::sniff(&bytes)
                        .map_or("img", sumiya_reader::ImageFormat::extension);
                    let name = format!(
                        "{} - {} - {:03}",
                        mark.manga_title,
                        mark.chapter_title,
                        mark.page + 1
                    );
                    write_new(
                        &folder,
                        &sumiya_downloads::clean_component(&name),
                        kind,
                        &bytes,
                    )
                })
                .await?;
            count += 1;
        }
        Ok(count)
    }
}
/// `name.jpg`, or `name (2).jpg` when that exists.
fn write_new(folder: &Path, name: &str, extension: &str, bytes: &[u8]) -> Result<PathBuf> {
    use std::io::Write;
    for n in 1..10_000 {
        let file = if n == 1 {
            format!("{name}.{extension}")
        } else {
            format!("{name} ({n}).{extension}")
        };
        let path = folder.join(file);
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                file.write_all(bytes)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).or_kind(ErrorKind::Storage, "writing a page"),
        }
    }
    Err(sumiya_core::Error::new(
        ErrorKind::Conflict,
        "too many files with one name",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn contrast(a: f32, b: f32) -> f32 {
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]
        #[test]
        fn text_stays_readable_on_any_cover(rgb: [u8; 3], other: [u8; 3]) {
            let cover = Picture::inspect(40, 60, (0..2400).flat_map(|i| {
                let c = if i % 40 < 20 { rgb } else { other };
                [c[0], c[1], c[2], 255]
            }).collect::<Vec<u8>>()).unwrap();
            for (ground, ink) in [(0x151829, 0xa7acc8), (0xf5f5f1, 0x4b5078), (0, 0xa7acc8)] {
                let look = Backdrop { width: 160, height: 40, ground, ink };
                let picture = backdrop(&cover, look).unwrap();
                let ink = luminance(split(ink));
                for p in picture.quads() {
                    let l = luminance([to_linear(p[0]), to_linear(p[1]), to_linear(p[2])]);
                    prop_assert!(contrast(l, ink) >= 4.2, "{p:?} on {ground:06x}");
                }
                // It ends in the colour of the page.
                let last = picture.pixel(80, 39);
                for (v, s) in last.iter().zip([16, 8, 0]) {
                    prop_assert!(v.abs_diff((ground >> s & 255) as u8) <= 2);
                }
            }
        }
    }
    #[test]
    fn exported_files_replace_nothing() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..3u8 {
            write_new(dir.path(), "Page", "png", &[n]).unwrap();
        }
        let read = |name: &str| std::fs::read(dir.path().join(name)).unwrap();
        assert_eq!(
            (read("Page.png"), read("Page (2).png"), read("Page (3).png")),
            (vec![0], vec![1], vec![2])
        );
    }
}
