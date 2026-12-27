//! One language: its messages, its plurals, its way of writing numbers.
use crate::ftl::{self, Pattern, Piece, Problem, Style};
use rustc_hash::FxHashMap;
use std::borrow::Cow;

/// Messages that refer to messages; more than this is a circle.
const DEPTH: usize = 8;
/// On Linux a message with the first of these at the end of its name takes the place of the
/// one without: `error-permission-linux` of `error-permission`. Android says the same, unless
/// a message with the second has words of its own. Elsewhere they do not exist.
pub(crate) const VARIANTS: [&str; 2] = ["-linux", "-android"];
const SPOKEN: [bool; 2] = [
    cfg!(any(target_os = "linux", target_os = "android")),
    cfg!(target_os = "android"),
];

/// Where to look for what a language lacks. Asked only then: a complete language does not
/// cost the reading of another one at every start.
pub type Fallback = fn() -> &'static Locale;

pub struct Locale {
    tag: &'static str,
    messages: FxHashMap<&'static str, Pattern>,
    /// Names of commands by identifier, so that looking one up builds no key.
    commands: FxHashMap<&'static str, &'static str>,
    plurals: Plurals,
    pub(crate) decimal: &'static str,
    pub(crate) group: &'static str,
    fallback: Option<Fallback>,
}

/// A value of a message, as text. Whole numbers choose plurals.
pub type Args<'a> = &'a [(&'a str, &'a str)];

impl Locale {
    /// `tag` is a BCP 47 name such as `pt-BR`. The source lives as long as the program:
    /// a language, once loaded, stays.
    pub fn parse(
        tag: &'static str,
        source: &'static str,
        fallback: Option<Fallback>,
    ) -> (Self, Vec<Problem>) {
        let parsed = ftl::parse(source);
        (Self::build(tag, parsed.messages, fallback), parsed.problems)
    }
    fn build(
        tag: &'static str,
        mut messages: FxHashMap<&'static str, Pattern>,
        fallback: Option<Fallback>,
    ) -> Self {
        for (variant, spoken) in VARIANTS.into_iter().zip(SPOKEN) {
            let keys: Vec<(&'static str, &'static str)> = messages
                .keys()
                .filter_map(|key| Some((*key, key.strip_suffix(variant)?)))
                .collect();
            for (key, base) in keys {
                let pattern = messages.remove(key);
                if spoken && let Some(pattern) = pattern {
                    messages.insert(base, pattern);
                }
            }
        }
        let mut commands = FxHashMap::default();
        for (key, pattern) in &mut messages {
            join(pattern);
            if let (Some(id), [Piece::Text(name)]) = (key.strip_prefix("command-"), &pattern[..]) {
                commands.insert(id, *name);
            }
        }
        let sign = |key: &str| match messages.get(key).map(Vec::as_slice) {
            Some([Piece::Text(sign)]) => Some(*sign),
            _ => None,
        };
        let decimal = sign("format-decimal")
            .or_else(|| fallback.map(|f| f().decimal))
            .unwrap_or(".");
        let group = sign("format-group")
            .or_else(|| fallback.map(|f| f().group))
            .unwrap_or(",");
        Self {
            tag,
            commands,
            plurals: Plurals::of(tag),
            decimal,
            group,
            fallback,
            messages,
        }
    }

