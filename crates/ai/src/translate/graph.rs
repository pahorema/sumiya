//! The translation network as a graph of fixed size.
//!
//! The published weights come without a graph that runs on every card without the
//! processor, so the graph is described here. It takes [`TOKENS`] tokens at a time,
//! whatever they belong to: the instructions, or the next word of several balloons at
//! once. What was read before is a table of [`MEMORY`] places handed in with every run,
//! and a mask says which of them each token may look at. One size for everything means
//! one session, and a second copy of the weights would not fit on many cards.
use super::pack::{BLOCK, Layout};
use crate::onnx::{Attribute, Graph, Kind};
use half::f16;
use serde::Deserialize;
use std::path::Path;
use sumiya_core::{Context, ErrorKind, Result, ensure};

/// Tokens per run.
pub const TOKENS: usize = 64;
/// Tokens that can be remembered.
pub const MEMORY: usize = 768;
/// Best continuations reported for each token.
pub const CHOICES: usize = 8;

#[derive(Clone, Debug, Deserialize)]
pub struct Config {
    pub num_hidden_layers: usize,
    pub num_attention_heads: usize,
    pub num_key_value_heads: usize,
    pub head_dim: usize,
    pub rms_norm_eps: f32,
    #[serde(default)]
    pub rope_theta: Option<f64>,
    #[serde(default)]
    pub rope_scaling: Option<Scaling>,
    #[serde(default)]
    pub rope_parameters: Option<Scaling>,
    #[serde(default)]
    pub use_qk_norm: bool,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Scaling {
    #[serde(default)]
    pub alpha: Option<f64>,
    #[serde(default)]
    pub rope_theta: Option<f64>,
}
impl Config {
    pub fn read(file: &Path) -> Result<Self> {
        let config: Self = serde_json::from_slice(&std::fs::read(file)?)?;
        ensure!(
            config.num_key_value_heads > 0
                && config
                    .num_attention_heads
                    .is_multiple_of(config.num_key_value_heads)
                && config.head_dim.is_multiple_of(2)
                && (1..=128).contains(&config.num_hidden_layers),
            Unsupported,
            "unusual network: {config:?}"
        );
        Ok(config)
    }
    /// Shape of the table of what was read: keys and values of every layer.
    pub fn memory(&self, places: usize) -> [usize; 4] {
        [
            self.num_hidden_layers * 2,
            self.num_key_value_heads,
            places,
            self.head_dim,
        ]
    }
    /// The matrix that tells a token its position, by turning pairs of its numbers.
    pub fn rotation(&self, position: usize, turn: &mut [f16]) {
        let base = self
            .rope_theta
            .or(self.rope_parameters.as_ref().and_then(|p| p.rope_theta))
            .unwrap_or(10_000.);
        let side = self.head_dim as f64;
        // The published network stretches the base instead of the positions.
        let base = self
            .rope_scaling
            .as_ref()
            .and_then(|s| s.alpha)
            .map_or(base, |alpha| base * alpha.powf(side / (side - 2.)));
        let half = self.head_dim / 2;
        for i in 0..half {
            let angle = position as f64 / base.powf(2. * i as f64 / side);
            let (s, c) = angle.sin_cos();
            let (c, s) = (f16::from_f64(c), f16::from_f64(s));
            let j = i + half;
            turn[i * self.head_dim + i] = c;
            turn[j * self.head_dim + j] = c;
            turn[i * self.head_dim + j] = s;
            turn[j * self.head_dim + i] = -s;
        }
    }
}

struct Builder<'a> {
    g: Graph,
    layout: &'a Layout,
    config: &'a Config,
}
impl Builder<'_> {
    fn stored(&mut self, name: &str) -> Result<String> {
        let stored = self
            .layout
            .half(name)
            .or_kind(ErrorKind::Corrupt, format!("the weights have no {name}"))?;
        Ok(self.g.stored(stored.kind, &stored.shape, &stored.place))
    }
    /// Multiply by a matrix kept in four bits.
    fn linear(&mut self, x: &str, name: &str) -> Result<String> {
        let name = format!("{name}.weight");
        let small = self
            .layout
            .get(&name)
            .or_kind(ErrorKind::Corrupt, format!("the weights have no {name}"))?;
        let per_row = small.columns / BLOCK as i64;
        let blocks = self.g.stored(
            Kind::U8,
            &[small.rows, per_row, BLOCK as i64 / 2],
            &small.blocks,
        );
        let scales = self
            .g
            .stored(Kind::F16, &[small.rows * per_row], &small.scales);
        let zeros = self
            .g
            .stored(Kind::U8, &[small.zeros.length as i64], &small.zeros);
        Ok(self.g.op(
            "com.microsoft.MatMulNBits",
            &[x, &blocks, &scales, &zeros],
            &[
                Attribute::Int("K", small.columns),
                Attribute::Int("N", small.rows),
                Attribute::Int("bits", 4),
                Attribute::Int("block_size", BLOCK as i64),
            ],
        ))
    }
    /// Root mean square normalisation, worked out in full precision inside.
    fn norm(&mut self, x: &str, name: &str) -> Result<String> {
        let w = self.stored(&format!("{name}.weight"))?;
        let w = self.g.cast(&w, Kind::F16);
        Ok(self.g.op(
            "SimplifiedLayerNormalization",
            &[x, &w],
            &[
                Attribute::Int("axis", -1),
                Attribute::Float("epsilon", self.config.rms_norm_eps),
                Attribute::Int("stash_type", 1),
            ],
        ))
    }
}

