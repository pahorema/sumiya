//! Text to the pieces the network knows, and back. The vocabulary is read from the
//! `tokenizer.json` published with the weights.
use regex::Regex;
use serde::Deserialize;
use std::{collections::HashMap, path::Path};
use sumiya_core::{Context, ErrorKind, Result, ensure};

#[derive(Deserialize)]
struct File {
    added_tokens: Vec<Added>,
    model: Model,
}
#[derive(Deserialize)]
struct Added {
    id: u32,
    content: String,
}
#[derive(Deserialize)]
struct Model {
    vocab: HashMap<String, u32>,
    merges: Vec<Merge>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Merge {
    Pair(String, String),
    Line(String),
}

pub struct Tokens {
    /// Token of every single byte. Bytes no text contains may have none.
    bytes: [Option<u32>; 256],
    /// Two neighbours that become one: how early, and what.
    merges: HashMap<(u32, u32), (u32, u32)>,
    /// Bytes of every token; empty for the marks.
    pieces: Vec<Vec<u8>>,
    marks: HashMap<String, u32>,
    words: Regex,
}

/// Bytes are written as visible letters in the vocabulary.
fn letters() -> [char; 256] {
    let mut table = ['\0'; 256];
    let mut next = 256;
    for (byte, slot) in table.iter_mut().enumerate() {
        *slot = if matches!(byte, 33..=126 | 161..=172 | 174..=255) {
            char::from(byte as u8)
        } else {
            next += 1;
            char::from_u32(next - 1).unwrap_or('\0')
        };
    }
    table
}

impl Tokens {
    pub fn read(file: &Path) -> Result<Self> {
        Self::parse(&std::fs::read(file)?)
    }
    fn parse(raw: &[u8]) -> Result<Self> {
        let file: File = serde_json::from_slice(raw)?;
        let size = file
            .model
            .vocab
            .values()
            .chain(file.added_tokens.iter().map(|a| &a.id))
            .max()
            .map_or(0, |n| *n as usize + 1);
        ensure!(size <= 1 << 20, Unsupported, "vocabulary of {size} tokens");
        let table = letters();
        let back: HashMap<char, u8> = (0..=255).map(|b| (table[usize::from(b)], b)).collect();
        let mut pieces = vec![Vec::new(); size];
        for (text, id) in &file.model.vocab {
            pieces[*id as usize] = text.chars().filter_map(|c| back.get(&c).copied()).collect();
        }
        let marks: HashMap<String, u32> = file
            .added_tokens
            .into_iter()
            .map(|a| (a.content, a.id))
            .collect();
        for id in marks.values() {
            pieces[*id as usize].clear();
        }
        let id = |text: &str| file.model.vocab.get(text).copied();
        let bytes = table.map(|letter| id(letter.encode_utf8(&mut [0; 4])));
        ensure!(
            bytes[..127].iter().flatten().count() > 90,
            Unsupported,
            "not a vocabulary of bytes"
        );
        let mut merges = HashMap::with_capacity(file.model.merges.len());
        for (rank, merge) in file.model.merges.iter().enumerate() {
            let (a, b) = match merge {
                Merge::Pair(a, b) => (a.as_str(), b.as_str()),
                Merge::Line(line) => line
                    .split_once(' ')
                    .or_kind(ErrorKind::Corrupt, "a merge of one piece")?,
            };
            if let (Some(x), Some(y), Some(joined)) = (id(a), id(b), id(&format!("{a}{b}"))) {
                merges.entry((x, y)).or_insert((rank as u32, joined));
            }
        }
        Ok(Self {
            bytes,
            merges,
            pieces,
            marks,
            words: Regex::new(concat!(
                r##"^(?:[!"#$%&'()*+,\-./:;<=>?@\[\\\]^_`{|}~][A-Za-z]+"##,
                r"|[^\r\n\p{L}\p{P}\p{S}]?[\p{L}\p{M}]+",
                r"| ?[\p{P}\p{S}]+[\r\n]*",
                r"|\s*[\r\n]+)",
            ))
            .or_kind(ErrorKind::Internal, "word pattern")?,
        })
    }

    pub fn mark(&self, name: &str) -> Result<u32> {
        self.marks
            .get(name)
            .copied()
            .or_kind(ErrorKind::Corrupt, format!("the vocabulary has no {name}"))
    }
    pub fn encode(&self, text: &str) -> Vec<u32> {
        self.prefix(text, usize::MAX)
    }

