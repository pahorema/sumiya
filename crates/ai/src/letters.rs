//! Reading the letters of a line.
use crate::{
    raster::{Colours, Rgb, half},
    vision,
};
use half::f16;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use sumiya_core::{Ctl, Result, ensure};
use sumiya_inference::{Element, Engine, Network, Tensor, TensorData};
use tokio::sync::OnceCell;

/// Every line is brought to this height.
const HEIGHT: u32 = 48;
/// Widths a run can have, and how many lines go together.
const SIZES: [(u32, usize); 2] = [(480, 12), (1280, 3)];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub text: String,
    /// Where the middle of each letter is, as a part of the line's length.
    pub marks: Vec<f32>,
    /// Average over the letters, from 0 to 1.
    pub sure: f32,
}

pub struct Letters {
    engine: Engine,
    file: PathBuf,
    alphabet: Arc<Vec<Box<str>>>,
    networks: [OnceCell<Network>; SIZES.len()],
}

/// Letters by class: a plain list, one on each line, or the settings file that comes
/// with the network.
fn alphabet(text: &str) -> Result<Vec<Box<str>>> {
    let mut letters: Vec<Box<str>> = vec!["".into()];
    if let Some((_, list)) = text.split_once("character_dict:") {
        for line in list.lines().skip(1) {
            let Some(item) = line.trim_start().strip_prefix("- ") else {
                break;
            };
            letters.push(plain(item).into());
        }
    } else {
        letters.extend(
            text.split('\n')
                .map(|l| l.trim_end_matches('\r'))
                .filter(|l| !l.is_empty())
                .map(Box::from),
        );
    }
    ensure!(
        letters.len() > 50,
        Corrupt,
        "a list of {} letters",
        letters.len()
    );
    letters.push(" ".into());
    Ok(letters)
}
fn plain(item: &str) -> String {
    let quoted = |mark: char| item.strip_prefix(mark).and_then(|i| i.strip_suffix(mark));
    if let Some(inner) = quoted('\'') {
        return inner.replace("''", "'");
    }
    let Some(inner) = quoted('"') else {
        return item.to_owned();
    };
    let mut out = String::new();
    let mut rest = inner.chars();
    while let Some(c) = rest.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let digits = match rest.next() {
            Some('x') => 2,
            Some('u') => 4,
            Some('U') => 8,
            Some('t') => {
                out.push('\t');
                continue;
            }
            Some(other) => {
                out.push(other);
                continue;
            }
            None => break,
        };
        let code: String = rest.by_ref().take(digits).collect();
        out.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
    }
    out
}

impl Letters {
    /// `folder` holds the shortened copy of the network.
    pub async fn open(
        engine: &Engine,
        file: &Path,
        list: &Path,
        folder: &Path,
        ctl: &Ctl,
    ) -> Result<Self> {
        let list = list.to_owned();
        let alphabet = engine
            .exec()
            .disk(ctl, move || alphabet(&std::fs::read_to_string(list)?))
            .await?;
        Ok(Self {
            engine: engine.clone(),
            file: vision::shortened(engine, file, folder, ctl).await?,
            alphabet: Arc::new(alphabet),
            networks: [const { OnceCell::const_new() }; SIZES.len()],
        })
    }
    async fn network(&self, size: usize, ctl: &Ctl) -> Result<&Network> {
        let (width, batch) = SIZES[size];
        let sizes = [
            ("DynamicDimension.0", batch as i64),
            ("DynamicDimension.1", i64::from(width)),
        ];
        self.networks[size]
            .get_or_try_init(|| vision::open(&self.engine, &self.file, &sizes, ctl))
            .await
    }

    /// Read upright lines whose text runs from left to right. The answers keep their order.
    pub async fn read(&self, lines: Vec<Rgb>, ctl: &Ctl) -> Result<Vec<Reading>> {
        let width = |line: &Rgb| {
            (line.width as f32 * HEIGHT as f32 / line.height.max(1) as f32).round() as u32
        };
        let mut order: Vec<(usize, u32)> = lines
            .iter()
            .enumerate()
            .map(|(i, l)| (i, width(l).clamp(16, SIZES[1].0)))
            .collect();
        order.sort_by_key(|(_, w)| *w);
        let mut out = vec![Reading::default(); lines.len()];
        let mut lines: Vec<Option<Rgb>> = lines.into_iter().map(Some).collect();
        let short = order.partition_point(|(_, w)| *w <= SIZES[0].0);
        for (size, group) in [(0, &order[..short]), (1, &order[short..])] {
            let (full, batch) = SIZES[size];
            for part in group.chunks(batch) {
                ctl.check()?;
                let network = self.network(size, ctl).await?;
                let taken: Vec<(Rgb, u32)> = part
                    .iter()
                    .filter_map(|(i, w)| Some((lines[*i].take()?, *w)))
                    .collect();
                let exact = network.inputs()[0].element == Element::F16;
                let input = self
                    .engine
                    .exec()
                    .cpu(ctl, move || pack(&taken, full as usize, batch, exact))
                    .await?;
                let answer = network.run(vec![("x".to_owned(), input)], ctl).await?;
                let [best, sure] = answer.as_slice() else {
                    sumiya_core::bail!(Gpu, "the reader gave something else")
                };
                let (TensorData::I64(best), sure) = (&best.data, sure.to_f32()?) else {
                    sumiya_core::bail!(Gpu, "the reader gave other types")
                };
                let steps = best.len() / batch;
                ensure!(
                    steps > 0 && sure.len() == best.len(),
                    Gpu,
                    "the reader gave {} answers",
                    best.len()
                );
                for (n, (i, w)) in part.iter().enumerate() {
                    let used = (w.div_ceil(full / steps as u32) as usize).min(steps);
                    let row = n * steps..n * steps + used;
                    out[*i] = decode(&best[row.clone()], &sure[row], &self.alphabet);
                }
            }
        }
        Ok(out)
    }
}

