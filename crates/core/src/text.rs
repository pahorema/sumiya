//! Text folding, natural ordering, transliteration and similarity.
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Case, width and accents removed: `Ｃａｆé` and `cafe` fold to the same text. Voiced
/// kana keep their mark, because in Japanese it changes the word.
pub fn fold(s: &str) -> String {
    s.nfkd()
        .filter(|c| !is_combining_mark(*c) || matches!(c, '\u{3099}' | '\u{309a}'))
        .nfc()
        .flat_map(char::to_lowercase)
        .collect()
}

/// The form two spellings of one title share: folded, without punctuation, one space
/// between words.
pub fn title_key(s: &str) -> String {
    let folded = fold(s);
    let mut out = String::with_capacity(folded.len());
    for c in folded.chars() {
        if c.is_alphanumeric() || c == 'ー' {
            out.push(c);
        } else if matches!(c, '\'' | '’' | '`') {
            // "Don't" and "dont" are the same word.
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// Sorting key for titles: the title key without a leading article, numbers padded.
pub fn sort_key(s: &str) -> String {
    let key = title_key(s);
    let bare = [
        "the ", "a ", "an ", "il ", "lo ", "la ", "i ", "gli ", "le ", "un ", "una ",
    ]
    .iter()
    .find_map(|article| key.strip_prefix(article))
    .filter(|rest| !rest.is_empty())
    .unwrap_or(&key);
    natural_key(bare)
}

/// Orders `p9` before `p10`: every run of digits is padded to twenty places.
pub fn natural_key(name: &str) -> String {
    let mut key = String::with_capacity(name.len() + 20);
    let mut digits = String::new();
    let flush = |digits: &mut String, key: &mut String| {
        if !digits.is_empty() {
            let bare = digits.trim_start_matches('0');
            for _ in bare.len()..20 {
                key.push('0');
            }
            key.push_str(bare);
            digits.clear();
        }
    };
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            flush(&mut digits, &mut key);
            key.push(c);
        }
    }
    flush(&mut digits, &mut key);
    key
}

const KANA: &[(&str, &str)] = &[
    ("きゃ", "kya"),
    ("きゅ", "kyu"),
    ("きょ", "kyo"),
    ("しゃ", "sha"),
    ("しゅ", "shu"),
    ("しょ", "sho"),
    ("ちゃ", "cha"),
    ("ちゅ", "chu"),
    ("ちょ", "cho"),
    ("にゃ", "nya"),
    ("にゅ", "nyu"),
    ("にょ", "nyo"),
    ("ひゃ", "hya"),
    ("ひゅ", "hyu"),
    ("ひょ", "hyo"),
    ("みゃ", "mya"),
    ("みゅ", "myu"),
    ("みょ", "myo"),
    ("りゃ", "rya"),
    ("りゅ", "ryu"),
    ("りょ", "ryo"),
    ("ぎゃ", "gya"),
    ("ぎゅ", "gyu"),
    ("ぎょ", "gyo"),
    ("じゃ", "ja"),
    ("じゅ", "ju"),
    ("じょ", "jo"),
    ("びゃ", "bya"),
    ("びゅ", "byu"),
    ("びょ", "byo"),
    ("ぴゃ", "pya"),
    ("ぴゅ", "pyu"),
    ("ぴょ", "pyo"),
    ("ふぁ", "fa"),
    ("ふぃ", "fi"),
    ("ふぇ", "fe"),
    ("ふぉ", "fo"),
    ("てぃ", "ti"),
    ("でぃ", "di"),
    ("うぃ", "wi"),
    ("うぇ", "we"),
    ("うぉ", "wo"),
    ("ゔぁ", "va"),
    ("ゔぃ", "vi"),
    ("ゔぇ", "ve"),
    ("ゔぉ", "vo"),
    ("しぇ", "she"),
    ("ちぇ", "che"),
    ("じぇ", "je"),
    ("あ", "a"),
    ("い", "i"),
    ("う", "u"),
    ("え", "e"),
    ("お", "o"),
    ("か", "ka"),
    ("き", "ki"),
    ("く", "ku"),
    ("け", "ke"),
    ("こ", "ko"),
    ("さ", "sa"),
    ("し", "shi"),
    ("す", "su"),
    ("せ", "se"),
    ("そ", "so"),
    ("た", "ta"),
    ("ち", "chi"),
    ("つ", "tsu"),
    ("て", "te"),
    ("と", "to"),
    ("な", "na"),
    ("に", "ni"),
    ("ぬ", "nu"),
    ("ね", "ne"),
    ("の", "no"),
    ("は", "ha"),
    ("ひ", "hi"),
    ("ふ", "fu"),
    ("へ", "he"),
    ("ほ", "ho"),
    ("ま", "ma"),
    ("み", "mi"),
    ("む", "mu"),
    ("め", "me"),
    ("も", "mo"),
    ("や", "ya"),
    ("ゆ", "yu"),
    ("よ", "yo"),
    ("ら", "ra"),
    ("り", "ri"),
    ("る", "ru"),
    ("れ", "re"),
    ("ろ", "ro"),
    ("わ", "wa"),
    ("ゐ", "i"),
    ("ゑ", "e"),
    ("を", "o"),
    ("ん", "n"),
    ("ゔ", "vu"),
    ("が", "ga"),
    ("ぎ", "gi"),
    ("ぐ", "gu"),
    ("げ", "ge"),
    ("ご", "go"),
    ("ざ", "za"),
    ("じ", "ji"),
    ("ず", "zu"),
    ("ぜ", "ze"),
    ("ぞ", "zo"),
    ("だ", "da"),
    ("ぢ", "ji"),
    ("づ", "zu"),
    ("で", "de"),
    ("ど", "do"),
    ("ば", "ba"),
    ("び", "bi"),
    ("ぶ", "bu"),
    ("べ", "be"),
    ("ぼ", "bo"),
    ("ぱ", "pa"),
    ("ぴ", "pi"),
    ("ぷ", "pu"),
    ("ぺ", "pe"),
    ("ぽ", "po"),
    ("ぁ", "a"),
    ("ぃ", "i"),
    ("ぅ", "u"),
    ("ぇ", "e"),
    ("ぉ", "o"),
    ("ゃ", "ya"),
    ("ゅ", "yu"),
    ("ょ", "yo"),
    ("ゎ", "wa"),
];

fn hiragana(c: char) -> char {
    match c {
        'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    }
}
pub fn is_kana(c: char) -> bool {
    matches!(c, 'ぁ'..='ゖ' | 'ァ'..='ヺ' | 'ー')
}
pub fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '々')
}