    pub fn tag(&self) -> &'static str {
        self.tag
    }
    pub fn keys(&self) -> impl Iterator<Item = &'static str> {
        self.messages.keys().copied()
    }
    /// Whether this language, without its fallback, has the message.
    pub fn has(&self, key: &str) -> bool {
        self.messages.contains_key(key)
    }
    /// Variables a message uses, in order, each once.
    pub fn variables(&self, key: &str) -> Vec<&'static str> {
        let (mut names, mut refers) = (Vec::new(), Vec::new());
        if let Some(pattern) = self.messages.get(key) {
            ftl::uses(pattern, &mut names, &mut refers);
        }
        names.sort_unstable();
        names.dedup();
        names
    }
    #[cfg(test)]
    pub(crate) fn refers(&self, key: &str) -> Vec<&'static str> {
        let (mut names, mut refers) = (Vec::new(), Vec::new());
        if let Some(pattern) = self.messages.get(key) {
            ftl::uses(pattern, &mut names, &mut refers);
        }
        refers
    }

    /// The message and the language it was found in, whose plurals apply.
    fn find(&self, key: &str) -> Option<(&Self, &Pattern)> {
        match self.messages.get(key) {
            Some(pattern) => Some((self, pattern)),
            None => self.fallback?().find(key),
        }
    }
    pub(crate) fn known(&self, key: &str) -> Option<Cow<'static, str>> {
        let (home, pattern) = self.find(key)?;
        Some(match &pattern[..] {
            [Piece::Text(text)] => Cow::Borrowed(text),
            _ => {
                let mut out = String::new();
                home.write(&mut out, pattern, &[], 0);
                Cow::Owned(out)
            }
        })
    }
    /// The message, the English one, or the key itself.
    pub fn text(&self, key: &str) -> Cow<'static, str> {
        self.known(key).unwrap_or_else(|| {
            crate::missing(key);
            Cow::Owned(key.to_owned())
        })
    }
    pub fn command(&self, id: &str) -> Cow<'static, str> {
        match self.commands.get(id) {
            Some(name) => Cow::Borrowed(name),
            None => match self.fallback {
                Some(next) => next().command(id),
                None => self.text(&format!("command-{id}")),
            },
        }
    }
    pub fn format(&self, key: &str, args: Args) -> String {
        let Some((home, pattern)) = self.find(key) else {
            crate::missing(key);
            return key.to_owned();
        };
        let mut out = String::with_capacity(48);
        home.write(&mut out, pattern, args, 0);
        out
    }

    fn write(&self, out: &mut String, pattern: &Pattern, args: Args, depth: usize) {
        let value = |name: &str| args.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
        for piece in pattern {
            match piece {
                Piece::Text(text) => out.push_str(text),
                Piece::Variable(name, style) => match value(name) {
                    Some(v) => match self.styled(v, *style) {
                        Some(written) => out.push_str(&written),
                        None => out.push_str(v),
                    },
                    // Visible, so that whoever forgot it notices.
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                },
                Piece::Message(key) => match self.find(key) {
                    Some((home, pattern)) if depth < DEPTH => {
                        home.write(out, pattern, args, depth + 1);
                    }
                    _ => out.push_str(key),
                },
                Piece::Choice {
                    variable,
                    variants,
                    usual,
                } => {
                    let chosen = value(variable).and_then(|v| {
                        let named = |name: &str| variants.iter().position(|(n, _)| *n == name);
                        named(v).or_else(|| named(self.category(v)?))
                    });
                    let (_, pattern) = &variants[chosen.unwrap_or(*usual)];
                    self.write(out, pattern, args, depth);
                }
            }
        }
    }
    /// `None` when the value is shown as it came.
    fn styled(&self, value: &str, style: Style) -> Option<String> {
        match style {
            Style::Plain => None,
            // `12.345` may be ready for an Italian reader: once is enough.
            Style::Number if self.grouped(value).is_some() => None,
            Style::Number => Some(self.number(value.parse().ok()?, 2)),
            Style::Bytes => Some(self.bytes(value.parse().ok()?)),
            Style::Duration => Some(self.duration(value.parse().ok()?)),
        }
    }
    /// The number behind digits already divided into groups, as [`crate::number`] does.
    fn grouped(&self, value: &str) -> Option<u64> {
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let (first, rest) = value.split_once(self.group)?;
        let whole = digits(first)
            && first.len() <= 3
            && rest.split(self.group).all(|g| g.len() == 3 && digits(g));
        let number = || value.replace(self.group, "").parse();
        whole.then(|| number().unwrap_or(u64::MAX))
    }
    /// The plural category of a number, whether plain or already written for the reader.
    fn category(&self, value: &str) -> Option<&'static str> {
        let whole = if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
            Some(value.parse().unwrap_or(u64::MAX))
        } else {
            self.grouped(value)
        };
        match whole {
            Some(n) => Some(self.plurals.category(n)),
            None => value.parse::<f64>().is_ok().then_some("other"),
        }
    }

    /// At most `decimals` of them, without zeroes at the end.
    pub(crate) fn number(&self, value: f64, decimals: usize) -> String {
        if !value.is_finite() {
            return "–".to_owned();
        }
        let plain = format!("{:.decimals$}", value.abs());
        let (whole, part) = plain.split_once('.').unwrap_or((&plain, ""));
        let part = part.trim_end_matches('0');
        let mut out = String::with_capacity(plain.len() + 4);
        if value < 0. && (part.bytes().chain(whole.bytes()).any(|b| b != b'0')) {
            out.push('−');
        }
        for (i, digit) in whole.char_indices() {
            if i > 0 && (whole.len() - i).is_multiple_of(3) {
                out.push_str(self.group);
            }
            out.push(digit);
        }
        if !part.is_empty() {
            out.push_str(self.decimal);
            out.push_str(part);
        }
        out
    }

    /// Longer words with accents, in brackets: shows text that was forgotten in the code
    /// and layouts that have no room to spare.
    pub(crate) fn pseudo(&self, tag: &'static str) -> Self {
        fn change(pattern: &Pattern) -> Pattern {
            let mut out: Pattern = pattern
                .iter()
                .map(|piece| match piece {
                    Piece::Text(text) => Piece::Text(leak(accented(text))),
                    Piece::Choice {
                        variable,
                        variants,
                        usual,
                    } => Piece::Choice {
                        variable,
                        variants: variants.iter().map(|(n, p)| (*n, change(p))).collect(),
                        usual: *usual,
                    },
                    other => other.clone(),
                })
                .collect();
            out.insert(0, Piece::Text("["));
            out.push(Piece::Text("]"));
            out
        }
        let messages = self
            .messages
            .iter()
            // How things are written, not words.
            .map(|(key, p)| {
                (
                    *key,
                    if key.starts_with("format-") {
                        p.clone()
                    } else {
                        change(p)
                    },
                )
            })
            .collect();
        Self::build(tag, messages, self.fallback)
    }
}

