//! Writing a translation where the text was.
use crate::{
    clean::{Ground, thickness},
    fonts::{Font, attached},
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
    /// The span free over the whole height of a line. The original text need
    /// not have been centred in the balloon.
    fn span(&self, from: f32, to: f32) -> (f32, f32) {
        if from < self.top || to > self.bottom() {
            return (0., 0.);
        }
        let first = (from - self.top) as usize;
        let last = ((to - self.top).ceil() as usize).min(self.rows.len());
        self.rows[first.min(last)..last]
            .iter()
            .copied()
            .reduce(|(l, r), (a, b)| (l.max(a), r.min(b)))
            .unwrap_or_default()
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Break {
    Free,
    Space,
    Hyphen,
    Required,
}

/// Unbreakable text. Positions in em let us try different line endings without
/// building the strings. `end` includes a discretionary hyphen but no trailing space.
struct Piece<'a> {
    text: &'a str,
    start: f64,
    end: f64,
    after: Break,
}

fn joined(before: char, c: char) -> bool {
    let latin =
        |c: char| c.is_ascii_alphanumeric() || matches!(c, 'Ａ'..='Ｚ' | 'ａ'..='ｚ' | '０'..='９');
    let digit = |c: char| c.is_ascii_digit() || matches!(c, '０'..='９');
    // Opening marks stay on the right, closing marks and small kana on the left.
    matches!(
        before,
        '「' | '『'
            | '（'
            | '('
            | '“'
            | '‘'
            | '〈'
            | '《'
            | '【'
            | '〔'
            | '〖'
            | '〘'
            | '〚'
            | '［'
            | '['
            | '｛'
            | '{'
            | '｢'
            | '\u{200d}'
    ) || matches!(c,
            '、' | '。' | '，' | '．' | '！' | '？' | '!' | '?' | '…' | '‥' | 'ー'
            | '」' | '』' | '）' | ')' | '～' | '〜' | '：' | '；' | '”' | '’' | '·' | '・'
            | '〉' | '》' | '】' | '〕' | '〗' | '〙' | '〛' | '］' | ']' | '｝' | '}'
            | ',' | '.' | ':' | ';' | '%' | '％' | '-' | '－' | '‐' | '々' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ'
            | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ' | 'ゕ' | 'ゖ'
            | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ッ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ' | 'ヵ' | 'ヶ'
            | 'ㇰ'..='ㇿ' | '｡' | '｣' | '､' | '･' | 'ｧ'..='ｰ' | 'ﾞ' | 'ﾟ')
        || attached(c)
        || latin(before) && latin(c)
        || matches!(before, '.' | ',' | ':' | '．' | '，' | '：') && digit(c)
        || matches!(before, '\'' | '’') && latin(c)
        || latin(before) && c == '\''
        || nonbreaking(before)
        || nonbreaking(c)
}

fn nonbreaking(c: char) -> bool {
    matches!(
        c,
        '\u{a0}' | '\u{2007}' | '\u{2011}' | '\u{202f}' | '\u{2060}'
    )
}

fn characters(mut word: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        let mut chars = word.char_indices();
        let (_, mut previous) = chars.next()?;
        for (i, c) in chars {
            if !joined(previous, c) {
                let (part, rest) = word.split_at(i);
                word = rest;
                return Some(part);
            }
            if !attached(c) || c == '\u{200d}' {
                previous = c;
            }
        }
        Some(std::mem::take(&mut word))
    })
}