/// Hepburn romanisation of the kana in `s`. Kanji have no reading here, so a title that
/// contains any yields nothing rather than a misleading fragment.
pub fn romaji(s: &str) -> Option<String> {
    let text: String = s.nfkc().map(hiragana).collect();
    if !text.chars().any(is_kana) || text.chars().any(is_cjk) {
        return None;
    }
    let mut out = String::new();
    let mut rest = text.as_str();
    let mut double = false;
    while let Some(c) = rest.chars().next() {
        if c == 'っ' {
            double = true;
            rest = &rest[c.len_utf8()..];
            continue;
        }
        if c == 'ー' {
            if let Some(v) = out.chars().last().filter(|v| "aiueo".contains(*v)) {
                out.push(v);
            }
            rest = &rest[c.len_utf8()..];
            continue;
        }
        if let Some((kana, latin)) = KANA.iter().find(|(kana, _)| rest.starts_with(kana)) {
            if double {
                out.push(if latin.starts_with("ch") {
                    't'
                } else {
                    latin.chars().next().unwrap_or('t')
                });
            }
            out.push_str(latin);
            rest = &rest[kana.len()..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        double = false;
    }
    Some(out)
}

/// Long vowels are written several ways (`ou`, `ō`, `oo`): one spelling for comparing.
pub fn loose_romaji(s: &str) -> String {
    let key = title_key(s);
    let mut out = String::with_capacity(key.len());
    let mut chars = key.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        while let Some(&n) = chars.peek() {
            if (c == 'o' && matches!(n, 'u' | 'o')) || (c == 'u' && n == 'u') {
                chars.next();
            } else {
                break;
            }
        }
    }
    out
}

/// Whether a word of a title key can be a Japanese word in Latin letters: syllables
/// that end in a vowel or in `n`. "Shoujo" can, "good" cannot.
fn is_romaji(word: &str) -> bool {
    let vowel = |c: char| "aiueo".contains(c);
    let mut open = 0;
    let mut last = 'a';
    for c in word.chars() {
        if vowel(c) {
            open = 0;
        } else if c.is_ascii_lowercase() && !matches!(c, 'l' | 'q' | 'x') {
            open = if last == 'n' { 1 } else { open + 1 };
            // At most three consonants in a row: `tch`, `kky`, `ssh`.
            if open > 3 {
                return false;
            }
        } else {
            return false;
        }
        last = c;
    }
    !word.is_empty() && (vowel(last) || last == 'n')
}

/// Every way a title is likely to be typed: its key, its kana in Latin letters, and
/// either with long vowels written one way. The search index stores all of them and a
/// query is expanded in the same manner, so `ナルト`, `naruto` and `ＮＡＲＵＴＯ` meet, as
/// do `Shōjo` and `shoujo`.
pub fn search_forms(s: &str) -> Vec<String> {
    let key = title_key(s);
    let latin = romaji(s).map(|r| title_key(&r));
    let loose = |key: &str| {
        let words: Vec<String> = key
            .split(' ')
            .map(|w| {
                if is_romaji(w) {
                    loose_romaji(w)
                } else {
                    w.to_owned()
                }
            })
            .collect();
        words.join(" ")
    };
    let mut out: Vec<String> = Vec::with_capacity(3);
    let slack = loose(latin.as_deref().unwrap_or(&key));
    for form in [Some(key), latin, Some(slack)].into_iter().flatten() {
        if !form.is_empty() && !out.contains(&form) {
            out.push(form);
        }
    }
    out
}

fn bigrams(s: &str) -> Vec<(char, char)> {
    let chars: Vec<char> = s.chars().filter(|c| *c != ' ').collect();
    let mut out: Vec<_> = chars.windows(2).map(|w| (w[0], w[1])).collect();
    out.sort_unstable();
    out
}

/// How alike two titles are, from 0 to 1. Compares folded text by shared letter pairs
/// and by edit distance and keeps the kinder answer, so both a swapped word order and
/// a typing slip still score high.
pub fn similarity(a: &str, b: &str) -> f32 {
    let (a, b) = (title_key(a), title_key(b));
    if a.is_empty() || b.is_empty() {
        return 0.;
    }
    if a == b {
        return 1.;
    }
    let (x, y) = (bigrams(&a), bigrams(&b));
    let mut shared = 0;
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        match x[i].cmp(&y[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                shared += 1;
                i += 1;
                j += 1;
            }
        }
    }
    let dice = 2. * shared as f32 / (x.len() + y.len()).max(1) as f32;
    let longest = a.chars().count().max(b.chars().count());
    let edit = 1. - edit_distance(&a, &b) as f32 / longest as f32;
    dice.max(edit).clamp(0., 0.999)
}

