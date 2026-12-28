//! Writing several short texts at once that share one beginning.
use super::{
    graph::{self, CHOICES, Config, MEMORY, TOKENS},
    pack::Layout,
    tokens::Tokens,
    weights::Weights,
};
use half::f16;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use sumiya_core::{
    ComponentPhase, Context, Ctl, Error, ErrorKind, Event, Provider, Result, ensure,
};
use sumiya_inference::{Engine, Network, NetworkOptions, Tensor};

/// Far enough below every score to count as nothing, and still a number in half
/// precision after adding one.
const HIDDEN: f32 = -30_000.;
/// Chosen before, so chosen a little less gladly. The value its authors recommend.
const REPEATED: f32 = 1.05;

/// One text to write.
#[derive(Clone, Debug, Default)]
pub struct Job {
    /// The line on the page, unchanged when a subset is retried.
    pub line: usize,
    /// What follows the shared beginning.
    pub prompt: Vec<u32>,
    /// Tokens after which it stops whatever happens.
    pub limit: usize,
}

struct Shared {
    network: Network,
    tokens: Tokens,
    config: Config,
    stop: Vec<u32>,
}
/// Cheap to clone.
#[derive(Clone)]
pub struct Decoder(Arc<Shared>);

const PACKED: &str = "sumiya-4bit.bin";
const LAYOUT: &str = "sumiya-4bit.json";
const GRAPH: &str = "sumiya-4bit.onnx";
const GRAPH_WEBGPU: &str = "sumiya-4bit-webgpu.onnx";
const PUBLISHED: &str = "model.safetensors";

/// The small weights, made from the published ones the first time. Once they are there
/// the published file is no longer read.
fn packed(folder: &Path, ctl: &Ctl) -> Result<Layout> {
    let (file, plan) = (folder.join(PACKED), folder.join(LAYOUT));
    let ready = std::fs::read(&plan)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Layout>(&raw).ok());
    if let Some(layout) = ready
        && file.metadata().is_ok_and(|m| m.len() == layout.size)
    {
        return Ok(layout);
    }
    let published = folder.join(PUBLISHED);
    let weights = Weights::open(&published)?;
    let layout = Layout::plan(&weights, PACKED)?;
    layout.write(&weights, &published, &file, ctl)?;
    std::fs::write(plan, serde_json::to_vec(&layout)?)?;
    Ok(layout)
}
fn prepare(folder: &Path, provider: Provider, ctl: &Ctl) -> Result<(PathBuf, Config, Tokens)> {
    ctl.check()?;
    let config = Config::read(&folder.join("config.json"))?;
    let tokens = Tokens::read(&folder.join("tokenizer.json"))?;
    ctl.check()?;
    let webgpu = provider == Provider::Webgpu;
    let raw = graph::build(&config, &packed(folder, ctl)?, webgpu)?;
    let file = folder.join(if webgpu { GRAPH_WEBGPU } else { GRAPH });
    if !std::fs::read(&file).is_ok_and(|old| old == raw) {
        std::fs::write(&file, &raw)?;
    }
    Ok((file, config, tokens))
}

/// A text being written.
struct Row {
    job: usize,
    /// Tokens not yet read, the next one first, with their position.
    pending: std::collections::VecDeque<u32>,
    position: usize,
    /// Its places in the memory.
    places: Vec<usize>,
    written: Vec<u32>,
    limit: usize,
}
/// What one lane of a run carries.
#[derive(Clone, Copy)]
struct Lane {
    /// `None` for the shared beginning.
    row: Option<usize>,
    token: u32,
    position: usize,
    place: usize,
}

impl Decoder {
    /// `part` names the installed part in announcements: making the weights small takes
    /// a while the first time.
    pub async fn open(
        engine: &Engine,
        folder: &Path,
        part: &'static str,
        provider: Provider,
        stop: &[&str],
        ctl: &Ctl,
    ) -> Result<Self> {
        let (place, inner, exec) = (folder.to_owned(), ctl.clone(), engine.exec().clone());
        let (file, config, tokens) = engine
            .exec()
            .disk(ctl, move || {
                let say = |phase| {
                    exec.emit(Event::Component {
                        id: part.to_owned(),
                        phase,
                    })
                };
                let first = !place.join(LAYOUT).is_file();
                if first {
                    say(ComponentPhase::Installing);
                }
                let made = prepare(&place, provider, &inner);
                if first {
                    say(match &made {
                        Ok(_) => ComponentPhase::Ready,
                        Err(e) => ComponentPhase::Failed(e.clone()),
                    });
                }
                made
            })
            .await?;
        let stop = stop
            .iter()
            .map(|m| tokens.mark(m))
            .collect::<Result<Vec<u32>>>()?;
        let options = NetworkOptions {
            dimensions: Vec::new(),
            provider,
            min_free: if cfg!(target_os = "android") {
                super::SHARED
            } else {
                0
            },
        };
        let network = Network::open(engine, &file, &options, ctl).await?;
        Ok(Self(Arc::new(Shared {
            network,
            tokens,
            config,
            stop,
        })))
    }
    pub fn tokens(&self) -> &Tokens {
        &self.0.tokens
    }