fn pieces<'a>(text: &'a str, language: Language, font: &Font, hyphens: bool) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    let mut measure = font.measure();
    let space = f64::from(measure(" "));
    let dash = f64::from(measure("-"));
    let mut at = 0.;
    let by_character = language.is_dense() || language == Language::Korean && hyphens;
    for line in text.split(['\n', '\r', '\u{2028}', '\u{2029}']) {
        for word in line
            .split(|c: char| c.is_whitespace() && !nonbreaking(c))
            .filter(|w| !w.is_empty())
        {
            let mut push = |part: &'a str, after: Break| {
                let start = at;
                at += f64::from(measure(part));
                out.push(Piece {
                    text: part,
                    start,
                    end: at + if after == Break::Hyphen { dash } else { 0. },
                    after,
                });
            };
            if by_character {
                for part in characters(word) {
                    push(part, Break::Free);
                }
            } else {
                syllables(word, language, hyphens, |part, hyphen| {
                    push(part, if hyphen { Break::Hyphen } else { Break::Free });
                });
            }
            if let Some(last) = out.last_mut() {
                last.after = Break::Space;
                at += space;
            }
        }
        if let Some(last) = out.last_mut() {
            last.after = Break::Required;
        }
    }
    out
}
/// A word cut where it may be divided. The flag says that a hyphen is needed there.
fn syllables<'a>(
    word: &'a str,
    language: Language,
    hyphens: bool,
    mut push: impl FnMut(&'a str, bool),
) {
    // "Forty-two" can be divided after its own hyphen.
    let mut rest = word;
    while let Some(at) = rest
        .char_indices()
        .skip(2)
        .find(|(i, c)| *c == '-' && rest[i + 1..].chars().nth(2).is_some())
        .map(|(i, _)| i)
    {
        push(&rest[..=at], false);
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
        push(rest, false);
        return;
    };
    let lower: String = letters
        .chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect();
    let offset = rest.find(letters).unwrap_or(0);
    let mut chars = letters.chars();
    let mut start = 0;
    for part in hypher::hyphenate(&lower, lang) {
        // Lowercasing can change the number of bytes, so advance by characters.
        for _ in part.chars() {
            chars.next();
        }
        if chars.as_str().is_empty() {
            break;
        }
        let end = offset + letters.len() - chars.as_str().len();
        push(&rest[start..end], true);
        start = end;
    }
    push(&rest[start..], false);
}

struct Row {
    pieces: std::ops::Range<usize>,
    left: f32,
    right: f32,
    y: f32,
}

fn width(pieces: &[Piece], size: f32) -> f32 {
    (pieces[pieces.len() - 1].end - pieces[0].start) as f32 * size
}

/// A hyphen can be wider than the last letter of the word. Even when the
/// hyphen would stick out, the rest of the word may still fit.
fn take_line(pieces: &[Piece], size: f32, available: f32) -> usize {
    let mut end = 0;
    for (i, piece) in pieces.iter().enumerate() {
        if width(&pieces[..=i], size) <= available {
            end = i + 1;
        } else if piece.after != Break::Hyphen {
            break;
        }
        if piece.after == Break::Required {
            break;
        }
    }
    end
}

fn fit(
    pieces: &[Piece],
    room: &Room,
    middle: (f32, f32),
    size: f32,
    widest: f32,
) -> Option<Vec<Row>> {
    if pieces.is_empty() {
        return Some(Vec::new());
    }
    let step = size * LEADING;
    let most = ((room.rows.len() as f32 / step) as usize).min(pieces.len());
    // Even in a rectangle, we need at least this many lines.
    let mut least = 0;
    let mut remaining = pieces;
    while !remaining.is_empty() {
        let taken = take_line(remaining, size, widest);
        if taken == 0 || least == most {
            return None;
        }
        remaining = &remaining[taken..];
        least += 1;
    }
    let mut rows = Vec::with_capacity(least);
    for count in least..=most {
        let height = step * count as f32;
        let top = (middle.1 - height / 2.).clamp(room.top, (room.bottom() - height).max(room.top));
        let mut start = 0;
        rows.clear();
        for i in 0..count {
            let y = top + step * i as f32;
            let (left, right) = room.span(y + size * 0.08, y + size);
            let end = start + take_line(&pieces[start..], size, right - left);
            if end == start {
                if rows.is_empty() {
                    continue;
                }
                break;
            }
            rows.push(Row {
                pieces: start..end,
                left,
                right,
                y,
            });
            if end == pieces.len() {
                return Some(rows);
            }
            start = end;
        }
    }
    None
}

