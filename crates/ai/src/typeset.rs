//! Writing a translation where the text was.
use crate::{
    clean::{Ground, thickness},
    fonts::Font,
    geometry::Rect,
    language::Language,
    raster::Rgb,
    read::Region,
};
use hypher::Lang;

/// Distance between two lines, in font sizes.
const LEADING: f32 = 1.16;
/// Lines are found with some paper around them.
const LETTERS: f32 = 0.76;
/// Smallest letters worth printing, in pixels of a page 1600 pixels high.
const SMALLEST: f32 = 11.;

#[derive(Clone, Debug, PartialEq)]
pub struct LetterLine {
    pub text: String,
    /// Left end and top of the line.
    pub x: f32,
    pub y: f32,
    pub width: f32,
}
/// A text ready to be drawn, in pixels of the original picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Lettering {
    pub region: i64,
    pub font: String,
    pub size: f32,
    pub line_height: f32,
    pub colour: [u8; 3],
    /// Drawn around the letters where the background is not plain.
    pub outline: Option<[u8; 3]>,
    pub lines: Vec<LetterLine>,
    /// The text did not fit even with the smallest letters.
    pub crowded: bool,
}

/// Room for a text: left and right end of every row of pixels from `top` on.
#[derive(Clone, Debug, PartialEq)]
pub struct Room {
    pub top: f32,
    pub rows: Vec<(f32, f32)>,
}
impl Room {
    pub fn rectangle(r: Rect) -> Self {
        Self {
            top: r.y,
            rows: vec![(r.x, r.right()); r.h.max(1.) as usize],
        }
    }
    fn ellipse(r: Rect) -> Self {
        let rows = (0..r.h.max(1.) as usize)
            .map(|i| {
                let t = (i as f32 + 0.5) / r.h * 2. - 1.;
                let half = r.w / 2. * (1. - t * t).max(0.).sqrt();
                (r.x + r.w / 2. - half, r.x + r.w / 2. + half)
            })
            .collect();
        Self { top: r.y, rows }
    }
    fn bottom(&self) -> f32 {
        self.top + self.rows.len() as f32
    }
    /// Half the width around `middle` free over the whole height of a line.
    fn half(&self, middle: f32, from: f32, to: f32) -> f32 {
        if from < self.top || to > self.bottom() {
            return 0.;
        }
        let first = (from - self.top) as usize;
        let last = ((to - self.top).ceil() as usize).min(self.rows.len());
        self.rows[first.min(last)..last]
            .iter()
            .map(|(l, r)| (middle - l).min(r - middle))
            .fold(f32::MAX, f32::min)
    }
    fn center(&self) -> (f32, f32) {
        let mut sum = (0., 0., 0.);
        for (i, (l, r)) in self.rows.iter().enumerate() {
            let w = (r - l).max(0.);
            sum.0 += (l + r) / 2. * w;
            sum.1 += (self.top + i as f32 + 0.5) * w;
            sum.2 += w;
        }
        if sum.2 > 0. {
            (sum.0 / sum.2, sum.1 / sum.2)
        } else {
            (0., self.top)
        }
    }