fn pack(lines: &[(Rgb, u32)], width: usize, batch: usize, exact: bool) -> Result<Tensor> {
    let size = 3 * HEIGHT as usize * width;
    let shape = [batch as i64, 3, i64::from(HEIGHT), width as i64];
    fn fill<T: Copy>(
        lines: &[(Rgb, u32)],
        out: &mut [T],
        size: usize,
        width: usize,
        to: fn(f32) -> T,
    ) -> Result<()> {
        for ((line, w), planes) in lines.iter().zip(out.chunks_exact_mut(size)) {
            Colours::CENTRED.fill(
                &line.resized(*w, HEIGHT)?,
                planes,
                width,
                HEIGHT as usize,
                to,
            );
        }
        Ok(())
    }
    Ok(if exact {
        let mut out = vec![f16::ZERO; size * batch];
        fill(lines, &mut out, size, width, half)?;
        Tensor::f16(shape, out)
    } else {
        let mut out = vec![0f32; size * batch];
        fill(lines, &mut out, size, width, |v| v)?;
        Tensor::f32(shape, out)
    })
}

/// Class 0 stands for "nothing new"; a class repeated without it is one letter.
fn decode(best: &[i64], sure: &[f32], alphabet: &[Box<str>]) -> Reading {
    let mut out = Reading::default();
    let mut sum = 0.;
    let mut at = 0;
    while at < best.len() {
        let class = best[at];
        let from = at;
        while at < best.len() && best[at] == class {
            at += 1;
        }
        let Some(letter) = usize::try_from(class)
            .ok()
            .filter(|c| *c > 0)
            .and_then(|c| alphabet.get(c))
        else {
            continue;
        };
        let most = sure[from..at].iter().copied().fold(0f32, f32::max);
        let middle = (from + at) as f32 / 2. / best.len() as f32;
        // Some classes stand for several characters.
        for c in letter.chars() {
            out.text.push(c);
            out.marks.push(middle);
            sum += most;
        }
    }
    let blanks = out.text.chars().take_while(|c| *c == ' ').count();
    out.text.drain(..blanks);
    out.marks.drain(..blanks);
    while out.text.ends_with(' ') {
        out.text.pop();
        out.marks.pop();
    }
    out.sure = if out.marks.is_empty() {
        0.
    } else {
        (sum / (out.marks.len() + blanks) as f32).min(1.)
    };
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_answers_are_one_letter() {
        let alphabet: Vec<Box<str>> = ["", "a", "b", " "].map(Box::from).to_vec();
        let r = decode(&[3, 1, 1, 0, 1, 2, 2, 0, 3, 0], &[0.9; 10], &alphabet);
        assert_eq!(r.text, "aab");
        assert_eq!(r.marks, [0.2, 0.45, 0.6]);
        assert!((r.sure - 0.9).abs() < 0.2);
        assert_eq!(decode(&[0, 0, 77], &[1.; 3], &alphabet), Reading::default());
    }
    #[test]
    fn lists_of_letters() {
        assert_eq!(plain("''''"), "'");
        assert_eq!(plain(r#""\"""#), "\"");
        assert_eq!(plain(r#""\u3042\\""#), "あ\\");
        assert_eq!(plain("$"), "$");
        let long: String = (0..60)
            .map(|i| format!("  - {}\n", char::from_u32(0x4e00 + i).unwrap()))
            .collect();
        let list = alphabet(&format!(
            "PostProcess:\n  character_dict:\n{long}Other: 1\n"
        ))
        .unwrap();
        assert_eq!((list.len(), &*list[1], &*list[61]), (62, "一", " "));
        assert!(alphabet("a\nb").is_err());
    }
}
