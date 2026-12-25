//! What the name of a file says about the book inside: series, volume, chapter, year.
use std::{borrow::Cow, path::Path};
use sumiya_core::text;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NameGuess {
    pub series: Option<String>,
    pub volume: Option<f64>,
    pub number: Option<f64>,
    pub title: Option<String>,
    pub year: Option<i32>,
    /// Whoever scanned or translated it, from a leading `[bracket]`.
    pub group: Option<String>,
    /// BCP 47.
    pub language: Option<String>,
}

/// Words that announce a number, longest first where one starts another. The flag asks
/// for the number to follow at once, as in `v03`, because the letter alone is too common.
const VOLUME: &[(&str, bool)] = &[
    ("volume", false),
    ("vol", false),
    ("tomo", false),
    ("tome", false),
    ("band", false),
    ("v", true),
    ("t", true),
];
const CHAPTER: &[(&str, bool)] = &[
    ("chapter", false),
    ("chapitre", false),
    ("capitolo", false),
    ("capitulo", false),
    ("capítulo", false),
    ("kapitel", false),
    ("chap", false),
    ("cap", false),
    ("ch", false),
    ("episode", false),
    ("episodio", false),
    ("ep", false),
    ("issue", false),
    ("c", true),
    ("#", false),
];
const VOLUME_SIGNS: &[char] = &['巻', '卷', '권'];
const CHAPTER_SIGNS: &[char] = &['話', '话', '章', '回', '화'];

const LANGUAGES: &[(&str, &[&str])] = &[
    ("it", &["it", "ita", "italian", "italiano"]),
    ("en", &["en", "eng", "english"]),
    ("ja", &["ja", "jp", "jpn", "japanese", "raw"]),
    ("fr", &["fr", "fra", "french"]),
    ("es", &["es", "esp", "spanish"]),
    ("de", &["de", "ger", "deu", "german"]),
    ("pt-BR", &["pt-br", "ptbr"]),
    ("pt", &["pt", "por", "portuguese"]),
    ("ko", &["ko", "kr", "kor", "korean"]),
    ("zh", &["zh", "chi", "chinese"]),
];

struct Mark {
    span: std::ops::Range<usize>,
    number: f64,
}

/// A number at the start of `s`: its value and its length. `12.5` is one number, and so
/// is `12-13`, which counts as 12.
fn number(s: &str) -> Option<(f64, usize)> {
    let digits = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let mut end = digits(s);
    if end == 0 || end > 6 {
        return None;
    }
    if let Some(rest) = s[end..].strip_prefix('.') {
        let more = digits(rest);
        if (1..=2).contains(&more) {
            end += 1 + more;
        }
    }
    let value = s[..end].parse().ok()?;
    if let Some(rest) = s[end..].strip_prefix(['-', '~']) {
        let more = digits(rest);
        if more > 0 {
            end += 1 + more;
        }
    }
    Some((value, end))
}

