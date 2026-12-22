//! From the picture of a page to its text.
use crate::{
    balloons::Balloons,
    geometry::Rect,
    language::Language,
    letters::{Letters, Reading},
    lines::{Found, Lines},
    raster::Rgb,
    regions::{Block, blocks, order_in},
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};
use sumiya_core::{Ctl, Picture, Result};
use sumiya_inference::Engine;
use tokio::sync::OnceCell;

/// Changes when the same page would be read differently.
pub const ENGINE: &str = "ppocr6-manga-1";

/// One line as it lies on the page, in pixels of the original picture.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TextLine {
    pub area: Rect,
    /// Corners, when the line leans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corners: Option<[(f32, f32); 4]>,
    pub text: String,
    /// Where it begins in the text of its region, in characters.
    pub start: usize,
    /// Where the middle of each letter is, as a part of the line's length.
    pub marks: Vec<f32>,
    pub sure: f32,
}
/// A balloon, a caption or a sign.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Region {
    /// Its row in the database, once it is saved.
    pub id: i64,
    pub area: Rect,
    /// The balloon around it, when there is one.
    pub balloon: Option<Rect>,
    /// Drawn over the picture instead of inside a balloon.
    pub free: bool,
    pub vertical: bool,
    pub text: String,
    pub sure: f32,
    pub lines: Vec<TextLine>,
    /// Where small readings stand beside the text.
    pub ruby: Vec<Rect>,
    pub translation: Option<String>,
    /// Language of the translation.
    pub target: Option<Language>,
    /// What the reader corrected: 1 the text, 2 the translation, 3 both.
    pub edited: i64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageText {
    /// In reading order.
    pub regions: Vec<Region>,
    /// `None` when there is nothing to read.
    pub language: Option<Language>,
    pub width: u32,
    pub height: u32,
}

/// Files of the part that recognises text, relative to its folder.
const LINES: &str = "lines.onnx";
const BALLOONS: &str = "balloons.onnx";
/// The network and its letters: for Chinese characters and kana, for Latin letters,
/// for hangul.
const LETTERS: [(&str, &str); 3] = [
    ("letters-east.onnx", "letters-east.txt"),
    ("letters-latin.onnx", "letters-latin.yml"),
    ("letters-korean.onnx", "letters-korean.yml"),
];

pub struct Reader {
    engine: Engine,
    folder: PathBuf,
    /// Where shortened copies of networks go.
    work: PathBuf,
    lines: OnceCell<Lines>,
    balloons: OnceCell<Balloons>,
    letters: [OnceCell<Letters>; 3],
}
impl Reader {
    pub fn new(engine: Engine, folder: PathBuf, work: PathBuf) -> Self {
        Self {
            engine,
            folder,
            work,
            lines: OnceCell::new(),
            balloons: OnceCell::new(),
            letters: [const { OnceCell::const_new() }; 3],
        }
    }
    async fn letters(&self, which: usize, ctl: &Ctl) -> Result<&Letters> {
        let (file, list) = LETTERS[which];
        self.letters[which]
            .get_or_try_init(|| async {
                let (file, list) = (self.folder.join(file), self.folder.join(list));
                Letters::open(&self.engine, &file, &list, &self.work, ctl).await
            })
            .await
    }

