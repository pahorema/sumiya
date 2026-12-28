//! Changes to a network on its way to WebGPU. The file and its digest stay as they are.
//!
//! - The provider (0.6.0) adds up a `GlobalAveragePool` in half precision. Beyond 65504 the
//!   sum has no value any more, and with it the whole picture; long before that its digits
//!   are wrong. `ReduceMean` is the same average, added up in full precision.
//! - Cards without 16-bit arithmetic, such as the GeForce GTX 900 and 1000, get the network
//!   in full precision. It takes twice the memory and gives the same picture.
use crate::onnx::{Fields, Value};
use half::f16;
use sumiya_core::{Error, ErrorKind, Result, ensure};

/// Codes of the standard.
const FULL: u64 = 1;
const HALF: u64 = 10;
/// The version of the operators in which `ReduceMean` started to take its axes as an input.
const AXES_ARE_INPUT: u64 = 18;
/// Name of that input.
const AXES: &[u8] = b"sumiya/height-and-width";
/// Graph attributes may contain further graphs. Bound recursion before the runtime
/// gets a chance to check the file.
const MAX_GRAPH_DEPTH: usize = 32;

/// The network as WebGPU needs it, or nothing if the file will do. `halves`: the card has
/// 16-bit arithmetic.
pub fn for_webgpu(file: &[u8], halves: bool) -> Result<Option<Vec<u8>>> {
    let mut change = Change {
        full: !halves,
        version: 0,
        axes: false,
        made: false,
    };
    for field in Fields(file) {
        // ModelProto.opset_import; the standard operators have no domain.
        let (8, Value::Bytes(set)) = field? else {
            continue;
        };
        let (mut standard, mut version) = (true, 0);
        for field in Fields(set) {
            match field? {
                (1, Value::Bytes(domain)) => standard = domain.is_empty() || domain == b"ai.onnx",
                (2, Value::Number(number)) => version = number,
                _ => {}
            }
        }
        if standard {
            change.version = version;
        }
    }
    // A detector can have hundreds of megabytes of weights. Do not copy
    // them into a new graph just to find that nothing needs changing.
    if halves && !has_average(file)? {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(file.len() * if halves { 1 } else { 2 } + 1024);
    for field in Fields(file) {
        match field? {
            (7, Value::Bytes(graph)) => put(&mut out, 7, &change.graph(graph, 0)?),
            (field, value) => copy(&mut out, field, value),
        }
    }
    Ok(change.made.then_some(out))
}

fn standard_op(raw: &[u8]) -> Result<&[u8]> {
    let (mut kind, mut standard) = (&b""[..], true);
    for field in Fields(raw) {
        match field? {
            (4, Value::Bytes(name)) => kind = name,
            (7, Value::Bytes(domain)) => standard = domain.is_empty() || domain == b"ai.onnx",
            _ => {}
        }
    }
    Ok(if standard { kind } else { b"" })
}

fn has_average(file: &[u8]) -> Result<bool> {
    for field in Fields(file) {
        if let (7, Value::Bytes(graph)) = field? {
            for field in Fields(graph) {
                if let (1, Value::Bytes(node)) = field?
                    && standard_op(node)? == b"GlobalAveragePool"
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

struct Change {
    full: bool,
    version: u64,
    /// Some average of this graph needs its axes as an input.
    axes: bool,
    made: bool,
}
impl Change {
    fn graph(&mut self, raw: &[u8], depth: usize) -> Result<Vec<u8>> {
        ensure!(
            depth < MAX_GRAPH_DEPTH,
            Unsupported,
            "too many nested graphs"
        );
        let outside = std::mem::take(&mut self.axes);
        let mut out = Vec::with_capacity(raw.len() * if self.full { 2 } else { 1 } + 1024);
        for field in Fields(raw) {
            match field? {
                (1, Value::Bytes(node)) => {
                    let node = self.node(node, depth)?;
                    put(&mut out, 1, &node);
                }
                (5, Value::Bytes(tensor)) if self.full => {
                    let tensor = self.tensor(tensor)?;
                    put(&mut out, 5, &tensor);
                }
                // Inputs, outputs and what lies between.
                (field @ 11..=13, Value::Bytes(port)) if self.full => {
                    put(&mut out, field, &self.port_in_full(port, &[2, 1, 1])?);
                }
                (field, value) => copy(&mut out, field, value),
            }
        }
        if std::mem::replace(&mut self.axes, outside) {
            const WHOLE: u64 = 7;
            let mut tensor = Vec::new();
            number(&mut tensor, 1, 2);
            number(&mut tensor, 2, WHOLE);
            put(&mut tensor, 8, AXES);
            put(&mut tensor, 9, &[2i64, 3].map(i64::to_le_bytes).concat());
            put(&mut out, 5, &tensor);
        }
        Ok(out)
    }

    fn node(&mut self, raw: &[u8], depth: usize) -> Result<Vec<u8>> {
        let kind = standard_op(raw)?;
        let average = kind == b"GlobalAveragePool";
        if !average && !self.full {
            return Ok(raw.to_owned());
        }
        let mut out = Vec::with_capacity(raw.len() + 64);
        for field in Fields(raw) {
            match field? {
                (1, value @ Value::Bytes(_)) if average => {
                    copy(&mut out, 1, value);
                    if self.version >= AXES_ARE_INPUT {
                        self.axes = true;
                        put(&mut out, 1, AXES);
                    }
                }
                (4, _) if average => put(&mut out, 4, b"ReduceMean"),
                (5, Value::Bytes(attribute)) => {
                    let attribute = self.attribute(attribute, kind == b"Cast", depth)?;
                    put(&mut out, 5, &attribute);
                }
                (field, value) => copy(&mut out, field, value),
            }
        }
        if average {
            self.made = true;
            if self.version < AXES_ARE_INPUT {
                const WHOLE_NUMBERS: u64 = 7;
                let mut axes = Vec::new();
                put(&mut axes, 1, b"axes");
                number(&mut axes, 8, 2);
                number(&mut axes, 8, 3);
                number(&mut axes, 20, WHOLE_NUMBERS);
                put(&mut out, 5, &axes);
            }
        }
        Ok(out)
    }

    /// Only for the change to full precision.
    fn attribute(&mut self, raw: &[u8], cast: bool, depth: usize) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(raw.len() + 16);
        for field in Fields(raw) {
            match field? {
                (3, Value::Number(HALF)) if cast && self.full => {
                    self.made = true;
                    number(&mut out, 3, FULL);
                }
                (field @ (5 | 10), Value::Bytes(tensor)) if self.full => {
                    let tensor = self.tensor(tensor)?;
                    put(&mut out, field, &tensor);
                }
                (field @ (6 | 11), Value::Bytes(graph)) => {
                    let graph = self.graph(graph, depth + 1)?;
                    put(&mut out, field, &graph);
                }
                (field, value) => copy(&mut out, field, value),
            }
        }
        Ok(out)
    }

    fn tensor(&mut self, raw: &[u8]) -> Result<Vec<u8>> {
        let mut halves: Vec<f16> = Vec::new();
        let (mut kind, mut elsewhere) = (0, false);
        for field in Fields(raw) {
            match field? {
                (2, Value::Number(code)) => kind = code,
                (14, Value::Number(place)) => elsewhere = place != 0,
                _ => {}
            }
        }
        if kind != HALF {
            return Ok(raw.to_owned());
        }
        if elsewhere {
            return Err(
                Error::new(ErrorKind::Unsupported, "external half-precision weights")
                    .key("error-gpu-precision"),
            );
        }
        self.made = true;
        let mut out = Vec::with_capacity(raw.len() * 2);
        for field in Fields(raw) {
            match field? {
                (2, _) => number(&mut out, 2, FULL),
                // Written one by one, in the lower half of longer numbers.
                (5, Value::Number(bits)) => halves.push(f16::from_bits(bits as u16)),
                (5, Value::Bytes(many)) => {
                    let mut many = Fields(many);
                    while !many.is_empty() {
                        halves.push(f16::from_bits(many.number()? as u16));
                    }
                }
                (9, Value::Bytes(bytes)) => {
                    let (pairs, rest) = bytes.as_chunks();
                    ensure!(rest.is_empty(), Corrupt, "half a number in the model");
                    halves.extend(pairs.iter().map(|pair| f16::from_le_bytes(*pair)));
                }
                (field, value) => copy(&mut out, field, value),
            }
        }
        let bytes: Vec<u8> = halves
            .iter()
            .flat_map(|half| half.to_f32().to_le_bytes())
            .collect();
        put(&mut out, 9, &bytes);
        Ok(out)
    }

    /// `ValueInfoProto.type.tensor_type.elem_type`: the way to the number is in `path`.
    fn port_in_full(&mut self, raw: &[u8], path: &[u64]) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(raw.len());
        for field in Fields(raw) {
            match (field?, path) {
                ((field, Value::Bytes(inside)), [next, rest @ ..]) if field == *next => {
                    put(&mut out, field, &self.port_in_full(inside, rest)?);
                }
                ((field, Value::Number(HALF)), [last]) if field == *last => {
                    self.made = true;
                    number(&mut out, field, FULL);
                }
                ((field, value), _) => copy(&mut out, field, value),
            }
        }
        Ok(out)
    }
}

fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}
fn number(out: &mut Vec<u8>, field: u64, value: u64) {
    varint(out, field << 3);
    varint(out, value);
}
fn put(out: &mut Vec<u8>, field: u64, content: &[u8]) {
    varint(out, field << 3 | 2);
    varint(out, content.len() as u64);
    out.extend_from_slice(content);
}
fn copy(out: &mut Vec<u8>, field: u64, value: Value<'_>) {
    match value {
        Value::Number(value) => number(out, field, value),
        Value::Bytes(content) => put(out, field, content),
        Value::Fixed(content) => {
            varint(out, field << 3 | if content.len() == 8 { 1 } else { 5 });
            out.extend_from_slice(content);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onnx::{Element, signature};
    use proptest::prelude::*;

    fn message(parts: &[(u64, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        for (field, content) in parts {
            put(&mut out, *field, content);
        }
        out
    }
    fn port(name: &str) -> Vec<u8> {
        let mut tensor = Vec::new();
        number(&mut tensor, 1, HALF);
        message(&[(1, name.as_bytes()), (2, &message(&[(1, &tensor)]))])
    }
    /// An average, a conversion and a weight, in half precision.
    fn model(version: u64) -> Vec<u8> {
        let average = message(&[(1, b"x"), (2, b"mean"), (4, b"GlobalAveragePool")]);
        let mut to = message(&[(1, b"to")]);
        number(&mut to, 3, HALF);
        let cast = message(&[(1, b"mean"), (2, b"y"), (4, b"Cast"), (5, &to)]);
        let mut weight = Vec::new();
        number(&mut weight, 1, 2);
        number(&mut weight, 2, HALF);
        put(&mut weight, 8, b"w");
        let halves = [1.5, -2.].map(|x| f16::from_f32(x).to_le_bytes());
        put(&mut weight, 9, &halves.concat());
        let graph = message(&[
            (1, &average),
            (1, &cast),
            (5, &weight),
            (11, &port("x")),
            (12, &port("y")),
        ]);
        let mut set = Vec::new();
        number(&mut set, 2, version);
        message(&[(7, &graph), (8, &set)])
    }
    fn has(raw: &[u8], what: &[u8]) -> bool {
        raw.windows(what.len()).any(|w| w == what)
    }

    #[test]
    fn averages_change_and_the_rest_stays() {
        let file = model(17);
        let changed = for_webgpu(&file, true).unwrap().unwrap();
        assert!(has(&changed, b"ReduceMean") && !has(&changed, b"GlobalAveragePool"));
        assert!(has(&changed, b"axes") && !has(&changed, AXES));
        assert_eq!(signature(&changed).unwrap(), signature(&file).unwrap());
        // Nothing left to do the second time.
        assert_eq!(for_webgpu(&changed, true).unwrap(), None);
        // The newer form has the axes among the inputs, and once among the weights.
        let newer = for_webgpu(&model(18), true).unwrap().unwrap();
        let times = newer.windows(AXES.len()).filter(|w| *w == AXES).count();
        assert_eq!(times, 2);
    }
    #[test]
    fn everything_in_full_precision() {
        let changed = for_webgpu(&model(17), false).unwrap().unwrap();
        let ports = signature(&changed).unwrap();
        assert_eq!(ports.inputs[0].element, Element::F32);
        assert_eq!(ports.outputs[0].element, Element::F32);
        assert!(has(&changed, &[1.5f32, -2.].map(f32::to_le_bytes).concat()));
        // `to = 1` where it was 10.
        assert!(has(&changed, b"\x02to\x18\x01") && !has(&changed, b"\x02to\x18\x0a"));
        assert_eq!(for_webgpu(&changed, false).unwrap(), None);
    }
    #[test]
    fn half_precision_without_weights_or_casts() {
        let relu = message(&[(1, b"x"), (2, b"y"), (4, b"Relu")]);
        let graph = message(&[(1, &relu), (11, &port("x")), (12, &port("y"))]);
        let file = message(&[(7, &graph)]);
        assert_eq!(for_webgpu(&file, true).unwrap(), None);
        let changed = for_webgpu(&file, false).unwrap().unwrap();
        let ports = signature(&changed).unwrap();
        assert_eq!(ports.inputs[0].element, Element::F32);
        assert_eq!(ports.outputs[0].element, Element::F32);
        assert_eq!(for_webgpu(&changed, false).unwrap(), None);
    }

    #[test]
    fn external_half_precision_weights_explain_what_the_card_needs() {
        let mut weight = Vec::new();
        number(&mut weight, 2, HALF);
        number(&mut weight, 14, 1);
        let file = message(&[(7, &message(&[(5, &weight)]))]);
        assert_eq!(for_webgpu(&file, true).unwrap(), None);
        let error = for_webgpu(&file, false).unwrap_err();
        assert_eq!(error.message_key(), "error-gpu-precision");
    }

    #[test]
    fn limits_nested_graphs_before_conversion() {
        let mut graph = Vec::new();
        for _ in 0..MAX_GRAPH_DEPTH {
            let branch = message(&[(1, b"then_branch"), (6, &graph)]);
            let node = message(&[(4, b"If"), (5, &branch)]);
            graph = message(&[(1, &node)]);
        }
        let file = message(&[(7, &graph)]);
        assert!(for_webgpu(&file, false).is_err());
    }

    proptest! {
        #[test]
        fn never_panics(raw in proptest::collection::vec(any::<u8>(), 0..300), halves: bool) {
            let _ = for_webgpu(&raw, halves);
        }
    }
}