    /// The inside of the balloon around a region: the paper that can be reached from the
    /// text without crossing a line.
    pub fn of(page: &Rgb, region: &Region, ground: &Ground) -> Self {
        let size = thickness(region);
        let fallback = || match region.balloon {
            Some(b) => {
                let inner = Self::ellipse(Rect::new(
                    b.x + b.w * 0.05,
                    b.y + b.h * 0.05,
                    b.w * 0.9,
                    b.h * 0.9,
                ));
                // Boxes and odd shapes: never less than what the text itself took.
                Self {
                    rows: inner
                        .rows
                        .iter()
                        .enumerate()
                        .map(|(i, (l, r))| {
                            let y = inner.top + i as f32;
                            let own = y >= region.area.y && y < region.area.bottom();
                            if own {
                                (l.min(region.area.x), r.max(region.area.right()))
                            } else {
                                (*l, *r)
                            }
                        })
                        .collect(),
                    top: inner.top,
                }
            }
            None => Self::rectangle(
                region
                    .area
                    .grown(size * 0.3)
                    .clipped(page.width, page.height),
            ),
        };
        if !ground.flat {
            return fallback();
        }
        let limit = region
            .balloon
            .map_or(region.area.grown(size * 1.4), |b| {
                b.grown(2.).joined(&region.area)
            })
            .clipped(page.width, page.height);
        let (x0, y0) = (limit.x as u32, limit.y as u32);
        let (w, h) = (
            (limit.right() as u32).saturating_sub(x0) as usize,
            (limit.bottom() as u32).saturating_sub(y0) as usize,
        );
        if w < 4 || h < 4 {
            return fallback();
        }
        let paper: Vec<bool> = (0..w * h)
            .map(|i| {
                let (x, y) = (x0 + (i % w) as u32, y0 + (i / w) as u32);
                let (gx, gy) = (x as f32 - ground.area.x, y as f32 - ground.area.y);
                let gone = gx >= 0.
                    && gy >= 0.
                    && gx < ground.area.w
                    && gy < ground.area.h
                    && ground.mask[gy as usize * ground.area.w as usize + gx as usize];
                gone || page
                    .at(x, y)
                    .iter()
                    .zip(ground.colour)
                    .all(|(a, b)| a.abs_diff(b) < 48)
            })
            .collect();
        let (cx, cy) = region.area.center();
        let start = ((cy as u32).saturating_sub(y0) as usize).min(h - 1) * w
            + ((cx as u32).saturating_sub(x0) as usize).min(w - 1);
        if !paper[start] {
            return fallback();
        }
        let mut inside = vec![false; w * h];
        inside[start] = true;
        let mut stack = vec![start];
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            for next in [
                (x > 0).then(|| i - 1),
                (x + 1 < w).then(|| i + 1),
                (y > 0).then(|| i - w),
                (y + 1 < h).then(|| i + w),
            ]
            .into_iter()
            .flatten()
            {
                if paper[next] && !inside[next] {
                    inside[next] = true;
                    stack.push(next);
                }
            }
        }
        // The run of every row that holds the middle, or the closest one to it.
        let axis = (cx - x0 as f32) as usize;
        let mut rows: Vec<(f32, f32)> = Vec::with_capacity(h);
        for y in 0..h {
            let row = &inside[y * w..(y + 1) * w];
            let mut best: Option<(usize, usize)> = None;
            let mut x = 0;
            while x < w {
                if !row[x] {
                    x += 1;
                    continue;
                }
                let from = x;
                while x < w && row[x] {
                    x += 1;
                }
                let holds = (from..x).contains(&axis);
                if holds || best.is_none_or(|(a, b)| x - from > b - a && !(a..b).contains(&axis)) {
                    best = Some((from, x));
                }
            }
            let pad = 3. + size * 0.12;
            rows.push(best.map_or((cx, cx), |(a, b)| {
                let (l, r) = (x0 as f32 + a as f32 + pad, x0 as f32 + b as f32 - pad);
                if l < r { (l, r) } else { (cx, cx) }
            }));
        }
        let found = Self {
            top: y0 as f32,
            rows,
        };
        let size = |r: &Self| r.rows.iter().map(|(a, b)| (b - a).max(0.)).sum::<f32>();
        if size(&found) < region.area.area() * 0.6 {
            fallback()
        } else {
            found
        }
    }
}

/// A piece of text that is not broken, and what joins it to the next one.
#[derive(Clone, Debug, PartialEq)]
struct Piece {
    text: String,
    width: f32,
    /// Followed by a space, unless the line ends here.
    space: bool,
    /// Followed by a hyphen when the line ends here.
    hyphen: bool,
}

