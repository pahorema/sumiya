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
    pub async fn read(&self, lines: &Arc<Vec<Rgb>>, ctl: &Ctl) -> Result<Vec<Reading>> {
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
        let short = order.partition_point(|(_, w)| *w <= SIZES[0].0);
        for (size, group) in [(0, &order[..short]), (1, &order[short..])] {
            let (full, batch) = SIZES[size];
            for part in group.chunks(batch) {
                ctl.check()?;
                let network = self.network(size, ctl).await?;
                let [port] = network.inputs() else {
                    sumiya_core::bail!(Gpu, "the reader needs a single input")
                };
                let exact = port.element == Element::F16;
                let (lines, taken) = (lines.clone(), part.to_vec());
                let input = self
                    .engine
                    .exec()
                    .cpu(ctl, move || {
                        pack(&lines, &taken, full as usize, batch, exact)
                    })
                    .await?;
                let answer = network.run(vec![("x".to_owned(), input)], ctl).await?;
                unpack(&answer, full, batch, part, &self.alphabet, &mut out)?;
            }
        }
        Ok(out)
    }
}

fn pack(
    lines: &[Rgb],
    taken: &[(usize, u32)],
    width: usize,
    batch: usize,
    exact: bool,
) -> Result<Tensor> {
    let size = 3 * HEIGHT as usize * width;
    let shape = [batch as i64, 3, i64::from(HEIGHT), width as i64];
    fn fill<T: Copy>(
        lines: &[Rgb],
        taken: &[(usize, u32)],
        out: &mut [T],
        size: usize,
        width: usize,
        to: fn(f32) -> T,
    ) -> Result<()> {
        for ((i, w), planes) in taken.iter().zip(out.chunks_exact_mut(size)) {
            Colours::CENTRED.fill(
                &lines[*i].resized(*w, HEIGHT)?,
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
        fill(lines, taken, &mut out, size, width, half)?;
        Tensor::f16(shape, out)
    } else {
        let mut out = vec![0f32; size * batch];
        fill(lines, taken, &mut out, size, width, |v| v)?;
        Tensor::f32(shape, out)
    })
}

fn unpack(
    answer: &[Tensor],
    full: u32,
    batch: usize,
    part: &[(usize, u32)],
    alphabet: &[Box<str>],
    out: &mut [Reading],
) -> Result<()> {
    let [best, sure] = answer else {
        sumiya_core::bail!(Gpu, "the reader gave something else")
    };
    let steps = best.len() / batch;
    ensure!(
        steps > 0 && best.shape == [batch as i64, steps as i64] && sure.shape == best.shape,
        Gpu,
        "the reader gave shapes {:?} and {:?} for {batch} lines",
        best.shape,
        sure.shape
    );
    let (TensorData::I64(best), sure) = (&best.data, sure.to_f32()?) else {
        sumiya_core::bail!(Gpu, "the reader gave other types")
    };
    for (n, (i, w)) in part.iter().enumerate() {
        // Only the fraction of this row occupied by the line, not its padding.
        let used = (*w as usize * steps).div_ceil(full as usize);
        let row = n * steps..n * steps + used;
        out[*i] = decode(&best[row.clone()], &sure[row], alphabet);
    }
    Ok(())
}

/// Class 0 stands for "nothing new"; a class repeated without it is one letter.
fn decode(best: &[i64], sure: &[f32], alphabet: &[Box<str>]) -> Reading {
    let mut out = Reading::default();
    let (mut sum, mut pending) = (0., 0.);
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
            if c.is_whitespace() {
                if out.text.is_empty() {
                    continue;
                }
                // Internal spaces count. Trailing spaces give no confidence in the text.
                pending += most;
            } else {
                sum += pending + most;
                pending = 0.;
            }
            out.text.push(c);
            out.marks.push(middle);
        }
    }
    while out.text.ends_with(char::is_whitespace) {
        out.text.pop();
        out.marks.pop();
    }
    out.sure = (sum / out.marks.len().max(1) as f32).min(1.);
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
        assert!((r.sure - 0.9).abs() < 1e-6);
        assert_eq!(decode(&[0, 0, 77], &[1.; 3], &alphabet), Reading::default());
    }
    #[test]
    fn edge_spaces_cannot_promote_a_doubtful_line() {
        let alphabet = ["", "너", "나", " ", "　"].map(Box::<str>::from);
        let r = decode(&[4, 1, 3, 2, 4, 3], &[1., 0.2, 0.3, 0.4, 1., 1.], &alphabet);
        assert_eq!(r.text, "너 나");
        assert_eq!(r.marks, [1.5 / 6., 2.5 / 6., 3.5 / 6.]);
        assert!((r.sure - 0.3).abs() < 1e-6);
        assert_eq!(decode(&[3, 4], &[1.; 2], &alphabet), Reading::default());
    }

    #[test]
    fn the_reader_keeps_batches_and_padding_separate() {
        let alphabet = ["", "가", "나"].map(Box::<str>::from);
        let best = Tensor::i64([2, 3], vec![1, 0, 2, 2, 0, 1]);
        let sure = Tensor::f32([2, 3], vec![1.; 6]);
        let mut out = [Reading::default(), Reading::default()];
        let part = [(1, 13), (0, 20)];
        unpack(
            &[best.clone(), sure.clone()],
            20,
            2,
            &part,
            &alphabet,
            &mut out,
        )
        .unwrap();
        assert_eq!((&*out[0].text, &*out[1].text), ("나가", "가"));
        let wrong = Tensor::i64([3, 2], vec![1; 6]);
        assert!(unpack(&[wrong, sure], 20, 2, &part, &alphabet, &mut out).is_err());
        let wrong = Tensor::f32([3, 2], vec![1.; 6]);
        assert!(unpack(&[best, wrong], 20, 2, &part, &alphabet, &mut out).is_err());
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