/// The first place where one of `words` or `signs` gives a number.
fn mark(s: &str, words: &[(&str, bool)], signs: &[char]) -> Option<Mark> {
    let low = s.to_ascii_lowercase();
    let mut best: Option<Mark> = None;
    let mut offer = |span: std::ops::Range<usize>, number| {
        if best.as_ref().is_none_or(|b| span.start < b.span.start) {
            best = Some(Mark { span, number });
        }
    };
    for (word, tight) in words {
        for (at, _) in low.match_indices(word) {
            let clean = low[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphabetic() || text::is_cjk(c) || text::is_kana(c));
            let after = &low[at + word.len()..];
            let digits = if *tight {
                after
            } else {
                after.trim_start_matches([' ', '.', '-', ':', '_'])
            };
            let Some((value, len)) = number(digits).filter(|_| clean) else {
                continue;
            };
            let end = low.len() - digits.len() + len;
            // `v2ray`, `3D`: a letter right after the digits means a word, not a number.
            let ends = low[end..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphabetic() || matches!(c, 'c' | 'v' | 'e'));
            if ends {
                offer(at..end, value);
                break;
            }
        }
    }
    for (at, sign) in s.char_indices().filter(|(_, c)| signs.contains(c)) {
        let head = &s[..at];
        let from = head
            .rfind(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
            .map_or(0, |i| {
                i + head[i..].chars().next().map_or(1, char::len_utf8)
            });
        if let Some((value, _)) = number(&head[from..]) {
            let start = head[..from].strip_suffix('第').map_or(from, str::len);
            offer(start..at + sign.len_utf8(), value);
            break;
        }
    }
    best
}

fn tidy(s: &str) -> Option<String> {
    let words: Vec<&str> = s.split_whitespace().collect();
    let s = words.join(" ");
    let s = s
        .trim_matches(|c: char| c.is_whitespace() || "-–—_:,.~|".contains(c))
        .to_owned();
    s.chars().any(char::is_alphanumeric).then_some(s)
}

/// Read one name, without extension.
fn read(name: &str) -> NameGuess {
    let mut guess = NameGuess::default();
    let mut text = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(open) = rest.find(['[', '(', '{', '【', '（']) {
        text.push_str(&rest[..open]);
        let sign = rest[open..].chars().next().unwrap_or('[');
        let close = match sign {
            '[' => ']',
            '(' => ')',
            '{' => '}',
            '【' => '】',
            _ => '）',
        };
        let inner = &rest[open + sign.len_utf8()..];
        let Some(end) = inner.find(close) else {
            rest = inner;
            continue;
        };
        let note = inner[..end].trim();
        let low = note.to_ascii_lowercase();
        let year = low
            .get(..4)
            .filter(|_| low.len() == 4 || low[4..].starts_with(['-', ' ']))
            .and_then(|y| y.parse().ok())
            .filter(|y| (1900..=2100).contains(y));
        let language = LANGUAGES
            .iter()
            .find(|(_, names)| names.contains(&low.as_str()));
        if let Some(year) = year {
            guess.year = Some(year);
        } else if let Some((code, _)) = language {
            guess.language = Some((*code).to_owned());
        } else if mark(note, VOLUME, VOLUME_SIGNS).is_some_and(|m| m.span.start == 0)
            || mark(note, CHAPTER, CHAPTER_SIGNS).is_some_and(|m| m.span.start == 0)
        {
            text.push(' ');
            text.push_str(note);
        } else if sign == '[' && text.trim().is_empty() && guess.group.is_none() {
            guess.group = tidy(note);
        }
        text.push(' ');
        rest = &inner[end + close.len_utf8()..];
    }
    text.push_str(rest);

    let mut text = text.replace('_', " ");
    if !text.trim().contains(' ') {
        // `One.Piece.v01`, but not the point of `12.5`.
        let chars: Vec<char> = text.chars().collect();
        text = chars
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let digit = |at: Option<usize>| {
                    at.and_then(|at| chars.get(at))
                        .is_some_and(char::is_ascii_digit)
                };
                if *c == '.' && !(digit(i.checked_sub(1)) && digit(Some(i + 1))) {
                    ' '
                } else {
                    *c
                }
            })
            .collect();
    }

    let volume = mark(&text, VOLUME, VOLUME_SIGNS);
    let chapter = mark(&text, CHAPTER, CHAPTER_SIGNS);
    guess.volume = volume.as_ref().map(|m| m.number);
    guess.number = chapter.as_ref().map(|m| m.number);
    let marks = [&volume, &chapter];
    let start = marks
        .iter()
        .filter_map(|m| Some(m.as_ref()?.span.start))
        .min();
    let end = marks
        .iter()
        .filter_map(|m| Some(m.as_ref()?.span.end))
        .max();
    if let Some((start, end)) = start.zip(end) {
        guess.series = tidy(&text[..start]);
        guess.title = tidy(&text[end..]);
        return guess;
    }

    let text = text.trim();
    // `012 - Title` and `012`.
    if let Some((value, len)) = number(text) {
        let after = text[len..].trim_start();
        if after.is_empty() || after.starts_with(['-', '–', '—', ':', '.']) {
            guess.number = Some(value);
            guess.title = tidy(after);
            return guess;
        }
    }
    // `Series 012` and `Series 012 - Title`.
    for (at, _) in text.match_indices(' ') {
        let tail = &text[at + 1..];
        let Some((value, len)) = number(tail) else {
            continue;
        };
        let after = tail[len..].trim_start();
        let separated = after.starts_with(['-', '–', '—', ':']);
        if after.is_empty() || (separated && tail[len..].starts_with(' ')) {
            if after.is_empty() && (1900. ..=2100.).contains(&value) && value.fract() == 0. {
                guess.year = guess.year.or(Some(value as i32));
            } else {
                guess.number = Some(value);
                guess.title = tidy(after);
            }
            guess.series = tidy(&text[..at]);
            return guess;
        }
    }
    guess.series = tidy(text);
    guess
}