/// Optimal string alignment distance: insertions, deletions, substitutions and swaps
/// of neighbours each cost one.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let width = b.len() + 1;
    let mut before = vec![0; width];
    let mut last: Vec<usize> = (0..width).collect();
    let mut row = vec![0; width];
    for i in 1..=a.len() {
        row[0] = i;
        for j in 1..width {
            let same = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (last[j] + 1).min(row[j - 1] + 1).min(last[j - 1] + same);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(before[j - 2] + 1);
            }
            row[j] = best;
        }
        std::mem::swap(&mut before, &mut last);
        std::mem::swap(&mut last, &mut row);
    }
    last[b.len()]
}

/// The chapter number written in a title: `Vol.3 Ch.12.5 - Name` is 12.5. A bare
/// leading or trailing number counts too; a year or a volume does not.
pub fn chapter_number(title: &str) -> Option<f64> {
    let text = strip_volume(&fold(title));
    let number = |s: &str| -> Option<f64> {
        let s = s.trim_start_matches([' ', '.', ':', '#', '-', '_']);
        let end = s
            .char_indices()
            .find(|(i, c)| {
                !(c.is_ascii_digit()
                    || (*c == '.' && s[i + 1..].starts_with(|n: char| n.is_ascii_digit())))
            })
            .map_or(s.len(), |(i, _)| i);
        s[..end].parse().ok()
    };
    for mark in [
        "chapter", "capitolo", "chap", "cap", "ch", "episode", "episodio", "ep", "第", "#",
    ] {
        for (at, _) in text.match_indices(mark) {
            let clean = text[..at]
                .chars()
                .last()
                .is_none_or(|c| !c.is_alphabetic() || is_cjk(c));
            if clean && let Some(n) = number(&text[at + mark.len()..]) {
                return Some(n);
            }
        }
    }
    let mut found = None;
    let mut rest = text.as_str();
    while let Some(at) = rest.find(|c: char| c.is_ascii_digit()) {
        let n = number(&rest[at..])?;
        if !(1900. ..=2100.).contains(&n) {
            found = Some(n);
            break;
        }
        rest = rest[at..].trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    }
    found
}