fn pieces(text: &str, language: Language, font: &Font, hyphens: bool) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for word in text.split_whitespace() {
        let mut parts: Vec<(String, bool)> = Vec::new();
        if language.is_dense() {
            for c in word.chars() {
                // Some marks may not begin a line and others may not end one.
                let stays = matches!(
                    c,
                    '、' | '。'
                        | '，'
                        | '．'
                        | '！'
                        | '？'
                        | '!'
                        | '?'
                        | '…'
                        | 'ー'
                        | '」'
                        | '』'
                        | '）'
                        | ')'
                        | '～'
                        | '〜'
                        | 'っ'
                        | 'ゃ'
                        | 'ゅ'
                        | 'ょ'
                        | 'ッ'
                        | 'ャ'
                        | 'ュ'
                        | 'ョ'
                        | '：'
                        | '；'
                        | '”'
                        | '·'
                        | '・'
                ) || c.is_ascii_alphanumeric()
                    && parts
                        .last()
                        .is_some_and(|(p, _)| p.ends_with(|l: char| l.is_ascii_alphanumeric()));
                match parts.last_mut() {
                    Some((last, _)) if stays || last.ends_with(['「', '『', '（', '(', '“']) => {
                        last.push(c)
                    }
                    _ => parts.push((c.to_string(), false)),
                }
            }
        } else {
            parts = syllables(word, language, hyphens);
        }
        let count = parts.len();
        for (i, (part, hyphen)) in parts.into_iter().enumerate() {
            out.push(Piece {
                width: font.width(&part),
                space: i + 1 == count,
                hyphen,
                text: part,
            });
        }
    }
    out
}
/// A word cut where it may be divided. The flag says that a hyphen is needed there.
fn syllables(word: &str, language: Language, hyphens: bool) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    // "Forty-two" can be divided after its own hyphen.
    let mut rest = word;
    while let Some(at) = rest
        .char_indices()
        .skip(2)
        .find(|(i, c)| *c == '-' && i + 3 < rest.len())
        .map(|(i, _)| i)
    {
        out.push((rest[..=at].to_owned(), false));
        rest = &rest[at + 1..];
    }
    let letters = rest.trim_matches(|c: char| !c.is_alphabetic());
    let lang = match language {
        Language::English => Some(Lang::English),
        Language::Italian => Some(Lang::Italian),
        _ => None,
    };
    let Some(lang) = lang.filter(|_| {
        hyphens && letters.chars().count() >= 6 && letters.chars().all(char::is_alphabetic)
    }) else {
        out.push((rest.to_owned(), false));
        return out;
    };
    let lower: String = letters
        .chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect();
    let sizes: Vec<usize> = hypher::hyphenate(&lower, lang)
        .map(|s| s.chars().count())
        .collect();
    let before: String = rest[..rest.find(letters).unwrap_or(0)].to_owned();
    let after = &rest[before.len() + letters.len()..];
    let mut chars = letters.chars();
    let count = sizes.len();
    for (i, size) in sizes.into_iter().enumerate() {
        let mut part: String = chars.by_ref().take(size).collect();
        if i == 0 {
            part.insert_str(0, &before);
        }
        if i + 1 == count {
            part.push_str(after);
        }
        out.push((part, i + 1 < count));
    }
    out
}

/// Fill lines of the given height from the top. `None` when the text does not fit.
fn fill(
    pieces: &[Piece],
    room: &Room,
    middle: (f32, f32),
    size: f32,
    count: usize,
    dash: f32,
) -> Option<Vec<LetterLine>> {
    let step = size * LEADING;
    let top = middle.1 - step * count as f32 / 2.;
    let mut out = Vec::with_capacity(count);
    let mut next = 0;
    for i in 0..count {
        let y = top + step * i as f32;
        // The letters are a little lower than their line is high.
        let most = room.half(middle.0, y + size * 0.08, y + size) * 2.;
        let mut text = String::new();
        let mut width = 0.;
        let mut best = None;
        let mut at = next;
        while let Some(piece) = pieces.get(at) {
            let end = width + piece.width + if piece.hyphen { dash } else { 0. };
            if end * size > most {
                // Inside a word more syllables are looked at only while they fit.
                break;
            }
            text.push_str(&piece.text);
            width += piece.width;
            at += 1;
            best = Some((text.len(), end, at, piece.hyphen));
            if piece.space {
                text.push(' ');
                width += dash * 0.8;
            }
        }
        if let Some((length, end, at, hyphen)) = best {
            text.truncate(length);
            if hyphen {
                text.push('-');
            }
            next = at;
            out.push(LetterLine {
                text,
                x: middle.0 - end * size / 2.,
                y,
                width: end * size,
            });
        } else if out.is_empty() {
            // The balloon is too narrow at the top: leave the line empty.
            continue;
        } else {
            return None;
        }
        if next == pieces.len() {
            return Some(out);
        }
    }
    None
}
fn fit(
    pieces: &[Piece],
    room: &Room,
    middle: (f32, f32),
    size: f32,
    dash: f32,
) -> Option<Vec<LetterLine>> {
    let most = (room.rows.len() as f32 / (size * LEADING)) as usize;
    let total: f32 = pieces.iter().map(|p| p.width).sum();
    let widest = room.rows.iter().map(|(l, r)| r - l).fold(1f32, f32::max);
    let least = ((total * size / widest) as usize).max(1);
    // The fewest lines that hold the text; they then stand in the widest part.
    (least..=most.min(least + 24)).find_map(|count| fill(pieces, room, middle, size, count, dash))
}