    /// A stop token or repeated sound ends the answer. Only a token limit
    /// asks the caller to retry a line in smaller pieces.
    pub async fn write(
        &self,
        shared: &[u32],
        jobs: &[Job],
        ctl: &Ctl,
        mut done: impl FnMut(usize, Option<String>),
    ) -> Result<()> {
        ctl.check()?;
        let config = &self.0.config;
        let side = config.head_dim;
        let [slabs, heads, ..] = config.memory(MEMORY);
        ensure!(!shared.is_empty(), Invalid, "nothing to start from");
        for job in jobs {
            ensure!(
                !job.prompt.is_empty() && shared.len() + job.prompt.len() + job.limit <= MEMORY,
                Invalid,
                "{} + {} + {} tokens do not fit",
                shared.len(),
                job.prompt.len(),
                job.limit
            );
        }
        let width = MEMORY + TOKENS;
        let zeros = |n| std::iter::repeat_n(f16::ZERO, n).collect::<Arc<[_]>>();
        let mut past = zeros(slabs * heads * MEMORY * side);
        let mut turns = zeros(TOKENS * side * side);
        let mut masks = zeros(TOKENS * width);
        let mut active = 0;
        let mut free: Vec<usize> = (0..MEMORY).rev().collect();
        // Places promised to the rows at work and not taken yet.
        let mut promised = 0;
        let mut beginning = 0;
        let mut known: Vec<usize> = Vec::with_capacity(shared.len());
        let mut rows: Vec<Row> = Vec::new();
        let mut waiting = jobs.iter().enumerate().peekable();
        let mut lanes: Vec<Lane> = Vec::with_capacity(TOKENS);
        loop {
            ctl.check()?;
            while let Some((_, job)) = waiting.peek() {
                let need = job.prompt.len() + job.limit;
                let left = free
                    .len()
                    .saturating_sub(shared.len() - beginning + promised);
                if rows.len() >= TOKENS || need > left {
                    break;
                }
                let Some((index, job)) = waiting.next() else {
                    break;
                };
                promised += need;
                rows.push(Row {
                    job: index,
                    pending: job.prompt.iter().copied().collect(),
                    position: shared.len(),
                    places: Vec::with_capacity(need),
                    written: Vec::new(),
                    limit: job.limit,
                });
            }
            if rows.is_empty() {
                return Ok(());
            }
            // The beginning first, then a token of every text, then what is left to read.
            lanes.clear();
            while lanes.len() < TOKENS && beginning < shared.len() {
                let place = free.pop().or_kind(ErrorKind::Internal, "memory is full")?;
                lanes.push(Lane {
                    row: None,
                    token: shared[beginning],
                    position: beginning,
                    place,
                });
                beginning += 1;
            }
            let mut order: Vec<usize> = (0..rows.len()).collect();
            order.sort_by_key(|i| rows[*i].pending.len());
            for i in order {
                let row = &mut rows[i];
                while lanes.len() < TOKENS
                    && let Some(token) = row.pending.pop_front()
                {
                    let place = free.pop().or_kind(ErrorKind::Internal, "memory is full")?;
                    promised -= 1;
                    lanes.push(Lane {
                        row: Some(i),
                        token,
                        position: row.position,
                        place,
                    });
                    row.position += 1;
                }
            }

            let mut ids = [0i64; TOKENS];
            // The previous run released its input buffers. Rotation overwrites the
            // same two entries of every row; only newly idle lanes need clearing.
            let turn = Arc::make_mut(&mut turns);
            if lanes.len() < active {
                turn[lanes.len() * side * side..active * side * side].fill(f16::ZERO);
            }
            active = lanes.len();
            let mask = Arc::make_mut(&mut masks);
            mask.fill(f16::from_f32(HIDDEN));
            for n in 0..TOKENS {
                let line = &mut mask[n * width..(n + 1) * width];
                line[MEMORY + n] = f16::ZERO;
                let Some(lane) = lanes.get(n) else { continue };
                ids[n] = i64::from(lane.token);
                config.rotation(
                    lane.position,
                    &mut turn[n * side * side..(n + 1) * side * side],
                );
                for place in &known {
                    line[*place] = f16::ZERO;
                }
                if let Some(i) = lane.row {
                    for place in &rows[i].places {
                        line[*place] = f16::ZERO;
                    }
                }
                for (before, other) in lanes[..n].iter().enumerate() {
                    if other.row.is_none() || other.row == lane.row {
                        line[MEMORY + before] = f16::ZERO;
                    }
                }
            }
            let t = TOKENS as i64;
            let inputs = vec![
                ("ids".to_owned(), Tensor::i64([t], &ids[..])),
                (
                    "turn".to_owned(),
                    Tensor::f16([t, side as i64, side as i64], turns.clone()),
                ),
                (
                    "mask".to_owned(),
                    Tensor::f16([t, width as i64], masks.clone()),
                ),
                (
                    "past".to_owned(),
                    Tensor {
                        shape: config.memory(MEMORY).iter().map(|n| *n as i64).collect(),
                        data: sumiya_inference::TensorData::F16(past.clone()),
                    },
                ),
            ];
            let out = self.0.network.run(inputs, ctl).await?;
            ctl.check()?;
            let [scores, next, fresh] = out.as_slice() else {
                return Err(Error::new(
                    ErrorKind::Gpu,
                    "the network gave something else",
                ));
            };
            let (
                sumiya_inference::TensorData::F32(scores),
                sumiya_inference::TensorData::I64(next),
                sumiya_inference::TensorData::F16(fresh),
            ) = (&scores.data, &next.data, &fresh.data)
            else {
                return Err(Error::new(ErrorKind::Gpu, "the network gave other types"));
            };
            ensure!(
                scores.iter().all(|s| s.is_finite()),
                Gpu,
                "the network lost its numbers"
            );

            let table = Arc::make_mut(&mut past);
            for slab in 0..slabs * heads {
                for (n, lane) in lanes.iter().enumerate() {
                    let from = (slab * TOKENS + n) * side;
                    let to = (slab * MEMORY + lane.place) * side;
                    table[to..to + side].copy_from_slice(&fresh[from..from + side]);
                }
            }
            let mut finished = Vec::new();
            for (n, lane) in lanes.iter().enumerate() {
                let Some(i) = lane.row else {
                    known.push(lane.place);
                    continue;
                };
                let row = &mut rows[i];
                row.places.push(lane.place);
                // Each row contributes one contiguous run of lanes.
                let last = lanes.get(n + 1).is_none_or(|l| l.row != lane.row);
                if !last || !row.pending.is_empty() {
                    continue;
                }
                let choices = n * CHOICES..(n + 1) * CHOICES;
                let chosen = choose(&next[choices.clone()], &scores[choices], &row.written);
                let over = self.0.stop.contains(&chosen);
                if !over {
                    row.written.push(chosen);
                    row.pending.push_back(chosen);
                }
                let complete = over || is_stuck(&row.written);
                if complete || row.written.len() >= row.limit {
                    finished.push((i, complete));
                }
            }
            finished.sort_unstable();
            for (i, complete) in finished.into_iter().rev() {
                let row = rows.remove(i);
                promised -= jobs[row.job].prompt.len() + row.limit - row.places.len();
                free.extend(row.places);
                done(
                    row.job,
                    complete.then(|| self.0.tokens.decode(&row.written)),
                );
            }
        }
    }
}