/// The volume number written in a title: `Vol. 3`, `Volume 3`, `v03`, `Tomo 3`, `第3巻`.
pub fn volume_number(title: &str) -> Option<f64> {
    volume_span(&fold(title)).map(|(_, n)| n)
}
fn strip_volume(folded: &str) -> String {
    match volume_span(folded) {
        Some((span, _)) => format!("{}{}", &folded[..span.start], &folded[span.end..]),
        None => folded.to_owned(),
    }
}
fn volume_span(folded: &str) -> Option<(std::ops::Range<usize>, f64)> {
    for mark in ["volume", "vol", "tomo", "tome", "v"] {
        for (at, _) in folded.match_indices(mark) {
            if folded[..at]
                .chars()
                .last()
                .is_some_and(char::is_alphanumeric)
            {
                continue;
            }
            let tail = &folded[at + mark.len()..];
            let digits = tail.trim_start_matches([' ', '.', '_', '-']);
            let end = digits
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(digits.len());
            if let Ok(n) = digits[..end].parse() {
                let stop = folded.len() - digits.len() + end;
                return Some((at..stop, n));
            }
        }
    }
    let at = folded.find('巻')?;
    let head = &folded[..at];
    let start = head
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()?
        .0;
    Some((start..at + '巻'.len_utf8(), head[start..].parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn folding_and_keys() {
        assert_eq!(fold("Ｃａｆé"), "cafe");
        assert_eq!(fold("ガ"), "ガ");
        assert_eq!(
            title_key("Don't  Toy-With me, Nagatoro!"),
            "dont toy with me nagatoro"
        );
        assert_eq!(
            sort_key("The 7 Deadly Sins"),
            format!("{:0>20} deadly sins", 7)
        );
        assert!(natural_key("ch2/p9.png") < natural_key("ch2/p10.png"));
        assert!(natural_key("ch2/p0009.png") < natural_key("ch2/p10.png"));
    }
    #[test]
    fn transliteration() {
        assert_eq!(romaji("ナルト").as_deref(), Some("naruto"));
        assert_eq!(romaji("ハイキュー!!").as_deref(), Some("haikyuu!!"));
        assert_eq!(romaji("よつばと").as_deref(), Some("yotsubato"));
        assert_eq!(romaji("ガッツ").as_deref(), Some("gattsu"));
        assert_eq!(romaji("進撃の巨人"), None);
        assert_eq!(
            loose_romaji("Shōjo Kakumei"),
            loose_romaji("Shoujo Kakumei")
        );
    }
    #[test]
    fn forms_for_searching() {
        assert_eq!(search_forms("ナルト"), ["ナルト", "naruto"]);
        assert_eq!(search_forms("ＮＡＲＵＴＯ"), ["naruto"]);
        assert_eq!(
            search_forms("Shoujo Kakumei"),
            ["shoujo kakumei", "shojo kakumei"]
        );
        assert_eq!(search_forms("Shōjo Kakumei"), ["shojo kakumei"]);
        assert_eq!(search_forms("One Good Book"), ["one good book"]);
        assert_eq!(search_forms("ガッシュ"), ["ガッシュ", "gasshu"]);
        assert!(search_forms("!?").is_empty());
    }
    #[test]
    fn alike() {
        assert!(similarity("Fullmetal Alchemist", "Full Metal Alchemist") > 0.9);
        assert!(similarity("Berserk", "Bersrek") > 0.7);
        assert!(similarity("One Piece", "Vinland Saga") < 0.3);
        assert_eq!(edit_distance("abcd", "acbd"), 1);
    }
    #[test]
    fn numbers_in_titles() {
        for (title, chapter, volume) in [
            ("Vol.3 Ch.12.5 - The end", Some(12.5), Some(3.)),
            ("Capitolo 7", Some(7.), None),
            ("Episode 104", Some(104.), None),
            ("012 - Title", Some(12.), None),
            ("Berserk v05 (2004)", None, Some(5.)),
            ("第3巻", None, Some(3.)),
            ("Oneshot", None, None),
        ] {
            assert_eq!(chapter_number(title), chapter, "{title}");
            assert_eq!(volume_number(title), volume, "{title}");
        }
    }
    proptest! {
        #[test]
        fn never_panics(s in "\\PC{0,40}", t in "\\PC{0,40}") {
            let k = title_key(&s);
            prop_assert_eq!(title_key(&k), k);
            let v = similarity(&s, &t);
            prop_assert!((0. ..=1.).contains(&v));
            prop_assert!((v - similarity(&t, &s)).abs() < 1e-6);
            let _ = (romaji(&s), search_forms(&s), chapter_number(&s), volume_number(&s), sort_key(&s));
        }
        #[test]
        fn natural_order_matches_numbers(a in 0..100_000u32, b in 0..100_000u32) {
            prop_assert_eq!(natural_key(&format!("p{a}")).cmp(&natural_key(&format!("p{b}"))), a.cmp(&b));
        }
    }
}