/// Describe the network. The file must lie beside the weights. `few`: an operation may not
/// have many results, because WebGPU passes only a handful of buffers to each.
pub fn build(config: &Config, layout: &Layout, few: bool) -> Result<Vec<u8>> {
    let (n, m, d) = (TOKENS as i64, MEMORY as i64, config.head_dim as i64);
    let (heads, pairs) = (
        config.num_attention_heads as i64,
        config.num_key_value_heads as i64,
    );
    let group = heads / pairs;
    let layers = config.num_hidden_layers;
    let mut g = Graph::default();
    let ids = g.input("ids", Kind::I64, &[n]);
    let spin = g.input("turn", Kind::F16, &[n, d, d]);
    let mask = g.input("mask", Kind::F16, &[n, m + n]);
    let past = g.input("past", Kind::F16, &[layers as i64 * 2, pairs, m, d]);
    let mut b = Builder { g, layout, config };

    let table = b.stored("model.embed_tokens.weight")?;
    let x =
        b.g.op("Gather", &[&table, &ids], &[Attribute::Int("axis", 0)]);
    let mut x = x;
    let before: Vec<String> = if few {
        let axis = b.g.ints(&[0]);
        (0..layers as i64 * 2)
            .map(|slab| {
                let (from, to) = (b.g.ints(&[slab]), b.g.ints(&[slab + 1]));
                b.g.op("Slice", &[&past, &from, &to, &axis], &[])
            })
            .collect()
    } else {
        let sizes = b.g.ints(&vec![1; layers * 2]);
        b.g.ops(
            "Split",
            &[&past, &sizes],
            layers * 2,
            &[Attribute::Int("axis", 0)],
        )
    };
    let shrink = b.g.half(1. / (config.head_dim as f32).sqrt());
    let mut fresh: Vec<String> = Vec::new();
    for layer in 0..layers {
        let name = |part: &str| format!("model.layers.{layer}.{part}");
        let a = b.norm(&x, &name("input_layernorm"))?;
        let side = |b: &mut Builder<'_>, part: &str, count: i64, turn: bool| -> Result<String> {
            let v = b.linear(&a, &name(&format!("self_attn.{part}_proj")))?;
            let mut v = b.g.reshape(&v, &[n, count, d]);
            if turn {
                if b.config.use_qk_norm {
                    let of = if part == "q" { "query" } else { "key" };
                    v = b.norm(&v, &name(&format!("self_attn.{of}_layernorm")))?;
                }
                v = b.g.op("MatMul", &[&v, &spin], &[]);
            }
            Ok(b.g.transpose(&v, &[1, 0, 2]))
        };
        let q = side(&mut b, "q", heads, true)?;
        let k = side(&mut b, "k", pairs, true)?;
        let v = side(&mut b, "v", pairs, false)?;
        let mut whole = |b: &mut Builder<'_>, new: &str, slot: usize| {
            let flat = b.g.reshape(&before[slot], &[pairs, m, d]);
            fresh.push(b.g.reshape(new, &[1, pairs, n, d]));
            b.g.concat(&[&flat, new], 1)
        };
        let keys = whole(&mut b, &k, layer * 2);
        let values = whole(&mut b, &v, layer * 2 + 1);
        // Several question heads share one key head: they become more rows of it.
        let q = b.g.op("Mul", &[&q, &shrink], &[]);
        let q = b.g.reshape(&q, &[pairs, group * n, d]);
        let keys = b.g.transpose(&keys, &[0, 2, 1]);
        let score = b.g.op("MatMul", &[&q, &keys], &[]);
        let score = b.g.reshape(&score, &[pairs, group, n, m + n]);
        let score = b.g.op("Add", &[&score, &mask], &[]);
        let share = b.g.op("Softmax", &[&score], &[Attribute::Int("axis", -1)]);
        let share = b.g.reshape(&share, &[pairs, group * n, m + n]);
        let seen = b.g.op("MatMul", &[&share, &values], &[]);
        let seen = b.g.reshape(&seen, &[heads, n, d]);
        let seen = b.g.transpose(&seen, &[1, 0, 2]);
        let seen = b.g.reshape(&seen, &[n, heads * d]);
        let seen = b.linear(&seen, &name("self_attn.o_proj"))?;
        x = b.g.op("Add", &[&x, &seen], &[]);

        let h = b.norm(&x, &name("post_attention_layernorm"))?;
        let gate = b.linear(&h, &name("mlp.gate_proj"))?;
        let up = b.linear(&h, &name("mlp.up_proj"))?;
        let open = b.g.op("Sigmoid", &[&gate], &[]);
        let gate = b.g.op("Mul", &[&gate, &open], &[]);
        let h = b.g.op("Mul", &[&gate, &up], &[]);
        let h = b.linear(&h, &name("mlp.down_proj"))?;
        x = b.g.op("Add", &[&x, &h], &[]);
    }
    let x = b.norm(&x, "model.norm")?;
    let head = if layout.half("lm_head.weight").is_some() {
        b.stored("lm_head.weight")?
    } else {
        table
    };
    let logits = b.g.op("Gemm", &[&x, &head], &[Attribute::Int("transB", 1)]);
    let logits = b.g.cast(&logits, Kind::F32);
    let count = b.g.ints(&[CHOICES as i64]);
    let best =
        b.g.ops("TopK", &[&logits, &count], 2, &[Attribute::Int("axis", -1)]);
    let list: Vec<&str> = fresh.iter().map(String::as_str).collect();
    let fresh = b.g.concat(&list, 0);
    let c = CHOICES as i64;
    b.g.output(&best[0], "scores", Kind::F32, &[n, c]);
    b.g.output(&best[1], "next", Kind::I64, &[n, c]);
    b.g.output(
        &fresh,
        "fresh",
        Kind::F16,
        &[layers as i64 * 2, pairs, n, d],
    );
    Ok(b.g.finish())
}