    /// `hint` is the language of the title, `panels` are in reading order. `rtl` says
    /// from which side the book is read.
    pub async fn read(
        &self,
        picture: &Picture,
        hint: Option<Language>,
        panels: &[Rect],
        rtl: bool,
        ctl: &Ctl,
    ) -> Result<PageText> {
        let (width, height) = picture.size();
        let empty = PageText {
            regions: Vec::new(),
            language: None,
            width,
            height,
        };
        let (exec, source) = (self.engine.exec(), picture.clone());
        let page = Arc::new(exec.cpu(ctl, move || Ok(Rgb::of(&source))).await?);
        // Opening takes seconds the first time, so both are opened at once.
        let (finder, balloons) = tokio::try_join!(
            self.lines.get_or_try_init(|| async {
                Lines::open(&self.engine, &self.folder.join(LINES), ctl).await
            }),
            self.balloons.get_or_try_init(|| async {
                Balloons::open(&self.engine, &self.folder.join(BALLOONS), ctl).await
            }),
        )?;
        let lines = finder.find(&self.engine, &page, ctl).await?;
        if lines.is_empty() {
            return Ok(empty);
        }
        let shapes = balloons.find(&self.engine, &page, ctl).await?;
        let language = match hint {
            Some(language) => language,
            None => self.guess(&page, &lines, ctl).await?,
        };
        let blocks = blocks(&lines, &shapes, language.is_dense());
        let which = match language {
            Language::Korean => 2,
            Language::English | Language::Italian => 1,
            _ => 0,
        };
        let crops = self.crops(&page, &lines, &blocks, ctl).await?;
        let readings = self.letters(which, ctl).await?.read(crops, ctl).await?;
        let mut readings = readings.into_iter();
        let mut regions: Vec<Region> = blocks
            .into_iter()
            .filter_map(|block| {
                let pieces: Vec<Vec<(usize, Reading)>> = block
                    .lines
                    .iter()
                    .map(|row| {
                        row.iter()
                            .zip(readings.by_ref())
                            .map(|(i, r)| (*i, r))
                            .collect()
                    })
                    .collect();
                region(block, pieces, &lines, language)
            })
            .collect();
        if regions.is_empty() {
            return Ok(empty);
        }
        let areas: Vec<Rect> = regions
            .iter()
            .map(|r| r.balloon.unwrap_or(r.area))
            .collect();
        let order = order_in(&areas, panels, rtl);
        let mut slots: Vec<Option<Region>> = regions.drain(..).map(Some).collect();
        let regions: Vec<Region> = order.into_iter().filter_map(|i| slots[i].take()).collect();
        let all: String = regions
            .iter()
            .flat_map(|r| [r.text.as_str(), " "])
            .collect();
        Ok(PageText {
            language: Language::of(&all, hint.or(Some(language))),
            regions,
            width,
            height,
        })
    }

    async fn crops(
        &self,
        page: &Arc<Rgb>,
        lines: &[Found],
        blocks: &[Block],
        ctl: &Ctl,
    ) -> Result<Vec<Rgb>> {
        let list: Vec<(Found, bool)> = blocks
            .iter()
            .flat_map(|b| b.lines.iter().flatten().map(|i| (lines[*i], b.vertical)))
            .collect();
        let page = page.clone();
        self.engine
            .exec()
            .cpu(ctl, move || {
                Ok(list
                    .iter()
                    .map(|(line, vertical)| {
                        let cut = page.straight(&line.place);
                        // Columns are read lying on their left side.
                        if *vertical { cut.turned() } else { cut }
                    })
                    .collect())
            })
            .await
    }
    /// Read a few of the longest lines with both alphabets and see which makes sense.
    async fn guess(&self, page: &Arc<Rgb>, lines: &[Found], ctl: &Ctl) -> Result<Language> {
        let mut some: Vec<Found> = lines.to_vec();
        let longest = |f: &Found| f.place.half.0.max(f.place.half.1);
        some.sort_by(|a, b| longest(b).total_cmp(&longest(a)));
        some.truncate(8);
        let columns = some
            .iter()
            .filter(|l| l.place.half.1 > l.place.half.0 * 1.3)
            .count()
            * 2
            > some.len();
        let list = (0..some.len()).map(|i| Block {
            area: Rect::default(),
            balloon: None,
            free: false,
            vertical: columns,
            lines: vec![vec![i]],
            ruby: Vec::new(),
        });
        let crops = self
            .crops(page, &some, &list.collect::<Vec<_>>(), ctl)
            .await?;
        let mut best = (0., Language::Japanese);
        for which in [0, 2] {
            let read = self
                .letters(which, ctl)
                .await?
                .read(crops.clone(), ctl)
                .await?;
            let sure = read.iter().map(|r| r.sure).sum::<f32>() / read.len().max(1) as f32;
            let text: String = read.iter().flat_map(|r| [r.text.as_str(), " "]).collect();
            let Some(language) = Language::of(&text, None) else {
                continue;
            };
            if (which == 2) == (language == Language::Korean) && sure > best.0 {
                best = (sure, language);
            }
        }
        Ok(best.1)
    }
}

