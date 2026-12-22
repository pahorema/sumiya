//! What a title says besides its name: which edition it is, and which part of a series.
use std::collections::BTreeSet;
use sumiya_core::text;

/// Marks that make a title another edition, with chapters of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Edition {
    /// Coloured by the publisher or by readers.
    Color,
    /// Said to be the official translation, next to those of readers.
    Official,
    /// Volumes collected into larger ones.
    Omnibus,
    Novel,
    Anthology,
    /// Made by fans about the work.
    Doujin,
    /// Only a first try, before the series.
    Pilot,
}

/// One name, taken apart.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Name {
    /// The name in every spelling, without the marks.
    pub forms: Vec<String>,
    /// The same without spaces, to compare "Full metal" with "Fullmetal".
    pub tight: Vec<String>,
    /// Numbers that tell the parts of a series from each other.
    pub parts: Vec<u32>,
    pub editions: BTreeSet<Edition>,
    /// The letters in use, one bit each: a cheap way to see that two names differ.
    pub letters: u64,
    /// Written in Latin letters.
    pub latin: bool,
}

/// Words that mark an edition. They count at the end of a name or inside brackets, so
/// "Color of Happiness" keeps its first word.
const EDITIONS: &[(&str, Edition)] = &[
    ("official colored", Edition::Color),
    ("official coloured", Edition::Color),
    ("official color", Edition::Color),
    ("official colour", Edition::Color),
    ("digital colored comics", Edition::Color),
    ("digital colored", Edition::Color),
    ("digital color", Edition::Color),
    ("fan colored", Edition::Color),
    ("fan coloured", Edition::Color),
    ("full color", Edition::Color),
    ("full colour", Edition::Color),
    ("colored edition", Edition::Color),
    ("coloured edition", Edition::Color),
    ("color edition", Edition::Color),
    ("colour edition", Edition::Color),
    ("colored", Edition::Color),
    ("coloured", Edition::Color),
    ("in color", Edition::Color),
    ("a colori", Edition::Color),
    ("color", Edition::Color),
    ("colour", Edition::Color),
    ("カラー版", Edition::Color),
    ("official translation", Edition::Official),
    ("official", Edition::Official),
    ("ufficiale", Edition::Official),
    ("omnibus edition", Edition::Omnibus),
    ("omnibus", Edition::Omnibus),
    ("deluxe edition", Edition::Omnibus),
    ("deluxe", Edition::Omnibus),
    ("perfect edition", Edition::Omnibus),
    ("kanzenban", Edition::Omnibus),
    ("collector s edition", Edition::Omnibus),
    ("collectors edition", Edition::Omnibus),
    ("master edition", Edition::Omnibus),
    ("ultimate edition", Edition::Omnibus),
    ("3 in 1 edition", Edition::Omnibus),
    ("2 in 1 edition", Edition::Omnibus),
    ("light novel", Edition::Novel),
    ("web novel", Edition::Novel),
    ("novel", Edition::Novel),
    ("anthology", Edition::Anthology),
    ("official anthology", Edition::Anthology),
    ("doujinshi", Edition::Doujin),
    ("doujin", Edition::Doujin),
    ("dj", Edition::Doujin),
    ("fan comic", Edition::Doujin),
    ("one shot", Edition::Pilot),
    ("oneshot", Edition::Pilot),
    ("pilot", Edition::Pilot),
    ("prototype", Edition::Pilot),
];
/// Marks that say nothing about the work: a language, a state of the upload.
const NOISE: &[&str] = &[
    "ita",
    "eng",
    "esp",
    "jap",
    "jpn",
    "fra",
    "ger",
    "por",
    "br",
    "kor",
    "raw",
    "raws",
    "en",
    "it",
    "ja",
    "jp",
    "es",
    "fr",
    "de",
    "pt",
    "pt br",
    "ko",
    "zh",
    "english",
    "italiano",
    "italian",
    "spanish",
    "espanol",
    "japanese",
    "manga",
    "webtoon",
    "webtoons",
    "manhwa",
    "manhua",
    "hq",
    "digital",
    "complete",
    "completed",
    "completo",
    "ongoing",
    "scan",
    "scans",
    "new",
    "update",
    "uncensored",
    "hiatus",
    "season",
    "tv",
];
const NUMBERS: &[(&str, u32)] = &[
    ("ii", 2),
    ("iii", 3),
    ("iv", 4),
    ("vi", 6),
    ("vii", 7),
    ("viii", 8),
    ("ix", 9),
    ("second", 2),
    ("third", 3),
    ("fourth", 4),
    ("two", 2),
    ("three", 3),
    ("four", 4),
    ("five", 5),
    ("2nd", 2),
    ("3rd", 3),
    ("4th", 4),
    ("5th", 5),
    ("6th", 6),
    ("first", 1),
    ("1st", 1),
    ("one", 1),
    ("i", 1),
];
const PART: &[&str] = &[
    "part", "season", "book", "arc", "act", "parte", "stagione", "volume", "vol", "chapter", "s",
];

