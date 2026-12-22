//! A profile, the card, and pages drawn with known text.
#![allow(dead_code)]
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use sumiya_ai::{Ai, located};
use sumiya_core::{Paths, Picture, Settings};
use sumiya_database::Database;
use sumiya_exec::{Exec, ExecConfig};
use sumiya_inference::{Engine, OrtRuntime};
use ttf_parser::{Face, OutlineBuilder};

pub fn runtime() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../runtime")
}
pub fn libraries() -> OrtRuntime {
    let mut all = OrtRuntime::in_folder(&runtime());
    // `SUMIYA_TEST_BUILD=nvidia` stands for a computer without the DirectML part.
    if std::env::var("SUMIYA_TEST_BUILD").is_ok_and(|v| v == "nvidia") {
        all.directml = None;
    }
    all
}
pub struct Bench {
    pub exec: Exec,
    pub engine: Engine,
    pub ai: Ai,
    pub folder: tempfile::TempDir,
}
impl Bench {
    pub fn new(settings: Settings) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::single(folder.path());
        let exec = Exec::new(ExecConfig::default()).unwrap();
        let db = Database::open(&paths.database()).unwrap();
        let engine = Engine::new(exec.clone(), db.clone(), &paths, libraries()).unwrap();
        let settings = Arc::new(settings);
        let current = Arc::new(move || settings.clone());
        let ai = Ai::new(
            exec.clone(),
            db,
            &paths,
            Some(engine.clone()),
            current,
            located(&runtime()),
        );
        Self {
            exec,
            engine,
            ai,
            folder,
        }
    }
}
impl Drop for Bench {
    fn drop(&mut self) {
        self.exec.shutdown(Duration::from_secs(20));
    }
}

/// Outlines as straight pieces.
#[derive(Default)]
struct Pieces {
    at: (f32, f32),
    start: (f32, f32),
    all: Vec<[(f32, f32); 2]>,
}
impl Pieces {
    fn to(&mut self, p: (f32, f32)) {
        self.all.push([self.at, p]);
        self.at = p;
    }
}
impl OutlineBuilder for Pieces {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = (x, y);
        self.start = (x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.to((x, y));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.curve_to(
            self.at.0 + (x1 - self.at.0) * 2. / 3.,
            self.at.1 + (y1 - self.at.1) * 2. / 3.,
            x + (x1 - x) * 2. / 3.,
            y + (y1 - y) * 2. / 3.,
            x,
            y,
        );
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (x0, y0) = self.at;
        for i in 1..=6 {
            let t = i as f32 / 6.;
            let mix = |a: f32, b: f32, c: f32, d: f32| {
                let u = 1. - t;
                a * u * u * u + 3. * b * u * u * t + 3. * c * u * t * t + d * t * t * t
            };
            self.to((mix(x0, x1, x2, x), mix(y0, y1, y2, y)));
        }
    }
    fn close(&mut self) {
        self.to(self.start);
    }
}