/// At the smallest readable size use as much height as needed. A count limit
/// here could discard the entire translation. Keep it on the page when possible.
fn overflow(
    pieces: &[Piece],
    size: f32,
    mut available: f32,
    middle: (f32, f32),
    page: (u32, u32),
) -> Vec<Row> {
    let step = size * LEADING;
    let (w, h) = (page.0 as f32, page.1 as f32);
    available = pieces
        .iter()
        .map(|p| width(std::slice::from_ref(p), size))
        .fold(available, f32::max);
    let mut rows = Vec::new();
    let mut start = 0;
    while start < pieces.len() {
        let end = start + take_line(&pieces[start..], size, available);
        rows.push(Row {
            pieces: start..end,
            left: 0.,
            right: w,
            y: 0.,
        });
        start = end;
        // A very tall translation may still fit the page if allowed its full width.
        if rows.len() as f32 * step > h && available < w {
            available = w;
            rows.clear();
            start = 0;
        }
    }
    let height = step * rows.len() as f32;
    let top = (middle.1 - height / 2.).clamp(0., (h - height).max(0.));
    for (i, row) in rows.iter_mut().enumerate() {
        row.y = top + i as f32 * step;
    }
    rows
}

/// Move words back from a crowded line to a short one. Don't introduce a
/// hyphen, cross a reader's line break or outgrow either span to do it.
fn draw(pieces: &[Piece], mut rows: Vec<Row>, size: f32, center: f32) -> Vec<LetterLine> {
    for i in (1..rows.len()).rev() {
        let (before, after) = rows.split_at_mut(i);
        let (a, b) = (&mut before[i - 1], &mut after[0]);
        if pieces[a.pieces.end - 1].after == Break::Required {
            continue;
        }
        let difference = |end: usize| {
            width(&pieces[a.pieces.start..end], size) - width(&pieces[end..b.pieces.end], size)
        };
        let mut best = difference(a.pieces.end);
        if best <= 0. {
            continue;
        }
        for end in (a.pieces.start + 1..a.pieces.end).rev() {
            if width(&pieces[end..b.pieces.end], size) > b.right - b.left {
                break;
            }
            if pieces[end - 1].after == Break::Hyphen {
                continue;
            }
            let delta = difference(end);
            if delta.abs() < best {
                a.pieces.end = end;
                b.pieces.start = end;
                best = delta.abs();
            }
            if delta <= 0. {
                break;
            }
        }
    }
    // Keep the lines on one axis if the whole block can slide into place.
    let (left, right) = rows.iter().fold((f32::MIN, f32::MAX), |(l, r), row| {
        let half = width(&pieces[row.pieces.clone()], size) / 2.;
        (l.max(row.left + half), r.min(row.right - half))
    });
    let center = if left <= right {
        center.clamp(left, right)
    } else {
        center
    };
    rows.into_iter()
        .map(|row| {
            let parts = &pieces[row.pieces];
            let width = width(parts, size);
            let mut text = String::new();
            for (i, p) in parts.iter().enumerate() {
                text.push_str(p.text);
                if i + 1 == parts.len() {
                    if p.after == Break::Hyphen {
                        text.push('-');
                    }
                } else if p.after == Break::Space {
                    text.push(' ');
                }
            }
            LetterLine {
                text,
                x: (center - width / 2.).clamp(row.left, (row.right - width).max(row.left)),
                y: row.y,
                width,
            }
        })
        .collect()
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
    let widest = room.rows.iter().map(|(l, r)| r - l).fold(0., f32::max);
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
    let largest = |parts: &[Piece]| {
        let mut size = most;
        loop {
            if let Some(rows) = fit(parts, room, middle, size, widest) {
                return Some((size, rows));
            }
            if size <= least {
                return None;
            }
            size = (size * 0.95).max(least);
        }
    };
    let mut parts = pieces(text, language, font, false);
    let mut found = largest(&parts);
    // Divided words are harder to read: only for clearly larger letters.
    if !language.is_dense() && found.as_ref().is_none_or(|(s, _)| *s < most * 0.7) {
        let divided = pieces(text, language, font, true);
        if divided.len() > parts.len() {
            let better = largest(&divided);
            if found
                .as_ref()
                .is_none_or(|(s, _)| better.as_ref().is_some_and(|(b, _)| *b >= *s * 1.25))
            {
                parts = divided;
                found = better;
            }
        }
    }
    let crowded = found.is_none();
    let (size, rows) = found.unwrap_or_else(|| {
        let available = widest.max(own * 4.).min(page.0 as f32);
        (least, overflow(&parts, least, available, middle, page))
    });
    let lines = draw(&parts, rows, size, middle.0);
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
            let mut out = Vec::new();
            syllables(w, l, true, |part, _| out.push(part));
            out.join("|")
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
            list.iter().map(|p| p.text).collect::<Vec<_>>(),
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
            let (left, right) = room.span(l.y + out.size * 0.08, l.y + out.size);
            assert!(l.x >= left - 0.5 && l.x + l.width <= right + 0.5, "{l:?}");
        }
        assert!(out.lines[0].width < 290.);
    }
    #[test]
    fn no_break_inside_marks_numbers_or_small_kana() {
        assert_eq!(
            characters("【第１２．５話】やったぁ！葛\u{e0100}か\u{3099}《山々》")
                .collect::<Vec<_>>(),
            [
                "【第",
                "１２．５",
                "話】",
                "やっ",
                "たぁ！",
                "葛\u{e0100}",
                "か\u{3099}",
                "《山々》"
            ]
        );
        assert_eq!(
            characters("次は『Don’t』だ。").collect::<Vec<_>>(),
            ["次", "は", "『Don’t』", "だ。"]
        );
    }

    #[test]
    fn a_long_korean_word_can_wrap_without_a_hyphen() {
        // Use the ordinary Latin face so this also exercises missing-glyph widths
        // on systems without a Korean font.
        let font = Fonts::default().get("", Language::English).unwrap();
        let text = "안녕하세요!";
        let area = Rect::new(0., 0., 38., 80.);
        let mut region = region(area);
        region.lines[0].area.h = 18.;
        let result = letter(
            text,
            Language::Korean,
            &region,
            &plain(area),
            &Room::rectangle(area),
            &font,
            1.,
            (1000, 1600),
        );
        assert!(!result.crowded);
        assert!(result.lines.len() > 1);
        assert_eq!(
            result
                .lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<String>(),
            text
        );
        assert!(result.lines.last().unwrap().text.ends_with("요!"));
    }

    #[test]
    fn the_readers_breaks_and_the_fonts_spaces_survive() {
        let font = Fonts::default().get("", Language::English).unwrap();
        let area = Rect::new(0., 0., 300., 100.);
        let region = region(Rect::new(0., 0., 10., 20.));
        let result = letter(
            "Wait here.\r\nNo,\u{a0}really!",
            Language::English,
            &region,
            &plain(area),
            &Room::rectangle(area),
            &font,
            1.,
            (1000, 1600),
        );
        assert_eq!(
            result
                .lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>(),
            ["Wait here.", "No,\u{a0}really!"]
        );
        assert!(!result.crowded);
        let mut measure = font.measure();
        for line in &result.lines {
            assert!((line.width - measure(&line.text) * result.size).abs() < 0.01);
            assert!(line.x >= area.x && line.y >= area.y);
        }
    }

    #[test]
    fn a_short_last_line_shares_the_words_above_it() {
        let font = Fonts::default().get("", Language::English).unwrap();
        let parts = pieces("go go go go", Language::English, &font, false);
        let w = width(&parts[..3], 12.) + 0.1;
        let room = Room::rectangle(Rect::new(0., 0., w, 36.));
        let rows = fit(&parts, &room, room.center(), 12., w).unwrap();
        let lines = draw(&parts, rows, 12., w / 2.);
        assert_eq!(
            lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
            ["go go", "go go"]
        );
    }

    #[test]
    fn many_wide_words_do_not_erase_a_translation() {
        let font = Fonts::default().get("", Language::English).unwrap();
        let word = "MMMM1MMMM";
        let area = Rect::new(0., 0., font.measure()(word) * SMALLEST * 1.6, 12.);
        let mut region = region(area);
        region.lines[0].area.h = 18.;
        let text = [word; 90].join(" ");
        let result = letter(
            &text,
            Language::English,
            &region,
            &plain(area),
            &Room::rectangle(area),
            &font,
            1.,
            (900, 1600),
        );
        assert!(result.crowded);
        assert_eq!(
            result
                .lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            text
        );
        assert!(result.lines.iter().all(|l| l.x >= 0.
            && l.y >= 0.
            && l.x + l.width <= 900.
            && l.y + result.size <= 1600.));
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
