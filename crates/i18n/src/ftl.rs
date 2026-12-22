//! A reader for the part of Fluent that Sumiya's messages use: text, variables, plural and
//! literal choices, references to other messages.
//!
//! Values can be written by the language itself: `NUMBER($n)` with its separators,
//! `BYTES($n)` as a size, `DURATION($n)` from seconds. Attributes and terms are left out. Files written for
//! this reader are valid Fluent, which a test checks, so the usual editors open them.
//! Text that needs no work at run time stays a slice of the file.
use rustc_hash::FxHashMap;

pub type Pattern = Vec<Piece>;

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text(&'static str),
    Variable(&'static str, Style),
    Message(&'static str),
    Choice {
        variable: &'static str,
        /// Tried in order: a word, a number or a plural category.
        variants: Vec<(&'static str, Pattern)>,
        usual: usize,
    },
}

/// How a value is written. All but the first want a number and leave anything else alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// `{ $name }`
    Plain,
    /// `{ NUMBER($name) }`
    Number,
    /// `{ BYTES($name) }`
    Bytes,
    /// `{ DURATION($name) }`
    Duration,
}
const STYLES: [(&str, Style); 3] = [
    ("NUMBER(", Style::Number),
    ("BYTES(", Style::Bytes),
    ("DURATION(", Style::Duration),
];

/// Something wrong in a file, by line. The rest of the file is still used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub what: String,
}

/// Choices inside choices; more than this is a mistake or an attack.
const DEPTH: usize = 4;

pub struct Parsed {
    pub messages: FxHashMap<&'static str, Pattern>,
    pub problems: Vec<Problem>,
}

pub fn parse(source: &'static str) -> Parsed {
    let mut parsed = Parsed {
        messages: FxHashMap::default(),
        problems: Vec::new(),
    };
    // Editors on Windows may put a mark at the start.
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    parsed.messages.reserve(source.len() / 48);
    let mut lines = Lines {
        source,
        at: 0,
        line: 0,
    };
    while let Some(line) = lines.next() {
        let number = lines.line;
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let mut wrong = |line: usize, what: String| parsed.problems.push(Problem { line, what });
        let Some((key, _)) = line.split_once('=') else {
            wrong(number, format!("neither a message nor a comment: {line}"));
            continue;
        };
        let key = key.trim_end();
        if !valid_key(key) {
            wrong(number, format!("not a key: {key}"));
            continue;
        }
        // The value goes on while lines are indented. Blank lines belong to it only when
        // more of it follows.
        let mut end = lines.at - line_end(source, lines.at);
        let start = end - line.len() + line.find('=').unwrap_or(0) + 1;
        loop {
            let (back, back_line) = (lines.at, lines.line);
            let mut more = None;
            while let Some(next) = lines.next() {
                if next.trim().is_empty() {
                    continue;
                }
                if next.starts_with([' ', '\t']) || next.starts_with('}') {
                    more = Some(lines.at - line_end(source, lines.at));
                }
                break;
            }
            match more {
                Some(at) => end = at,
                None => {
                    (lines.at, lines.line) = (back, back_line);
                    break;
                }
            }
        }
        let mut reader = Reader {
            rest: &source[start..end],
            depth: 0,
        };
        match reader.pattern(false) {
            Ok(value) if value.is_empty() => wrong(number, format!("empty message: {key}")),
            Ok(value) => {
                if parsed.messages.insert(key, value).is_some() {
                    parsed.problems.push(Problem {
                        line: number,
                        what: format!("written twice: {key}"),
                    });
                }
            }
            Err(what) => wrong(number, format!("{key}: {what}")),
        }
    }
    parsed
}

struct Lines {
    source: &'static str,
    /// Where the next line starts.
    at: usize,
    line: usize,
}
impl Lines {
    fn next(&mut self) -> Option<&'static str> {
        let rest = &self.source[self.at..];
        if rest.is_empty() {
            return None;
        }
        self.line += 1;
        let end = rest.find('\n').map_or(rest.len(), |i| i + 1);
        self.at += end;
        Some(&rest[..end - line_end(rest, end)])
    }
}
/// Length of the line break that ends just before `at`.
fn line_end(source: &str, at: usize) -> usize {
    match source.as_bytes()[..at] {
        [.., b'\r', b'\n'] => 2,
        [.., b'\n'] => 1,
        _ => 0,
    }
}
fn valid_key(key: &str) -> bool {
    key.starts_with(|c: char| c.is_ascii_alphabetic())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

struct Reader {
    rest: &'static str,
    depth: usize,
}
impl Reader {
    /// Text and placeables up to the end, or up to the next variant inside a choice.
    fn pattern(&mut self, variant: bool) -> Result<Pattern, String> {
        let mut out = Pattern::new();
        self.rest = self.rest.trim_start();
        let mut start = true;
        // Whether the last piece was written bare: quoted spaces are there on purpose.
        let mut bare = false;
        while !self.rest.is_empty() {
            let stop = self.rest.find(['{', '}', '\n']).unwrap_or(self.rest.len());
            if stop > 0 {
                out.push(Piece::Text(&self.rest[..stop]));
                self.rest = &self.rest[stop..];
                (start, bare) = (false, true);
            }
            match self.rest.as_bytes().first() {
                Some(b'{') => {
                    self.rest = &self.rest[1..];
                    out.push(self.placeable()?);
                    (start, bare) = (false, false);
                }
                Some(b'}') if variant => break,
                Some(b'}') => return Err("a brace that closes nothing".to_owned()),
                Some(_) => {
                    // A line break. The spaces that indent the next line are not text.
                    let next = self.rest.trim_start();
                    if variant && (next.starts_with(['[', '*', '}'])) {
                        self.rest = next;
                        break;
                    }
                    let breaks = self.rest[..self.rest.len() - next.len()]
                        .matches('\n')
                        .count();
                    if bare && let Some(Piece::Text(last)) = out.last_mut() {
                        *last = last.trim_end();
                    }
                    if !start && !next.is_empty() {
                        bare = false;
                        out.push(Piece::Text(BREAKS.get(..breaks).unwrap_or(BREAKS)));
                    }
                    self.rest = next;
                }
                None => {}
            }
        }
        if bare && let Some(Piece::Text(last)) = out.last_mut() {
            *last = last.trim_end();
            if last.is_empty() {
                out.pop();
            }
        }
        Ok(out)
    }

    fn placeable(&mut self) -> Result<Piece, String> {
        self.rest = self.rest.trim_start();
        if let Some(rest) = self.rest.strip_prefix('"') {
            let end = rest.find(['"', '\\', '\n']).ok_or("text without an end")?;
            if !rest[end..].starts_with('"') {
                return Err("escapes are not supported".to_owned());
            }
            self.rest = &rest[end + 1..];
            self.close()?;
            return Ok(Piece::Text(&rest[..end]));
        }
        for (call, style) in STYLES {
            let Some(rest) = self.rest.strip_prefix(call) else {
                continue;
            };
            self.rest = rest
                .trim_start()
                .strip_prefix('$')
                .ok_or("a function needs a variable")?;
            let name = self.name()?;
            self.rest = self
                .rest
                .trim_start()
                .strip_prefix(')')
                .ok_or("a function takes one variable")?;
            self.close()?;
            return Ok(Piece::Variable(name, style));
        }
        if let Some(rest) = self.rest.strip_prefix('$') {
            self.rest = rest;
            let name = self.name()?;
            self.rest = self.rest.trim_start();
            if let Some(rest) = self.rest.strip_prefix("->") {
                self.rest = rest;
                return self.choice(name);
            }
            self.close()?;
            return Ok(Piece::Variable(name, Style::Plain));
        }
        let name = self.name()?;
        self.close()?;
        Ok(Piece::Message(name))
    }
    fn choice(&mut self, variable: &'static str) -> Result<Piece, String> {
        self.depth += 1;
        if self.depth > DEPTH {
            return Err("too many choices inside each other".to_owned());
        }
        let (mut variants, mut usual) = (Vec::new(), None);
        loop {
            self.rest = self.rest.trim_start();
            if self.rest.starts_with('}') {
                self.close()?;
                break;
            }
            if let Some(rest) = self.rest.strip_prefix('*') {
                self.rest = rest;
                if usual.replace(variants.len()).is_some() {
                    return Err("two usual variants".to_owned());
                }
            }
            let rest = self
                .rest
                .strip_prefix('[')
                .ok_or("a variant starts with [")?;
            let end = rest.find(']').ok_or("a variant name without ]")?;
            self.rest = &rest[end + 1..];
            variants.push((rest[..end].trim(), self.pattern(true)?));
        }
        self.depth -= 1;
        Ok(Piece::Choice {
            variable,
            variants,
            usual: usual.ok_or("no usual variant, marked with *")?,
        })
    }
    fn name(&mut self) -> Result<&'static str, String> {
        let end = self
            .rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(end);
        if !valid_key(name) {
            return Err("a name was expected".to_owned());
        }
        self.rest = rest;
        Ok(name)
    }
    fn close(&mut self) -> Result<(), String> {
        self.rest = self
            .rest
            .trim_start()
            .strip_prefix('}')
            .ok_or("a placeable without }")?;
        Ok(())
    }
}
const BREAKS: &str = "\n\n\n\n";