fn accented(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        out.push(match c {
            'a' => 'å',
            'e' => 'é',
            'i' => 'î',
            'o' => 'ö',
            'u' => 'û',
            'n' => 'ñ',
            'c' => 'ç',
            's' => 'š',
            'y' => 'ý',
            'A' => 'Å',
            'E' => 'É',
            'I' => 'Î',
            'O' => 'Ö',
            'U' => 'Û',
            'S' => 'Š',
            'C' => 'Ç',
            c => c,
        });
        // Vowels twice make words about a third longer, as German does.
        if "aeiou".contains(c) {
            out.push('~');
        }
    }
    out
}

/// Languages live as long as the program, so their text can be lent for ever.
pub(crate) fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// Pieces of text that follow each other become one.
fn join(pattern: &mut Pattern) {
    for piece in pattern.iter_mut() {
        if let Piece::Choice { variants, .. } = piece {
            variants.iter_mut().for_each(|(_, p)| join(p));
        }
    }
    let text = |p: &Piece| matches!(p, Piece::Text(_));
    if !pattern.windows(2).any(|w| text(&w[0]) && text(&w[1])) {
        return;
    }
    let (mut out, mut run) = (Pattern::new(), String::new());
    for piece in pattern.drain(..) {
        if let Piece::Text(more) = piece {
            run.push_str(more);
            continue;
        }
        if !run.is_empty() {
            out.push(Piece::Text(leak(std::mem::take(&mut run))));
        }
        out.push(piece);
    }
    if !run.is_empty() {
        out.push(Piece::Text(leak(run)));
    }
    *pattern = out;
}