/// Find the largest letters that fit and place them. `scale` is what the reader set.
pub fn letter(
    text: &str,
    language: Language,
    region: &Region,
    ground: &Ground,
    room: &Room,
    font: &Font,
    scale: f32,
    page: (u32, u32),
) -> Lettering {
    let own = thickness(region) * LETTERS;
    let light = |c: [u8; 3]| (u32::from(c[0]) * 3 + u32::from(c[1]) * 6 + u32::from(c[2])) / 10;
    let dark = light(ground.colour) < 110;
    let colour = if ground.flat {
        // The colour of the original letters, when it can be read on this paper.
        if light(ground.ink).abs_diff(light(ground.colour)) > 110 {
            ground.ink
        } else if dark {
            [255; 3]
        } else {
            [0; 3]
        }
    } else {
        [16; 3]
    };
    let least = (page.0.max(page.1) as f32 / 1600. * SMALLEST).min(own.max(6.)) * scale.min(1.);
    // Latin letters look smaller than characters that fill their square.
    let most = (own * if language.is_dense() { 1. } else { 1.08 } * scale).max(least);
    let dash = font.width("-");
    let middle = {
        let (x, y) = room.center();
        let (own_x, own_y) = region.area.center();
        // Close to where the text was, unless the balloon has its room elsewhere.
        if region.balloon.is_some() {
            ((x + own_x) / 2., (y + own_y) / 2.)
        } else {
            (own_x, own_y)
        }
    };
    let largest = |hyphens: bool| {
        let pieces = pieces(text, language, font, hyphens);
        let mut size = most;
        loop {
            if let Some(lines) = fit(&pieces, room, middle, size, dash) {
                return Some((size, lines));
            }
            if size <= least {
                return None;
            }
            size = (size * 0.95).max(least);
        }
    };
    let plain = largest(false);
    // Divided words are harder to read: only for clearly larger letters.
    let found = if plain.as_ref().is_some_and(|(s, _)| *s >= most * 0.7) {
        plain
    } else {
        match (plain, largest(true)) {
            (Some(p), Some(h)) if h.0 < p.0 * 1.25 => Some(p),
            (p, h) => h.or(p),
        }
    };
    let crowded = found.is_none();
    let (size, lines) = found.unwrap_or_else(|| {
        // Better too long than unreadable: as wide as the place, or as the longest word that
        // cannot be divided, and as high as it needs.
        let pieces = pieces(text, language, font, true);
        let word = pieces
            .iter()
            .map(|p| p.width + if p.hyphen { dash } else { 0. })
            .fold(0., f32::max);
        let width = room
            .rows
            .iter()
            .map(|(l, r)| r - l)
            .fold((own * 4.).max(word * least + 1.), f32::max);
        let height = page.1 as f32;
        let open = Room::rectangle(Rect::new(
            middle.0 - width / 2.,
            middle.1 - height,
            width,
            height * 2.,
        ));
        (
            least,
            fit(&pieces, &open, middle, least, dash).unwrap_or_default(),
        )
    });
    Lettering {
        region: region.id,
        font: font.family.clone(),
        size,
        line_height: size * LEADING,
        colour,
        outline: (!ground.flat).then_some([255; 3]),
        lines,
        crowded,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{clean::tests::region, fonts::Fonts};
    use proptest::prelude::*;

    fn plain(area: Rect) -> Ground {
        Ground {
            colour: [255; 3],
            ink: [0; 3],
            flat: true,
            area,
            mask: vec![false; (area.w * area.h) as usize],
        }
    }
    #[test]
    fn words_are_divided_where_the_language_allows() {
        let parts = |w, l| {
            syllables(w, l, true)
                .into_iter()
                .map(|p| p.0)
                .collect::<Vec<_>>()
                .join("|")
        };
        assert_eq!(
            parts("straordinario!", Language::Italian),
            "straor|di|na|rio!"
        );
        assert_eq!(
            parts("STRAORDINARIO", Language::Italian),
            "STRAOR|DI|NA|RIO"
        );
        assert_eq!(parts("sì", Language::Italian), "sì");
        assert!(parts("(incomprehensible)", Language::English).starts_with("(in|com"));
        assert_eq!(parts("forty-two", Language::English), "forty-|two");
    }
    #[test]
    fn characters_keep_their_marks() {
        let fonts = Fonts::default();
        let font = match fonts.get("", Language::Japanese) {
            Ok(font) => font,
            // Linux comes without one more often than not.
            Err(e) if !cfg!(windows) => return println!("{e:#}"),
            Err(e) => panic!("{e:#}"),
        };
        let list = pieces("「逃げろ！」早く", Language::Japanese, &font, true);
        assert_eq!(
            list.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(),
            ["「逃", "げ", "ろ！」", "早", "く"]
        );
    }
    #[test]
    fn a_round_balloon_has_short_first_lines() {
        let fonts = Fonts::default();
        let font = fonts.get("", Language::Italian).unwrap();
        let area = Rect::new(100., 100., 300., 220.);
        let mut region = region(Rect::new(180., 160., 140., 30.));
        region.balloon = Some(area);
        let text =
            "Ti avevo detto di non avvicinarti mai più a questo villaggio maledetto, ricordi?";
        let room = Room::ellipse(area);
        let out = letter(
            text,
            Language::Italian,
            &region,
            &plain(region.area),
            &room,
            &font,
            1.,
            (800, 1200),
        );
        assert!(
            !out.crowded && out.lines.len() >= 3 && out.size > 12.,
            "{out:?}"
        );
        let joined: String = out
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(joined.replace("- ", ""), text);
        for l in &out.lines {
            let half = room.half(l.x + l.width / 2., l.y + out.size * 0.08, l.y + out.size);
            assert!(l.width / 2. <= half + 0.5, "{l:?}");
        }
        assert!(out.lines[0].width < 290.);
    }
    #[test]
    fn a_long_word_in_a_small_place_stays() {
        let fonts = Fonts::default();
        let font = fonts.get("", Language::English).unwrap();
        let area = Rect::new(50., 60., 30., 30.);
        let mut region = region(area);
        region.lines[0].area.h = 24.;
        for text in ["umdemqkumdba", "MMMMMMM1MMMMMMM no"] {
            let out = letter(
                text,
                Language::English,
                &region,
                &plain(area),
                &Room::rectangle(area),
                &font,
                1.98,
                (900, 1300),
            );
            let lines: Vec<&str> = out.lines.iter().map(|l| l.text.as_str()).collect();
            assert_eq!(lines.join(" ").replace("- ", ""), text);
            assert!(out.crowded);
        }
    }
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(40))]
        #[test]
        fn no_word_is_lost(words in proptest::collection::vec("[a-z]{1,14}", 1..18), w in 30f32..400., h in 30f32..400., scale in 0.5f32..2.) {
            let fonts = Fonts::default();
            let font = fonts.get("", Language::English).unwrap();
            let area = Rect::new(50., 60., w, h);
            let mut region = region(area);
            region.lines[0].area.h = 24.;
            let text = words.join(" ");
            let out = letter(&text, Language::English, &region, &plain(area), &Room::rectangle(area), &font, scale, (900, 1300));
            let back: String = out.lines.iter().map(|l| l.text.trim_end_matches('-')).collect::<String>().replace(' ', "");
            prop_assert_eq!(back, words.concat());
            if !out.crowded {
                for l in &out.lines {
                    prop_assert!(l.x >= area.x - 1. && l.x + l.width <= area.right() + 1.);
                    prop_assert!(l.y >= area.y - out.size && l.y + out.size <= area.bottom() + 1.);
                }
            }
        }
    }
}
