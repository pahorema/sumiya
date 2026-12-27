//! Cutting a sentence into words.
use super::{Dictionary, Hit};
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
        Self::cut(&self.db(), &letters, &mut HashMap::new())
    }

    pub(super) fn cut(
        db: &sumiya_database::Connection,
        letters: &[char],
        known: &mut HashMap<String, Vec<Hit>>,
    ) -> Result<Vec<Segment>> {
        let letters = &letters[..letters.len().min(400)];
        let count = letters.len();
        let mut best: Vec<(f32, Option<Segment>)> = vec![(f32::MAX, None); count + 1];
        best[0].0 = 0.;
        let mut from = 0;
        while from < count {
            let so_far = best[from].0;
            if so_far == f32::MAX {
                from += 1;
                continue;
            }
            let japanese = |c: char| is_cjk(c) || is_kana(c);
            let mut offer = |length: usize, price: f32| {
                let end = &mut best[from + length];
                if so_far + price < end.0 {
                    *end = (so_far + price, Some(Segment { from, length }));
                }
            };
            if !japanese(letters[from]) {
                // Marks, numbers and Latin words are taken as they come.
                let same = |c: &char| {
                    !japanese(*c) && c.is_alphanumeric() == letters[from].is_alphanumeric()
                };
                offer(letters[from..].iter().take_while(|c| same(c)).count(), 1.);
            } else {
                offer(1, cost(&letters[from].to_string(), None, 0));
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
                    for (hit, changes) in Self::entries(db, &piece, known)? {
                        offer(length, cost(&piece, Some(&hit), changes.len()));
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
}