/// Every variable a pattern may ask for, and every message it refers to.
pub fn uses(
    pattern: &Pattern,
    variables: &mut Vec<&'static str>,
    messages: &mut Vec<&'static str>,
) {
    for piece in pattern {
        match piece {
            Piece::Text(_) => {}
            Piece::Variable(name, _) => variables.push(name),
            Piece::Message(name) => messages.push(name),
            Piece::Choice {
                variable, variants, ..
            } => {
                variables.push(variable);
                for (_, pattern) in variants {
                    uses(pattern, variables, messages);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn one(source: &'static str) -> Pattern {
        let parsed = parse(source);
        assert_eq!(parsed.problems, []);
        parsed.messages["a"].clone()
    }
    #[test]
    fn text_and_placeables() {
        assert_eq!(one("# c\na = Ciao mondo  \n"), [Piece::Text("Ciao mondo")]);
        assert_eq!(
            one("a =\n    Uno\n    due\r\n\n    tre\nb = x"),
            [
                Piece::Text("Uno"),
                Piece::Text("\n"),
                Piece::Text("due"),
                Piece::Text("\n\n"),
                Piece::Text("tre"),
            ]
        );
        assert_eq!(
            one("a = { $n } di { NUMBER($all) }{ \" \" }{ b }\nb = x"),
            [
                Piece::Variable("n", Style::Plain),
                Piece::Text(" di "),
                Piece::Variable("all", Style::Number),
                Piece::Text(" "),
                Piece::Message("b"),
            ]
        );
    }
    #[test]
    fn choices() {
        let expected = vec![Piece::Choice {
            variable: "n",
            variants: vec![
                ("0", vec![Piece::Text("nessuno")]),
                (
                    "one",
                    vec![Piece::Variable("n", Style::Plain), Piece::Text(" capitolo")],
                ),
                (
                    "other",
                    vec![Piece::Variable("n", Style::Plain), Piece::Text(" capitoli")],
                ),
            ],
            usual: 2,
        }];
        let source = "a = { $n ->\n    [0] nessuno\n    [one] { $n } capitolo\n   *[other] { $n } capitoli\n}\n";
        assert_eq!(one(source), expected);
        assert_eq!(
            one(
                "a = { $n ->\n    [0] nessuno\n    [one] { $n } capitolo\n   *[other] { $n } capitoli\n    }\nb = x"
            ),
            expected
        );
    }
    #[test]
    fn mistakes_are_reported_and_skipped() {
        let parsed = parse(
            "a = uno\njunk\nb = { $x\nc = }\na = due\nd =\ne = { $n ->\n  [one] x\n}\nf = bene\n",
        );
        let lines: Vec<usize> = parsed.problems.iter().map(|p| p.line).collect();
        assert_eq!(lines, [2, 3, 4, 5, 6, 7]);
        assert_eq!(parsed.messages["f"], [Piece::Text("bene")]);
    }
    proptest! {
        #[test]
        fn nothing_makes_it_panic(source in "([a-z ={}$*\\[\\]>\"é-]|\n|\r\n){0,120}") {
            parse(Box::leak(source.into_boxed_str()));
        }
    }
}