fn choose(ids: &[i64], scores: &[f32], written: &[u32]) -> u32 {
    let fair = |i: usize| {
        let score = scores[i];
        if !written.contains(&(ids[i] as u32)) {
            score
        } else if score > 0. {
            score / REPEATED
        } else {
            score * REPEATED
        }
    };
    let best = (0..ids.len()).max_by(|a, b| fair(*a).total_cmp(&fair(*b)));
    best.map_or(0, |i| ids[i] as u32)
}
/// The same few tokens over and over: nothing new will come.
fn is_stuck(written: &[u32]) -> bool {
    (1..=6).any(|size| {
        let times = if size == 1 { 12 } else { 6 };
        written.len() >= size * times && {
            let tail = &written[written.len() - size * times..];
            tail.iter().zip(&tail[size..]).all(|(a, b)| a == b)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repetition() {
        assert!(is_stuck(&[7; 12]));
        assert!(!is_stuck(&[7; 11]));
        assert!(is_stuck(&[1, 2].repeat(6)));
        assert!(!is_stuck(&(0..60).collect::<Vec<u32>>()));
        assert_eq!(choose(&[5, 6], &[10., 9.9], &[]), 5);
        assert_eq!(choose(&[5, 6], &[10., 9.9], &[5]), 6);
        assert_eq!(choose(&[5, 6], &[10., 2.], &[5]), 5);
    }
}