impl NameGuess {
    /// Nothing but numbers: `Volume 3`, `Chapter 12`, `004`.
    fn is_bare(&self) -> bool {
        self.series.is_none() && (self.volume.is_some() || self.number.is_some())
    }
    fn of_path(path: &Path, folder: bool) -> Self {
        let name = if folder {
            path.file_name()
        } else {
            path.file_stem()
        };
        read(&name.unwrap_or_default().to_string_lossy())
    }
}

/// Read the name of a book and, for what it leaves out, the names of the folders above
/// it, up to `root` and without it.
pub fn guess(path: &Path, folder: bool, root: Option<&Path>) -> NameGuess {
    let mut guess = NameGuess::of_path(path, folder);
    if let Some((_, above)) = series_folder(path, root) {
        guess.volume = guess.volume.or(above.volume);
        guess.year = guess.year.or(above.year);
        guess.language = guess.language.take().or(above.language);
        if guess.series.is_none() {
            guess.series = above.series;
        }
    }
    guess
}

/// The nearest folder above a book that carries a name and not only a number, with what
/// was learned on the way: for `Naruto/Volume 3/12.cbz` it is `Naruto`, volume 3.
pub(crate) fn series_folder<'a>(
    path: &'a Path,
    root: Option<&Path>,
) -> Option<(&'a Path, NameGuess)> {
    let mut volume = None;
    for folder in path.ancestors().skip(1) {
        if root.is_some_and(|root| same_path(folder, root)) || folder.file_name().is_none() {
            return None;
        }
        let mut found = NameGuess::of_path(folder, true);
        if found.is_bare() {
            volume = volume.or(found.volume);
            continue;
        }
        found.volume = volume.or(found.volume);
        return Some((folder, found));
    }
    None
}

/// The same for two ways of writing one path. Windows compares names without case and has
/// two signs between them; elsewhere both make a difference.
pub(crate) fn path_key(path: &Path) -> Cow<'_, str> {
    let name = path.to_string_lossy();
    if cfg!(windows) {
        return Cow::Owned(
            name.trim_end_matches(['\\', '/'])
                .to_lowercase()
                .replace('/', "\\"),
        );
    }
    match name {
        Cow::Borrowed(s) => Cow::Borrowed(s.trim_end_matches('/')),
        Cow::Owned(mut s) => {
            s.truncate(s.trim_end_matches('/').len());
            Cow::Owned(s)
        }
    }
}
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    a == b || path_key(a) == path_key(b)
}