/// Gray, one byte per pixel.
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub pixels: Vec<u8>,
}
impl Canvas {
    pub fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            pixels: vec![255; w * h],
        }
    }
    fn letter(&mut self, face: &Face<'_>, c: char, size: f32, x: f32, y: f32, lying: bool) {
        let Some(glyph) = face.glyph_index(c) else {
            return;
        };
        let mut pieces = Pieces::default();
        if face.outline_glyph(glyph, &mut pieces).is_none() {
            return;
        }
        let scale = size / f32::from(face.units_per_em());
        let base =
            f32::from(face.ascender()) / f32::from(face.ascender() - face.descender()) * size;
        let place = |(gx, gy): (f32, f32)| {
            let (px, py) = (gx * scale, base - gy * scale);
            if lying {
                (x + size - py, y + px)
            } else {
                (x + px, y + py)
            }
        };
        let lines: Vec<[(f32, f32); 2]> = pieces
            .all
            .iter()
            .map(|[a, b]| [place(*a), place(*b)])
            .collect();
        const FINE: usize = 4;
        let from = lines
            .iter()
            .flatten()
            .map(|p| p.1)
            .fold(f32::MAX, f32::min)
            .max(0.) as usize;
        let to =
            (lines.iter().flatten().map(|p| p.1).fold(0., f32::max) as usize + 1).min(self.h - 1);
        for row in from..=to {
            let mut cover = vec![0u16; self.w];
            for sub in 0..FINE {
                let sy = row as f32 + (sub as f32 + 0.5) / FINE as f32;
                let mut cuts: Vec<(f32, i32)> = lines
                    .iter()
                    .filter(|[a, b]| (a.1 <= sy) != (b.1 <= sy))
                    .map(|[a, b]| {
                        (
                            a.0 + (sy - a.1) / (b.1 - a.1) * (b.0 - a.0),
                            if a.1 < b.1 { 1 } else { -1 },
                        )
                    })
                    .collect();
                cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut turns = 0;
                for pair in cuts.windows(2) {
                    turns += pair[0].1;
                    if turns != 0 {
                        let (a, b) = (
                            (pair[0].0 * 4.).max(0.) as usize,
                            (pair[1].0 * 4.).max(0.) as usize,
                        );
                        (a..b.min(self.w * 4)).for_each(|i| cover[i / 4] += 1);
                    }
                }
            }
            for (x, c) in cover.iter().enumerate().filter(|(_, c)| **c > 0) {
                let p = &mut self.pixels[row * self.w + x];
                *p = p.saturating_sub((c * 255 / 16).min(255) as u8);
            }
        }
    }
    pub fn balloon(&mut self, cx: f32, cy: f32, rx: f32, ry: f32) {
        for y in 0..self.h {
            for x in 0..self.w {
                let d = ((x as f32 - cx) / rx).powi(2) + ((y as f32 - cy) / ry).powi(2);
                if d < 1. {
                    self.pixels[y * self.w + x] = if d > 0.95 { 0 } else { 255 };
                }
            }
        }
    }
    fn tone(&mut self, x0: usize, y0: usize, w: usize, h: usize) {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                if (x % 8 < 4) ^ (y % 8 < 4) && (x % 4 < 3) {
                    self.pixels[y * self.w + x] = 60;
                }
            }
        }
    }
    fn frame(&mut self, x0: usize, y0: usize, w: usize, h: usize) {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                if x < x0 + 5 || y < y0 + 5 || x >= x0 + w - 5 || y >= y0 + h - 5 {
                    self.pixels[y * self.w + x] = 0;
                }
            }
        }
    }
    pub fn picture(&self) -> Picture {
        let raw: Vec<u8> = self.pixels.iter().flat_map(|p| [*p, *p, *p, 255]).collect();
        Picture::inspect(self.w as u32, self.h as u32, raw).unwrap()
    }
}