/// Words in brackets, and the rest.
fn brackets(raw: &str) -> (String, Vec<String>) {
    let mut out = String::with_capacity(raw.len());
    let mut inside: Vec<String> = Vec::new();
    let mut depth = 0u32;
    let mut current = String::new();
    for c in raw.chars() {
        match c {
            '(' | '[' | '{' | '（' | '【' | '［' => {
                depth += 1;
                if depth == 1 {
                    current.clear();
                    out.push(' ');
                    continue;
                }
            }
            ')' | ']' | '}' | '）' | '】' | '］' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    inside.push(std::mem::take(&mut current));
                    continue;
                }
            }
            _ => {}
        }
        if depth == 0 { &mut out } else { &mut current }.push(c);
    }
    if depth > 0 {
        // Never closed: part of the name.
        out.push_str(&current);
    }
    (out, inside)
}
fn edition(words: &str) -> Option<Edition> {
    EDITIONS.iter().find(|(w, _)| *w == words).map(|(_, e)| *e)
}

impl Name {
    pub fn new(raw: &str) -> Self {
        let raw = &raw.replace(['×', '✕'], " x ");
        let (bare, inside) = brackets(raw);
        let mut editions = BTreeSet::new();
        let mut key = text::title_key(&bare);
        let mut kept: Vec<String> = Vec::new();
        for part in &inside {
            let part = text::title_key(part);
            if let Some(e) = edition(&part) {
                editions.insert(e);
            } else if !part.is_empty() && !NOISE.contains(&part.as_str()) && !is_year(&part) {
                kept.push(part);
            }
        }
        if key.is_empty() {
            // The whole name was in brackets, such as "[Oshi no Ko]".
            key = kept.join(" ");
            kept.clear();
        }
        // "(Naruto) Some story": a work about Naruto, not Naruto.
        let leading =
            raw.trim_start().starts_with(['(', '（']) && !kept.is_empty() && !key.is_empty();
        if leading {
            editions.insert(Edition::Doujin);
        }
        while let Some((mark, e)) = EDITIONS
            .iter()
            .filter(|(w, _)| {
                key.strip_suffix(w)
                    .is_some_and(|rest| rest.ends_with(' ') || (!w.is_ascii() && !rest.is_empty()))
            })
            .max_by_key(|(w, _)| w.len())
        {
            editions.insert(*e);
            key.truncate(key.len() - mark.len());
            key.truncate(key.trim_end().len());
        }
        // "[Oshi no Ko]" keeps its words, and so does a subtitle in brackets.
        for part in kept.iter().filter(|_| !leading) {
            key.push(' ');
            key.push_str(part);
        }
        let (key, parts) = split_parts(key.trim());
        let forms = text::search_forms(&key);
        let tight: Vec<String> = forms.iter().map(|f| f.replace(' ', "")).collect();
        let letters = tight.first().map_or(0, |t| {
            t.chars().fold(0, |bits, c| bits | 1 << (c as u32 % 64))
        });
        Self {
            latin: key.is_ascii() && !key.is_empty(),
            forms,
            tight,
            parts,
            editions,
            letters,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.forms.is_empty()
    }
    /// A word many works could be called by.
    pub fn is_common(&self) -> bool {
        self.forms.first().is_some_and(|f| {
            !f.contains(' ') && f.chars().count() <= if f.is_ascii() { 9 } else { 2 }
        })
    }
}
fn is_year(word: &str) -> bool {
    word.len() == 4
        && word
            .parse::<u32>()
            .is_ok_and(|y| (1900..=2100).contains(&y))
}

/// Numbers that say which part of a series this is, wherever they stand, taken out of a
/// name when they are written as such: "Kaiji Part 2", "Kaiji II", "Kaiji 2nd Season".
fn split_parts(key: &str) -> (String, Vec<u32>) {
    let words: Vec<&str> = key.split(' ').filter(|w| !w.is_empty()).collect();
    let mut out: Vec<&str> = Vec::with_capacity(words.len());
    let mut parts = Vec::new();
    let number = |w: &str| -> Option<u32> {
        w.parse()
            .ok()
            .filter(|n| *n < 10_000)
            .or_else(|| NUMBERS.iter().find(|(name, _)| *name == w).map(|(_, n)| *n))
    };
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        let next = words.get(i + 1).copied();
        if PART.contains(&w)
            && i > 0
            && let Some(n) = next.and_then(number)
        {
            parts.push(n);
            i += 2;
        } else if let Some(n) = number(w)
            && i > 0
            && next.is_some_and(|n| PART.contains(&n))
        {
            parts.push(n);
            i += 2;
        } else if let Some(n) = w
            .strip_prefix('s')
            .and_then(|n| n.parse().ok())
            .filter(|n| i > 0 && *n < 30)
        {
            parts.push(n);
            i += 1;
        } else if let Some(n) = number(w)
            && i > 0
            && i + 1 == words.len()
            // "One Piece: One", "Me and I": words at the end are words.
            && (w.parse::<u32>().is_ok() || matches!(w, "ii" | "iii" | "iv" | "vi" | "vii" | "viii" | "ix"))
        {
            parts.push(n);
            i += 1;
        } else {
            // A number inside the name belongs to it, and still has to be the same.
            out.push(w);
            i += 1;
        }
    }
    // The first part is often not called so.
    parts.retain(|n| *n != 1);
    parts.sort_unstable();
    (out.join(" "), parts)
}