/// How a language counts whole things, after the rules Unicode publishes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plurals {
    /// Nouns do not change.
    None,
    One,
    /// Zero is singular too.
    ZeroOne,
    Russian,
    Polish,
    Czech,
    Romanian,
    Arabic,
}
impl Plurals {
    fn of(tag: &str) -> Self {
        let language = tag.split('-').next().unwrap_or(tag).to_ascii_lowercase();
        // European Portuguese counts like English, Brazilian like French.
        if tag.eq_ignore_ascii_case("pt-PT") {
            return Self::One;
        }
        match language.as_str() {
            "ja" | "ko" | "zh" | "vi" | "th" | "id" | "ms" | "lo" | "my" => Self::None,
            "fr" | "pt" | "hy" | "hi" | "bn" | "fa" => Self::ZeroOne,
            "ru" | "uk" | "be" | "sr" | "hr" | "bs" => Self::Russian,
            "pl" => Self::Polish,
            "cs" | "sk" => Self::Czech,
            "ro" => Self::Romanian,
            "ar" => Self::Arabic,
            _ => Self::One,
        }
    }
    fn category(self, n: u64) -> &'static str {
        let (ten, hundred) = (n % 10, n % 100);
        let few = (2..=4).contains(&ten) && !(12..=14).contains(&hundred);
        match self {
            Self::None => "other",
            Self::One if n == 1 => "one",
            Self::ZeroOne if n <= 1 => "one",
            Self::Russian if ten == 1 && hundred != 11 => "one",
            Self::Russian | Self::Polish if few => "few",
            Self::Polish if n == 1 => "one",
            Self::Russian | Self::Polish => "many",
            Self::Czech if n == 1 => "one",
            Self::Czech if (2..=4).contains(&n) => "few",
            Self::Romanian if n == 1 => "one",
            Self::Romanian if n == 0 || (1..=19).contains(&hundred) => "few",
            Self::Arabic => match (n, hundred) {
                (0, _) => "zero",
                (1, _) => "one",
                (2, _) => "two",
                (_, 3..=10) => "few",
                (_, 11..=99) => "many",
                _ => "other",
            },
            _ => "other",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locale(tag: &'static str, source: &'static str) -> Locale {
        let (locale, problems) = Locale::parse(tag, source, None);
        assert_eq!(problems, []);
        locale
    }
    const IT: &str = "format-decimal = ,\nformat-group = .\n\
        n = { $count ->\n  [0] niente\n  [one] { $count } capitolo\n *[other] { NUMBER($count) } capitoli\n }\n\
        s = { $how ->\n  [up] su\n *[down] giù\n }\nall = { s }, { n }\nlines =\n  Uno\n  due\n\
        command-open = Apri\nloop = { loop }\n";

    #[test]
    fn values_choose_and_fill() {
        let it = locale("it", IT);
        for (count, text) in [
            ("0", "niente"),
            ("1", "1 capitolo"),
            ("2", "2 capitoli"),
            ("12345", "12.345 capitoli"),
            // Already written for the reader.
            ("12.345", "12.345 capitoli"),
            ("1.5", "1,5 capitoli"),
        ] {
            assert_eq!(it.format("n", &[("count", count)]), text);
        }
        assert_eq!(
            it.format("all", &[("how", "up"), ("count", "1")]),
            "su, 1 capitolo"
        );
        assert_eq!(it.format("s", &[]), "giù");
        assert_eq!(it.format("n", &[]), "{count} capitoli");
        assert!(matches!(it.text("lines"), Cow::Borrowed("Uno\ndue")));
        assert!(matches!(it.command("open"), Cow::Borrowed("Apri")));
        assert_eq!(it.command("nowhere"), "command-nowhere");
        assert_eq!(it.text("nothing"), "nothing");
        assert_eq!(it.text("loop"), "loop");
        assert_eq!(it.variables("all"), Vec::<&str>::new());
        assert_eq!(it.variables("n"), ["count"]);
    }
    #[test]
    fn values_are_written_by_the_language() {
        let mut messages = FxHashMap::default();
        for (key, style) in [
            ("n", Style::Number),
            ("b", Style::Bytes),
            ("d", Style::Duration),
        ] {
            messages.insert(key, vec![Piece::Variable("x", style)]);
        }
        let l = Locale::build("it", messages, Some(|| crate::embedded(crate::IT)));
        for (key, value, text) in [
            ("n", "1234567.5", "1.234.567,5"),
            ("b", "3221225472", "3 GB"),
            ("d", "8100", "2 h 15 min"),
            // Not a number: shown as it came.
            ("b", "molti", "molti"),
            ("d", "-3", "-3"),
        ] {
            assert_eq!(l.format(key, &[("x", value)]), text);
        }
    }
    #[test]
    fn english_fills_the_gaps_with_its_own_plurals() {
        fn english() -> &'static Locale {
            static EN: std::sync::LazyLock<Locale> = std::sync::LazyLock::new(|| {
                locale("en", "a = { $n ->\n [one] one\n *[other] many\n }\nb = B")
            });
            &EN
        }
        let (ja, _) = Locale::parse("ja", "b = び", Some(english));
        assert_eq!(ja.format("a", &[("n", "1")]), "one");
        assert_eq!((ja.text("b"), ja.has("a")), ("び".into(), false));
        assert_eq!(ja.decimal, ".");
    }
    #[test]
    fn numbers() {
        let it = locale("it", IT);
        for (n, text) in [
            (0., "0"),
            (-0.001, "0"),
            (10.5, "10,5"),
            (999., "999"),
            (1234.567, "1.234,57"),
            (-1_000_000., "−1.000.000"),
            (f64::NAN, "–"),
        ] {
            assert_eq!(it.number(n, 2), text);
        }
    }
    #[test]
    fn plurals_of_other_languages() {
        for (tag, wanted) in [
            ("ja", ["other"; 6]),
            ("fr", ["one", "one", "other", "other", "other", "other"]),
            (
                "pt-PT",
                ["other", "one", "other", "other", "other", "other"],
            ),
            ("ru", ["many", "one", "few", "many", "many", "one"]),
            ("pl", ["many", "one", "few", "many", "many", "many"]),
            ("cs", ["other", "one", "few", "other", "other", "other"]),
            ("ro", ["few", "one", "few", "few", "few", "other"]),
            ("ar", ["zero", "one", "two", "few", "many", "many"]),
        ] {
            let got = [0, 1, 2, 5, 11, 21].map(|n| Plurals::of(tag).category(n));
            assert_eq!(got, wanted, "{tag}");
        }
    }
    #[test]
    fn the_test_language_is_longer_and_keeps_its_values() {
        let en: Locale = locale(
            "en",
            "a = Read { $n ->\n [one] page\n *[other] pages\n }\nformat-group = ,",
        );
        let odd = en.pseudo("qps-ploc");
        assert_eq!(odd.format("a", &[("n", "2")]), "[Ré~å~d [på~gé~š]]");
        assert_eq!(odd.group, ",");
    }
}