/// The order of pages and books: `p9` before `p10`, a folder's files together.
pub fn order_key(name: &str) -> String {
    text::natural_key(&name.replace(['/', '\\'], "\0"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn all(name: &str) -> (Option<String>, Option<f64>, Option<f64>, Option<String>) {
        let g = read(name);
        (g.series, g.volume, g.number, g.title)
    }

    #[test]
    fn names_found_in_the_wild() {
        let s = |s: &str| Some(s.to_owned());
        for (name, series, volume, number, title) in [
            (
                "Berserk v05 (2004) (Digital) (danke-Empire)",
                s("Berserk"),
                Some(5.),
                None,
                None,
            ),
            (
                "One Piece - Capitolo 1044 - Il guerriero",
                s("One Piece"),
                None,
                Some(1044.),
                s("Il guerriero"),
            ),
            (
                "[Scan Ita] Naruto Vol.03 Ch.012.5",
                s("Naruto"),
                Some(3.),
                Some(12.5),
                None,
            ),
            (
                "Vinland_Saga_c001-003",
                s("Vinland Saga"),
                None,
                Some(1.),
                None,
            ),
            (
                "One.Piece.v01.c12.5",
                s("One Piece"),
                Some(1.),
                Some(12.5),
                None,
            ),
            ("進撃の巨人 第3巻", s("進撃の巨人"), Some(3.), None, None),
            ("ワンピース 第12話", s("ワンピース"), None, Some(12.), None),
            (
                "나 혼자만 레벨업 12화",
                s("나 혼자만 레벨업"),
                None,
                Some(12.),
                None,
            ),
            (
                "20th Century Boys v01",
                s("20th Century Boys"),
                Some(1.),
                None,
                None,
            ),
            ("7 Seeds 03", s("7 Seeds"), None, Some(3.), None),
            ("012 - La torre", None, None, Some(12.), s("La torre")),
            ("004", None, None, Some(4.), None),
            ("Volume 3", None, Some(3.), None, None),
            ("Naruto T01", s("Naruto"), Some(1.), None, None),
            ("Akira", s("Akira"), None, None, None),
            ("Batman #404 (1987)", s("Batman"), None, Some(404.), None),
            ("Blame! (Vol. 2)", s("Blame!"), Some(2.), None, None),
            ("Saga 07 - Fuga", s("Saga"), None, Some(7.), s("Fuga")),
            ("ワンピースv01", s("ワンピース"), Some(1.), None, None),
            ("Nana v01c002", s("Nana"), Some(1.), Some(2.), None),
            ("Vita da Tokyo", s("Vita da Tokyo"), None, None, None),
        ] {
            assert_eq!(all(name), (series, volume, number, title), "{name}");
        }
        assert_eq!(read("Berserk v05 (2004)").year, Some(2004));
        assert_eq!(read("Akira 1988").year, Some(1988));
        let tagged = read("[Gruppo X] Akira v1 [ITA]");
        assert_eq!(tagged.group.as_deref(), Some("Gruppo X"));
        assert_eq!(tagged.language.as_deref(), Some("it"));
    }

    #[test]
    fn folders_fill_the_gaps() {
        let root = Path::new("/Manga");
        let at = |p: &str| guess(Path::new(p), false, Some(root));
        let g = at("/Manga/Naruto (2002)/Volume 3/12 - Il ponte.cbz");
        assert_eq!(g.series.as_deref(), Some("Naruto"));
        assert_eq!(
            (g.volume, g.number, g.year),
            (Some(3.), Some(12.), Some(2002))
        );
        assert_eq!(at("/Manga/012.cbz").series, None);
        assert_eq!(at("/Manga/Akira 2.cbz").series.as_deref(), Some("Akira"));
        let other_case = Path::new("/manga/Akira 2.cbz");
        assert_eq!(
            series_folder(other_case, Some(root)).is_none(),
            cfg!(windows)
        );
        #[cfg(windows)]
        assert!(same_path(Path::new(r"d:\Manga\"), Path::new("D:/manga")));
    }

    #[test]
    fn order_of_pages() {
        let mut names = vec![
            "b/10.jpg",
            "b/9.jpg",
            "a b/1.jpg",
            "a/2.jpg",
            "a/10.jpg",
            "A/1.jpg",
        ];
        names.sort_by_key(|n| order_key(n));
        assert_eq!(
            names,
            [
                "A/1.jpg",
                "a/2.jpg",
                "a/10.jpg",
                "a b/1.jpg",
                "b/9.jpg",
                "b/10.jpg"
            ]
        );
    }

    proptest! {
        #[test]
        fn never_panics(name in "\\PC{0,40}", spiced in "[vVcC# .0-9第巻話\\[\\](){}_-]{0,24}") {
            for s in [name, spiced] {
                let g = read(&s);
                prop_assert!(g.series.is_none_or(|s| !s.trim().is_empty()));
                prop_assert!(g.number.is_none_or(|n| n >= 0.) && g.volume.is_none_or(|n| n >= 0.));
            }
        }
        #[test]
        fn finds_what_was_written(volume in 1..99u32, chapter in 1..999u32) {
            let g = read(&format!("Una Serie v{volume:02} c{chapter:03}"));
            prop_assert_eq!(g.series.as_deref(), Some("Una Serie"));
            prop_assert_eq!((g.volume, g.number), (Some(volume.into()), Some(chapter.into())));
        }
    }
}