/// The spellings under which two titles can be found to share a name.
pub(crate) fn keys(raw: &str) -> Vec<String> {
    Name::new(raw).tight
}

/// Other names that sources write into the description, as in "Alternative names: …".
pub fn aliases_in(description: &str) -> Vec<String> {
    const LABELS: &[&str] = &[
        "alternative name",
        "alternative title",
        "alt name",
        "alt title",
        "associated name",
        "other name",
        "other title",
        "also known as",
        "nomi alternativi",
        "titoli alternativi",
        "titolo alternativo",
        "nombres alternativos",
        "titulos alternativos",
        "noms alternatifs",
        "synonyms",
    ];
    let mut out: Vec<String> = Vec::new();
    let mut lines = description
        .lines()
        .map(|l| l.trim().trim_matches(['*', '_', '#', '-', '•', ' ']));
    while let Some(line) = lines.next() {
        let folded = text::fold(line);
        if !LABELS.iter().any(|l| folded.starts_with(l)) {
            continue;
        }
        let Some((_, rest)) = line.split_once([':', '：']) else {
            continue;
        };
        let rest = rest.trim().trim_matches(['*', '_', ' ']);
        let mut list: Vec<String> = Vec::new();
        if rest.is_empty() {
            // One name per line, up to the first empty one.
            for line in lines.by_ref().take_while(|l| !l.is_empty()).take(30) {
                list.push(line.to_owned());
            }
        } else {
            let split: &[char] = if rest.contains([';', '|', '/', '•']) {
                &[';', '|', '/', '•']
            } else {
                &[',', '、']
            };
            list.extend(rest.split(split).map(str::to_owned));
        }
        for name in list {
            let name = name.trim();
            if (2..=300).contains(&name.chars().count())
                && !out.iter().any(|o| o == name)
                && out.len() < 40
            {
                out.push(name.to_owned());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn read(raw: &str) -> (String, Vec<u32>, Vec<Edition>) {
        let n = Name::new(raw);
        (
            n.forms.first().cloned().unwrap_or_default(),
            n.parts,
            n.editions.into_iter().collect(),
        )
    }

    #[test]
    fn marks_come_off_and_names_stay() {
        use Edition::*;
        for (raw, name, parts, editions) in [
            ("One Piece", "one piece", vec![], vec![]),
            (
                "One Piece (Official Colored)",
                "one piece",
                vec![],
                vec![Color],
            ),
            (
                "One Piece - Digital Colored Comics",
                "one piece",
                vec![],
                vec![Color],
            ),
            ("Berserk Deluxe Edition", "berserk", vec![], vec![Omnibus]),
            ("Solo Leveling [ITA]", "solo leveling", vec![], vec![]),
            (
                "Solo Leveling (Novel)",
                "solo leveling",
                vec![],
                vec![Novel],
            ),
            ("[Oshi no Ko]", "oshi no ko", vec![], vec![]),
            (
                "(Naruto) After the rain",
                "after the rain",
                vec![],
                vec![Doujin],
            ),
            ("Color of Happiness", "color of happiness", vec![], vec![]),
            ("Kaiji Part 2", "kaiji", vec![2], vec![]),
            ("Kaiji II", "kaiji", vec![2], vec![]),
            ("Tower of God 2nd Season", "tower of god", vec![2], vec![]),
            ("Tower of God S3", "tower of god", vec![3], vec![]),
            ("Tower of God Part 1", "tower of god", vec![], vec![]),
            ("20th Century Boys", "20th century boys", vec![], vec![]),
            ("86", "86", vec![], vec![]),
            ("Hunter x Hunter (1998)", "hunter x hunter", vec![], vec![]),
            ("ONE PIECE カラー版", "one piece", vec![], vec![Color]),
        ] {
            assert_eq!(read(raw), (name.to_owned(), parts, editions), "{raw}");
        }
    }
    #[test]
    fn names_inside_descriptions() {
        assert_eq!(
            aliases_in(
                "A story.\n\nAlternative Names: Shingeki no Kyojin; 進撃の巨人 ; AoT\nMore."
            ),
            ["Shingeki no Kyojin", "進撃の巨人", "AoT"]
        );
        assert_eq!(
            aliases_in("**Associated Names:**\n- One\n- Two words\n\nThree"),
            ["One", "Two words"]
        );
        assert_eq!(
            aliases_in("Alternative title: Hello, World"),
            ["Hello", "World"]
        );
        assert!(aliases_in("They are also known as: heroes?").is_empty());
    }
    proptest! {
        #[test]
        fn any_name_can_be_read(raw in "\\PC{0,60}") {
            let n = Name::new(&raw);
            prop_assert_eq!(n.is_empty(), n.tight.is_empty());
            let _ = aliases_in(&raw);
        }
    }
}