    /// Stop at a word boundary once we have enough tokens. No merge can
    /// cross that boundary, so this gives the same prefix as encoding it all.
    pub fn prefix(&self, text: &str, enough: usize) -> Vec<u32> {
        let mut out = Vec::new();
        for (part, kind) in runs(text) {
            match kind {
                Run::Number | Run::East => self.word(part, &mut out),
                Run::Words => self.words(part, &mut out, enough),
            }
            if out.len() >= enough {
                break;
            }
        }
        out
    }
    /// A byte-level token may end partway through a character. A prompt must
    /// stop before that character rather than feed the network a broken prefix.
    pub fn truncate(&self, ids: &mut Vec<u32>, mut limit: usize) {
        if ids.len() <= limit {
            return;
        }
        while limit > 0
            && self.pieces[ids[limit] as usize]
                .first()
                .is_some_and(|b| b & 0xc0 == 0x80)
        {
            limit -= 1;
        }
        ids.truncate(limit);
    }
    fn words(&self, mut text: &str, out: &mut Vec<u32>, enough: usize) {
        while let Some(first) = text.chars().next() {
            let length = if let Some(found) = self.words.find(text) {
                found.end()
            } else if first.is_whitespace() {
                // All the blanks but the one that belongs to the next word.
                let blanks = text.len() - text.trim_start().len();
                let last = text[..blanks].chars().next_back().map_or(0, char::len_utf8);
                if blanks == text.len() || blanks == last {
                    blanks
                } else {
                    blanks - last
                }
            } else {
                first.len_utf8()
            };
            let (word, rest) = text.split_at(length);
            self.word(word, out);
            if out.len() >= enough {
                break;
            }
            text = rest;
        }
    }
    /// Join neighbours in the order the vocabulary was learnt.
    fn word(&self, word: &str, out: &mut Vec<u32>) {
        let start = out.len();
        out.extend(word.bytes().filter_map(|b| self.bytes[usize::from(b)]));
        while let Some((_, joined, at)) = out[start..]
            .windows(2)
            .enumerate()
            .filter_map(|(i, pair)| {
                self.merges
                    .get(&(pair[0], pair[1]))
                    .map(|(rank, to)| (*rank, *to, i))
            })
            .min_by_key(|(rank, _, i)| (*rank, *i))
        {
            out[start + at] = joined;
            out.remove(start + at + 1);
        }
    }
    pub fn decode(&self, ids: &[u32]) -> String {
        let raw: Vec<u8> = ids
            .iter()
            .filter_map(|id| self.pieces.get(*id as usize))
            .flatten()
            .copied()
            .collect();
        String::from_utf8_lossy(&raw).into_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Run {
    Number,
    East,
    Words,
}

/// The first two splits in the published tokenizer: numbers (three characters
/// at a time), then consecutive Han or kana. Only the rest needs the word regex.
fn runs(text: &str) -> impl Iterator<Item = (&str, Run)> {
    let kind = |c: char| match c {
        c if c.is_numeric() => Run::Number,
        '\u{4e00}'..='\u{9fa5}' | '\u{3040}'..='\u{30ff}' => Run::East,
        _ => Run::Words,
    };
    let mut chars = text.char_indices().peekable();
    std::iter::from_fn(move || {
        let (start, first) = chars.next()?;
        let run = kind(first);
        let mut count = 1;
        while (run != Run::Number || count < 3) && chars.next_if(|(_, c)| kind(*c) == run).is_some()
        {
            count += 1;
        }
        let end = chars.peek().map_or(text.len(), |(i, _)| *i);
        Some((&text[start..end], run))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn small() -> Tokens {
        let table = letters();
        let mut vocab: HashMap<String, u32> =
            (0..256).map(|b| (table[b].to_string(), b as u32)).collect();
        for (i, word) in ["he", "ll", "hell", "hello", "Ġw", "Ġwo"]
            .iter()
            .enumerate()
        {
            vocab.insert((*word).to_owned(), 256 + i as u32);
        }
        let file = serde_json::json!({
            "added_tokens": [{"id": 300, "content": "<end>"}],
            "model": {"vocab": vocab, "merges": ["h e", "l l", ["he", "ll"], "hell o", "Ġ w", "Ġw o"]},
        });
        Tokens::parse(&serde_json::to_vec(&file).unwrap()).unwrap()
    }
    #[test]
    fn prompt_limits_keep_complete_characters() {
        let t = small();
        let text = "hello漢é!";
        for (limit, expected) in [
            (0, ""),
            (2, "hello"),
            (3, "hello"),
            (4, "hello漢"),
            (5, "hello漢"),
            (6, "hello漢é"),
            (7, text),
        ] {
            let mut ids = t.encode(text);
            t.truncate(&mut ids, limit);
            assert_eq!(t.decode(&ids), expected);
        }
    }

    #[test]
    fn joins_in_the_order_learnt() {
        let t = small();
        assert_eq!(t.encode("hello wo"), [259, 261]);
        assert_eq!(t.encode("hell").len(), 1);
        assert_eq!(t.mark("<end>").unwrap(), 300);
        assert_eq!(t.decode(&[259, 261, 300]), "hello wo");
        assert_eq!(
            runs("a1234567b").map(|(s, _)| s).collect::<Vec<_>>(),
            ["a", "123", "456", "7", "b"]
        );
        assert_eq!(
            runs("漢字kana").collect::<Vec<_>>(),
            [("漢字", Run::East), ("kana", Run::Words)]
        );
    }

    #[test]
    fn shortened_input_has_the_same_tokens_as_the_full_line() {
        let t = small();
        let text = "hello wo漢１２３4かな! hello wo…";
        let full = t.encode(text);
        for n in 1..=full.len() {
            let prefix = t.prefix(text, n);
            assert_eq!(prefix[..n], full[..n]);
            assert_eq!(prefix, full[..prefix.len()]);
        }
    }
    proptest! {
        #[test]
        fn text_survives(text in "[a-z 0-9.,!?\n漢字かなカナ가나é…]{0,60}") {
            let t = small();
            prop_assert_eq!(t.decode(&t.encode(&text)), text);
        }
    }
}
