//! Cutting a sentence into words, and how their characters are read.
use super::{Dictionary, Hit, Word, hiragana};
use std::collections::HashMap;
use sumiya_core::{
    Result,
    text::{is_cjk, is_kana},
};

/// A word of a sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    /// In characters.
    pub from: usize,
    pub length: usize,
    /// Entry of the dictionary and the form it is listed under.
    pub(super) entry: Option<(i64, String)>,
}
/// How some characters are read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ruby {
    /// In characters.
    pub from: usize,
    pub length: usize,
    pub reading: String,
}

const PARTICLES: &[&str] = &[
    "は",
    "が",
    "を",
    "に",
    "へ",
    "と",
    "で",
    "も",
    "の",
    "や",
    "か",
    "な",
    "ね",
    "よ",
    "ぞ",
    "ぜ",
    "さ",
    "わ",
    "だ",
    "から",
    "まで",
    "より",
    "だけ",
    "しか",
    "など",
    "って",
    "けど",
    "のに",
    "ので",
    "なら",
    "です",
    "ます",
    "だった",
    "でした",
    "には",
    "では",
    "とは",
    "じゃ",
    "たち",
    "さん",
    "ちゃん",
    "くん",
    "さま",
];

/// How unlikely a word is at this place. The sentence is cut where the sum is least.
fn cost(piece: &str, hit: Option<&Hit>, changed: usize) -> f32 {
    let length = piece.chars().count() as f32;
    let kana = piece.chars().all(is_kana);
    let Some(hit) = hit else {
        return 14. + 9. * length;
    };
    if PARTICLES.contains(&piece) && changed == 0 {
        return 7. - length * 0.8;
    }
    let (mut cost, rank) = (10., hit.rank / 64);
    // Rare words, rare spellings, and kana for a word usually written otherwise.
    cost += if rank & 1 != 0 { 2.5 } else { 0. };
    cost += if rank & 2 != 0 { 2. } else { 0. };
    cost += if rank & 4 != 0 { 2.5 } else { 0. };
    if kana && length < 3. {
        cost += 3. * (3. - length);
    }
    cost + changed as f32 * 0.4 - length * 0.3
}

impl Dictionary {
    /// The words of a sentence, one after the other.
    pub fn segments(&self, sentence: &str) -> Result<Vec<Segment>> {
        let letters: Vec<char> = sentence.chars().take(400).collect();
        let count = letters.len();
        let mut best: Vec<(f32, Option<Segment>)> = vec![(f32::MAX, None); count + 1];
        best[0].0 = 0.;
        let db = self.db();
        let mut known = HashMap::new();
        let mut from = 0;
        while from < count {
            let so_far = best[from].0;
            if so_far == f32::MAX {
                from += 1;
                continue;
            }
            let japanese = |c: char| is_cjk(c) || is_kana(c);
            let mut offer = |length: usize, price: f32, entry: Option<(i64, String)>| {
                let end = &mut best[from + length];
                if so_far + price < end.0 {
                    *end = (
                        so_far + price,
                        Some(Segment {
                            from,
                            length,
                            entry,
                        }),
                    );
                }
            };
            if !japanese(letters[from]) {
                // Marks, numbers and Latin words are taken as they come.
                let same = |c: &char| {
                    !japanese(*c) && c.is_alphanumeric() == letters[from].is_alphanumeric()
                };
                offer(
                    letters[from..].iter().take_while(|c| same(c)).count(),
                    1.,
                    None,
                );
            } else {
                offer(1, cost(&letters[from].to_string(), None, 0), None);
                let run = letters[from..]
                    .iter()
                    .take(super::LONGEST)
                    .take_while(|c| japanese(**c))
                    .count();
                for length in 1..=run {
                    let piece: String = letters[from..from + length].iter().collect();
                    // A small kana or a long vowel never starts the next word.
                    if letters.get(from + length).is_some_and(|c| {
                        "ゃゅょっぁぃぅぇぉャュョァィゥェォー".contains(*c) && *c != 'っ'
                    }) {
                        continue;
                    }
                    for (hit, base, changes) in Self::entries(&db, &piece, &mut known)? {
                        offer(
                            length,
                            cost(&piece, Some(&hit), changes.len()),
                            Some((hit.word, base)),
                        );
                    }
                }
            }
            from += 1;
        }
        let mut out = Vec::new();
        let mut end = count;
        while end > 0 {
            let Some(segment) = best[end].1.take() else {
                break;
            };
            end = segment.from;
            out.push(segment);
        }
        out.reverse();
        Ok(out)
    }