/// Small readings: which letter of the text they start at, how many letters they cover,
/// and what they say.
pub type RubyMark = (usize, usize, &'static str);

pub fn has_font(name: &str) -> bool {
    std::panic::catch_unwind(|| font_file(name, 0)).is_ok()
}
/// A font of Windows, or the one of Noto that comes closest: `noto-fonts-cjk` or the like
/// has to be installed.
fn font_file(name: &str, index: u32) -> (Vec<u8>, u32) {
    if cfg!(windows) {
        let path = Path::new("C:/Windows/Fonts").join(name);
        return (std::fs::read(path).unwrap(), index);
    }
    let family = match name {
        "YuGothB.ttc" => "Noto Sans CJK JP:bold",
        "YuGothM.ttc" => "Noto Sans CJK JP:medium",
        "msgothic.ttc" => "Noto Serif CJK JP",
        "msyh.ttc" => "Noto Sans CJK SC",
        "simsun.ttc" => "Noto Serif CJK SC",
        "msjh.ttc" => "Noto Sans CJK TC",
        "malgun.ttf" => "Noto Sans CJK KR",
        _ => "Noto Sans:semibold",
    };
    let found = std::process::Command::new("fc-match")
        .args(["-f", "%{file}\n%{index}\n%{family}", family])
        .output()
        .unwrap();
    let found = String::from_utf8(found.stdout).unwrap();
    let mut found = found.lines();
    let (file, index) = (found.next().unwrap(), found.next().unwrap());
    let wanted = family.split(':').next().unwrap();
    assert!(
        found.next().is_some_and(|got| got.contains(wanted)),
        "{wanted} is not installed"
    );
    (std::fs::read(file).unwrap(), index.parse().unwrap())
}

/// A page of two by three panels, a balloon in each. Vertical text goes from right to
/// left. Texts come in reading order.
pub fn page(
    texts: &[(&str, &[RubyMark])],
    font: &str,
    index: u32,
    vertical: bool,
    size: f32,
) -> Canvas {
    let (data, index) = font_file(font, index);
    let face = Face::parse(&data, index).unwrap();
    let mut canvas = Canvas::new(1100, 1600);
    for (i, (text, ruby)) in texts.iter().take(6).enumerate() {
        let (row, column) = (i / 2, i % 2);
        let column = if vertical { 1 - column } else { column };
        let (x0, y0) = (30 + column * 530, 30 + row * 520);
        if i % 3 == 1 {
            canvas.tone(x0, y0, 510, 490);
        }
        canvas.frame(x0, y0, 510, 490);
        let (cx, cy) = (x0 as f32 + 255., y0 as f32 + 245.);
        let letters: Vec<char> = text.chars().collect();
        if vertical {
            // A mark never begins a line, as in print.
            let mut lines: Vec<&[char]> = Vec::new();
            let mut rest = &letters[..];
            while !rest.is_empty() {
                let mut end = rest.len().min(7);
                while rest.get(end).is_some_and(|c| "、。！？…".contains(*c)) {
                    end += 1;
                }
                let (line, after) = rest.split_at(end);
                lines.push(line);
                rest = after;
            }
            let step = size * 1.7;
            canvas.balloon(
                cx,
                cy,
                step * lines.len() as f32 * 0.75 + 30.,
                size * 5.2 + 20.,
            );
            for (l, line) in lines.iter().enumerate() {
                let x = cx + step * (lines.len() as f32 / 2. - l as f32) - step + 6.;
                let top = cy - size * 3.5;
                for (n, c) in line.iter().enumerate() {
                    let y = top + n as f32 * size;
                    match c {
                        'ー' | '…' => canvas.letter(&face, *c, size, x, y, true),
                        '、' | '。' => {
                            canvas.letter(&face, *c, size, x + size * 0.6, y - size * 0.6, false)
                        }
                        _ => canvas.letter(&face, *c, size, x, y, false),
                    }
                }
                for (start, count, reading) in ruby.iter().filter(|r| r.0 / 7 == l) {
                    let small = size * 0.44;
                    let middle = top + (start % 7) as f32 * size + *count as f32 * size / 2.;
                    let from = middle - reading.chars().count() as f32 * small / 2.;
                    for (n, c) in reading.chars().enumerate() {
                        canvas.letter(
                            &face,
                            c,
                            small,
                            x + size * 1.03,
                            from + n as f32 * small,
                            false,
                        );
                    }
                }
            }
        } else {
            let width = |t: &str| -> f32 {
                let one = |c| {
                    face.glyph_index(c)
                        .and_then(|g| face.glyph_hor_advance(g))
                        .unwrap_or(0)
                };
                t.chars().map(|c| f32::from(one(c))).sum::<f32>() * size
                    / f32::from(face.units_per_em())
            };
            let mut lines: Vec<String> = vec![String::new()];
            for word in text.split_inclusive(|c: char| {
                c == ' ' || !c.is_ascii() && !('가'..='힣').contains(&c) && !c.is_alphabetic()
            }) {
                let now = lines.last_mut().unwrap();
                if !now.is_empty() && width(&format!("{now}{word}")) > 300. {
                    lines.push(word.to_owned());
                } else {
                    now.push_str(word);
                }
            }
            canvas.balloon(cx, cy, 225., size * 0.95 * lines.len() as f32 + 45.);
            for (l, line) in lines.iter().enumerate() {
                let line = line.trim();
                let mut x = cx - width(line) / 2.;
                let y = cy + size * 1.25 * (l as f32 - lines.len() as f32 / 2.);
                for c in line.chars() {
                    canvas.letter(&face, c, size, x, y, false);
                    x += width(&c.to_string());
                }
            }
        }
    }
    canvas
}

/// Letters that differ, of all there are. Spaces and the shape of marks do not count.
pub fn differences(found: &str, right: &str) -> (usize, usize) {
    let plain = |t: &str| -> Vec<char> {
        let t = sumiya_core::text::fold(t).replace('…', "...");
        t.chars().filter(|c| !c.is_whitespace()).collect()
    };
    let (a, b) = (plain(found), plain(right));
    let (a, b): (String, String) = (a.into_iter().collect(), b.into_iter().collect());
    (sumiya_core::text::edit_distance(&a, &b), b.chars().count())
}