/// Doubtful letters on a drawing are usually part of the drawing.
fn is_text(reading: &Reading, free: bool) -> bool {
    let letters = reading.text.chars().filter(|c| !c.is_whitespace()).count();
    letters > 0 && reading.sure > if free { 0.62 } else { 0.4 }
}
fn region(
    block: Block,
    rows: Vec<Vec<(usize, Reading)>>,
    found: &[Found],
    language: Language,
) -> Option<Region> {
    let mut text = String::new();
    let mut lines = Vec::new();
    for row in rows {
        for (i, reading) in row {
            if !is_text(&reading, block.free) {
                continue;
            }
            let mut reading = reading;
            if language.is_dense() {
                reading.text = commas(&reading.text, language);
            }
            join(&mut text, &reading.text, language);
            let start = text.chars().count().saturating_sub(reading.marks.len());
            let place = found[i].place;
            lines.push(TextLine {
                area: place.bounds(),
                corners: (!place.is_upright()).then(|| place.corners()),
                text: reading.text,
                start,
                marks: reading.marks,
                sure: reading.sure,
            });
        }
    }
    let area = Rect::around(lines.iter().map(|l| l.area))?;
    let letters: usize = lines.iter().map(|l| l.marks.len()).sum();
    let sure = lines
        .iter()
        .map(|l| l.sure * l.marks.len() as f32)
        .sum::<f32>()
        / letters.max(1) as f32;
    // A single letter without a balloon is more often a line of the drawing.
    if block.free && letters < 2 && sure < 0.9 {
        return None;
    }
    Some(Region {
        id: 0,
        area,
        balloon: block.balloon,
        free: block.free,
        vertical: block.vertical,
        text,
        sure,
        lines,
        ruby: block.ruby,
        translation: None,
        target: None,
        edited: 0,
    })
}
/// The small comma of a column is easily taken for an apostrophe.
fn commas(text: &str, language: Language) -> String {
    let letters: Vec<char> = text.chars().collect();
    let dense = |c: Option<&char>| {
        c.is_some_and(|c| sumiya_core::text::is_cjk(*c) || sumiya_core::text::is_kana(*c))
    };
    let comma = if language == Language::Japanese {
        '、'
    } else {
        '，'
    };
    let fix = |(i, c): (usize, &char)| {
        let between = i > 0
            && dense(letters.get(i - 1))
            && (i + 1 == letters.len() || dense(letters.get(i + 1)));
        if matches!(c, '\'' | '’' | '`') && between {
            comma
        } else {
            *c
        }
    };
    letters.iter().enumerate().map(fix).collect()
}
/// Put the next line after the text so far, with a space where the language has them.
pub fn join(text: &mut String, next: &str, language: Language) {
    let next = next.trim();
    if text.is_empty() || next.is_empty() {
        text.push_str(next);
        return;
    }
    let hyphen = ['-', '‐', '\u{ad}'].iter().any(|h| text.ends_with(*h));
    let word = text
        .trim_end_matches(['-', '‐', '\u{ad}'])
        .chars()
        .next_back()
        .is_some_and(char::is_alphabetic);
    if hyphen && word && next.chars().next().is_some_and(char::is_lowercase) {
        text.pop();
    } else if !language.is_dense() || {
        let latin = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
        latin(text.chars().next_back()) && latin(next.chars().next())
    } {
        text.push(' ');
    }
    text.push_str(next);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lines_become_sentences() {
        let all = |lines: &[&str], language| {
            let mut text = String::new();
            lines.iter().for_each(|l| join(&mut text, l, language));
            text
        };
        assert_eq!(
            all(&["だから昨日", "早く寝ろ"], Language::Japanese),
            "だから昨日早く寝ろ"
        );
        assert_eq!(
            all(&["NON POS-", "so", "- eh"], Language::Italian),
            "NON POSso - eh"
        );
        assert_eq!(
            all(&["well-", "Known", "x"], Language::English),
            "well- Known x"
        );
        assert_eq!(
            all(&["これはOK", "Google"], Language::Japanese),
            "これはOK Google"
        );
        assert_eq!(commas("哼'你'", Language::Chinese), "哼，你，");
        assert_eq!(commas("it's", Language::Japanese), "it's");
    }
}