    /// Readings for the characters of a sentence that are not kana.
    pub fn furigana(&self, sentence: &str) -> Result<Vec<Ruby>> {
        let letters: Vec<char> = sentence.chars().collect();
        let mut out = Vec::new();
        for segment in self.segments(sentence)? {
            let piece = &letters[segment.from..segment.from + segment.length];
            if !piece.iter().any(|c| is_cjk(*c)) {
                continue;
            }
            let found = match &segment.entry {
                Some((id, base)) => {
                    let word = Self::word(&self.db(), *id)?;
                    let next = letters.get(segment.from + segment.length).copied();
                    reading(&word, base, next).and_then(|reading| ruby(base, &reading, piece))
                }
                None => None,
            };
            match found {
                Some(list) => out.extend(list.into_iter().map(|r| Ruby {
                    from: segment.from + r.from,
                    ..r
                })),
                None => {
                    // Not in the dictionary: the first reading of each character.
                    for (i, c) in piece.iter().enumerate().filter(|(_, c)| is_cjk(**c)) {
                        let Some(kanji) = self.kanji(*c)? else {
                            continue;
                        };
                        if let Some(first) = kanji.kun.first().or(kanji.on.first()) {
                            let plain: String = first
                                .chars()
                                .take_while(|c| *c != '.')
                                .filter(|c| is_kana(*c))
                                .collect();
                            out.push(Ruby {
                                from: segment.from + i,
                                length: 1,
                                reading: hiragana(&plain),
                            });
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}

/// The reading of a spelling. `next` is what follows in the sentence.
fn reading(word: &Word, base: &str, next: Option<char>) -> Option<String> {
    let fits =
        |r: &&super::WordForm| !r.rare && (r.only.is_empty() || r.only.iter().any(|o| o == base));
    let first = word.readings.iter().find(fits).or(word.readings.first())?;
    // なん before these sounds, なに otherwise.
    if base == "何" {
        let nan = matches!(
            next,
            Some(
                'だ' | 'で'
                    | 'の'
                    | 'と'
                    | 'て'
                    | 'な'
                    | '度'
                    | '回'
                    | '人'
                    | '時'
                    | '年'
                    | '個'
                    | '本'
            )
        );
        return Some(if nan { "なん" } else { "なに" }.to_owned());
    }
    Some(first.text.clone())
}

/// Lay a reading over the characters of a listed form, then keep what the sentence shows
/// of it. An ending in kana may differ: that is how the word was changed.
fn ruby(base: &str, reading: &str, piece: &[char]) -> Option<Vec<Ruby>> {
    let letters: Vec<char> = base.chars().collect();
    let sounds: Vec<char> = hiragana(reading).chars().collect();
    // Runs of the listed form: kana as they are, everything else to be read.
    let mut runs: Vec<(usize, usize, bool)> = Vec::new();
    for (i, c) in letters.iter().enumerate() {
        let kana = is_kana(*c);
        match runs.last_mut() {
            Some(run) if run.2 == kana => run.1 += 1,
            _ => runs.push((i, 1, kana)),
        }
    }
    let spans = lay(&runs, &letters, &sounds, 0)?;
    let mut out = Vec::new();
    for ((from, length, _), (a, b)) in runs.iter().zip(spans).filter(|(r, _)| !r.2) {
        if *from + *length > piece.len()
            || letters[*from..from + length] != piece[*from..from + length]
        {
            return None;
        }
        let mut reading: String = sounds[a..b].iter().collect();
        if base == "来る" {
            // The one verb whose character is read three ways.
            reading = match piece.get(1) {
                Some('な' | 'い' | 'ら' | 'さ' | 'よ' | 'ず') => "こ",
                Some('る' | 'れ') | None => "く",
                _ => "き",
            }
            .to_owned();
        }
        out.push(Ruby {
            from: *from,
            length: *length,
            reading,
        });
    }
    Some(out)
}
/// Which sounds belong to which run: every run of kana has to be found in the reading.
fn lay(
    runs: &[(usize, usize, bool)],
    letters: &[char],
    sounds: &[char],
    at: usize,
) -> Option<Vec<(usize, usize)>> {
    let Some(((from, length, kana), rest)) = runs.split_first() else {
        return (at == sounds.len()).then(Vec::new);
    };
    if *kana {
        let written = hiragana(&letters[*from..from + length].iter().collect::<String>());
        let end = at + length;
        if sounds.get(at..end)?.iter().collect::<String>() != written {
            return None;
        }
        let mut out = vec![(at, end)];
        out.extend(lay(rest, letters, sounds, end)?);
        return Some(out);
    }
    (at + 1..=sounds.len()).find_map(|end| {
        let mut out = vec![(at, end)];
        out.extend(lay(rest, letters, sounds, end)?);
        Some(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(base: &str, reading: &str, piece: &str) -> Option<Vec<(usize, usize, String)>> {
        let piece: Vec<char> = piece.chars().collect();
        Some(
            ruby(base, reading, &piece)?
                .into_iter()
                .map(|r| (r.from, r.length, r.reading))
                .collect(),
        )
    }
    #[test]
    fn readings_over_characters() {
        assert_eq!(
            read("食べる", "たべる", "食べた"),
            Some(vec![(0, 1, "た".into())])
        );
        assert_eq!(
            read("立ち上がる", "たちあがる", "立ち上がれ"),
            Some(vec![(0, 1, "た".into()), (2, 1, "あ".into())])
        );
        assert_eq!(
            read("秘密", "ひみつ", "秘密"),
            Some(vec![(0, 2, "ひみつ".into())])
        );
        assert_eq!(
            read("来る", "くる", "来ない"),
            Some(vec![(0, 1, "こ".into())])
        );
        assert_eq!(
            read("来る", "くる", "来た"),
            Some(vec![(0, 1, "き".into())])
        );
        assert_eq!(
            read("お兄ちゃん", "おにいちゃん", "お兄ちゃん"),
            Some(vec![(1, 1, "にい".into())])
        );
        assert_eq!(read("山", "やま", "川"), None);
        assert_eq!(read("食べる", "のむ", "食べた"), None);
    }
}
