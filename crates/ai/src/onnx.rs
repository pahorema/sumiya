//! Writes the few parts of the ONNX format a network described in code needs. Weights
//! are never copied: the file points at the places inside the weights as published.
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use sumiya_core::{Context, ErrorKind, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    F32 = 1,
    U8 = 2,
    I64 = 7,
    F16 = 10,
    Bf16 = 16,
    F8e4m3 = 17,
}

/// Bytes of a tensor inside another file of the same folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub file: String,
    pub offset: u64,
    pub length: u64,
}

fn number(out: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
fn int(out: &mut Vec<u8>, field: u64, n: i64) {
    number(out, field << 3);
    number(out, n as u64);
}
fn bytes(out: &mut Vec<u8>, field: u64, content: &[u8]) {
    number(out, field << 3 | 2);
    number(out, content.len() as u64);
    out.extend_from_slice(content);
}

#[derive(Clone)]
pub enum Attribute<'a> {
    Int(&'a str, i64),
    Ints(&'a str, &'a [i64]),
    Float(&'a str, f32),
}

/// A graph while it is being described. Every operation returns the name of its result.
#[derive(Default)]
pub struct Graph {
    nodes: Vec<u8>,
    constants: Vec<u8>,
    ports: Vec<u8>,
    results: Vec<u8>,
    count: usize,
}
impl Graph {
    fn name(&mut self) -> String {
        self.count += 1;
        let mut name = String::from("t");
        let _ = write!(name, "{}", self.count);
        name
    }
    fn port(name: &str, kind: Kind, shape: &[i64]) -> Vec<u8> {
        let mut sides = Vec::new();
        for side in shape {
            let mut dimension = Vec::new();
            int(&mut dimension, 1, *side);
            bytes(&mut sides, 1, &dimension);
        }
        let mut tensor = Vec::new();
        int(&mut tensor, 1, kind as i64);
        bytes(&mut tensor, 2, &sides);
        let mut class = Vec::new();
        bytes(&mut class, 1, &tensor);
        let mut port = Vec::new();
        bytes(&mut port, 1, name.as_bytes());
        bytes(&mut port, 2, &class);
        port
    }
    pub fn input(&mut self, name: &str, kind: Kind, shape: &[i64]) -> String {
        let port = Self::port(name, kind, shape);
        bytes(&mut self.ports, 11, &port);
        name.to_owned()
    }
    pub fn output(&mut self, value: &str, name: &str, kind: Kind, shape: &[i64]) {
        self.node("Identity", &[value], &[name], &[]);
        let port = Self::port(name, kind, shape);
        bytes(&mut self.results, 12, &port);
    }
    fn tensor(&mut self, kind: Kind, shape: &[i64], fill: impl FnOnce(&mut Vec<u8>)) -> String {
        let name = self.name();
        let mut tensor = Vec::new();
        for side in shape {
            int(&mut tensor, 1, *side);
        }
        int(&mut tensor, 2, kind as i64);
        bytes(&mut tensor, 8, name.as_bytes());
        fill(&mut tensor);
        bytes(&mut self.constants, 5, &tensor);
        name
    }
    pub fn half(&mut self, value: f32) -> String {
        let raw = half::f16::from_f32(value).to_le_bytes();
        self.tensor(Kind::F16, &[], |t| bytes(t, 9, &raw))
    }
    pub fn ints(&mut self, values: &[i64]) -> String {
        let raw: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.tensor(Kind::I64, &[values.len() as i64], |t| bytes(t, 9, &raw))
    }
    /// A constant that stays where it is.
    pub fn stored(&mut self, kind: Kind, shape: &[i64], place: &Place) -> String {
        self.tensor(kind, shape, |t| {
            let mut entry = |key: &str, value: &str| {
                let mut pair = Vec::new();
                bytes(&mut pair, 1, key.as_bytes());
                bytes(&mut pair, 2, value.as_bytes());
                bytes(t, 13, &pair);
            };
            entry("location", &place.file);
            entry("offset", &place.offset.to_string());
            entry("length", &place.length.to_string());
            int(t, 14, 1);
        })
    }

    pub(crate) fn node(
        &mut self,
        op: &str,
        inputs: &[&str],
        outputs: &[&str],
        attributes: &[Attribute<'_>],
    ) {
        // Operators of ONNX Runtime itself are written with their domain.
        let (domain, op) = op.rsplit_once('.').unwrap_or(("", op));
        let mut node = Vec::new();
        for name in inputs {
            bytes(&mut node, 1, name.as_bytes());
        }
        for name in outputs {
            bytes(&mut node, 2, name.as_bytes());
        }
        bytes(&mut node, 3, outputs[0].as_bytes());
        bytes(&mut node, 4, op.as_bytes());
        for attribute in attributes {
            let mut raw = Vec::new();
            match attribute {
                Attribute::Int(name, value) => {
                    bytes(&mut raw, 1, name.as_bytes());
                    int(&mut raw, 3, *value);
                    int(&mut raw, 20, 2);
                }
                Attribute::Float(name, value) => {
                    bytes(&mut raw, 1, name.as_bytes());
                    number(&mut raw, 2 << 3 | 5);
                    raw.extend(value.to_le_bytes());
                    int(&mut raw, 20, 1);
                }
                Attribute::Ints(name, values) => {
                    bytes(&mut raw, 1, name.as_bytes());
                    for value in *values {
                        int(&mut raw, 8, *value);
                    }
                    int(&mut raw, 20, 7);
                }
            }
            bytes(&mut node, 5, &raw);
        }
        if !domain.is_empty() {
            bytes(&mut node, 7, domain.as_bytes());
        }
        bytes(&mut self.nodes, 1, &node);
    }
    pub fn op(&mut self, op: &str, inputs: &[&str], attributes: &[Attribute<'_>]) -> String {
        let name = self.name();
        self.node(op, inputs, &[&name], attributes);
        name
    }
    pub fn ops(
        &mut self,
        op: &str,
        inputs: &[&str],
        results: usize,
        attributes: &[Attribute<'_>],
    ) -> Vec<String> {
        let names: Vec<String> = (0..results).map(|_| self.name()).collect();
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        self.node(op, inputs, &list, attributes);
        names
    }
    pub fn cast(&mut self, value: &str, to: Kind) -> String {
        self.op("Cast", &[value], &[Attribute::Int("to", to as i64)])
    }
    pub fn reshape(&mut self, value: &str, shape: &[i64]) -> String {
        let shape = self.ints(shape);
        self.op("Reshape", &[value, &shape], &[])
    }
    pub fn transpose(&mut self, value: &str, order: &[i64]) -> String {
        self.op("Transpose", &[value], &[Attribute::Ints("perm", order)])
    }
    pub fn concat(&mut self, values: &[&str], axis: i64) -> String {
        self.op("Concat", values, &[Attribute::Int("axis", axis)])
    }

    pub fn finish(self) -> Vec<u8> {
        let mut graph = self.nodes;
        bytes(&mut graph, 2, b"sumiya");
        graph.extend(self.constants);
        graph.extend(self.ports);
        graph.extend(self.results);
        let mut model = Vec::with_capacity(graph.len() + 64);
        int(&mut model, 1, 9);
        bytes(&mut model, 2, b"Sumiya");
        bytes(&mut model, 7, &graph);
        for (domain, version) in [("", 19), ("com.microsoft", 1)] {
            let mut opset = Vec::new();
            bytes(&mut opset, 1, domain.as_bytes());
            int(&mut opset, 2, version);
            bytes(&mut model, 8, &opset);
        }
        model
    }
}

type Field<'a> = (u64, &'a [u8], &'a [u8]);
/// The fields of one message: number, whole field, content.
fn fields(mut raw: &[u8]) -> Result<Vec<Field<'_>>> {
    fn take(raw: &mut &[u8]) -> Option<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let (byte, rest) = raw.split_first()?;
            *raw = rest;
            value |= u64::from(byte & 127) << shift;
            if *byte < 128 {
                return Some(value);
            }
        }
        None
    }
    let mut out = Vec::new();
    while !raw.is_empty() {
        let whole = raw;
        let mut step = || {
            let key = take(&mut raw)?;
            let size = match key & 7 {
                0 => {
                    take(&mut raw)?;
                    0
                }
                1 => 8,
                2 => usize::try_from(take(&mut raw)?).ok()?,
                5 => 4,
                _ => return None,
            };
            let (content, rest) = raw.split_at_checked(size)?;
            raw = rest;
            Some((key >> 3, content))
        };
        let (field, content) = step().or_kind(ErrorKind::Corrupt, "not an ONNX file")?;
        out.push((field, &whole[..whole.len() - raw.len()], content));
    }
    Ok(out)
}
/// The same network, answering with the best class of its last axis and how sure it is
/// instead of the score of every class. What comes back from the card shrinks from
/// tens of megabytes to a few hundred numbers.
pub fn best_only(model: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(model.len() + 512);
    for (field, whole, content) in fields(model)? {
        if field != 7 {
            out.extend_from_slice(whole);
            continue;
        }
        let mut graph = Vec::with_capacity(content.len() + 512);
        let mut answer = None;
        for (field, whole, content) in fields(content)? {
            if field == 12 {
                let name = fields(content)?
                    .into_iter()
                    .find(|(f, ..)| *f == 1)
                    .map(|(.., name)| name.to_vec());
                answer = answer.or(name);
            } else {
                graph.extend_from_slice(whole);
            }
        }
        let answer = String::from_utf8(answer.unwrap_or_default())
            .or_kind(ErrorKind::Corrupt, "output name")?;
        let mut tail = Graph::default();
        let options = [Attribute::Int("keepdims", 0)];
        tail.node(
            "ArgMax",
            &[&answer],
            &["best"],
            &[Attribute::Int("axis", -1), Attribute::Int("keepdims", 0)],
        );
        tail.node(
            "ReduceMax",
            &[&answer],
            &["sure"],
            &[Attribute::Ints("axes", &[-1]), options[0].clone()],
        );
        graph.extend(tail.nodes);
        for (name, kind) in [
            ("best", Kind::I64),
            (
                "sure",
                if is_half(content)? {
                    Kind::F16
                } else {
                    Kind::F32
                },
            ),
        ] {
            let mut class = Vec::new();
            let mut tensor = Vec::new();
            int(&mut tensor, 1, kind as i64);
            bytes(&mut class, 1, &tensor);
            let mut port = Vec::new();
            bytes(&mut port, 1, name.as_bytes());
            bytes(&mut port, 2, &class);
            bytes(&mut graph, 12, &port);
        }
        bytes(&mut out, 7, &graph);
    }
    Ok(out)
}
/// Whether the first output is in half precision.
fn is_half(graph: &[u8]) -> Result<bool> {
    let mut raw = graph;
    for wanted in [12, 2, 1] {
        raw = fields(raw)?
            .into_iter()
            .find(|(f, ..)| *f == wanted)
            .map(|(.., content)| content)
            .or_kind(ErrorKind::Corrupt, "an output without a type")?;
    }
    Ok(raw.starts_with(&[8, Kind::F16 as u8]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn the_answer_is_replaced() {
        let mut g = Graph::default();
        let x = g.input("x", Kind::F16, &[2, 3, 9]);
        let y = g.op("Relu", &[&x], &[]);
        g.output(&y, "scores", Kind::F16, &[2, 3, 9]);
        let model = best_only(&g.finish()).unwrap();
        let graph = fields(&model)
            .unwrap()
            .into_iter()
            .find(|f| f.0 == 7)
            .unwrap()
            .2;
        let outputs: Vec<_> = fields(graph)
            .unwrap()
            .into_iter()
            .filter(|f| f.0 == 12)
            .collect();
        assert_eq!(outputs.len(), 2);
        assert!(!is_half(graph).unwrap());
        assert!(best_only(&model[..model.len() - 5]).is_err());
    }
    proptest! {
        #[test]
        fn never_panics(raw in proptest::collection::vec(any::<u8>(), 0..200)) {
            let _ = best_only(&raw);
        }
    }
}
