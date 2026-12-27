//! Reads just enough of an ONNX file to know what goes in and what comes out, before
//! any session exists. The names of the symbolic dimensions are needed to fix them.
use sumiya_core::{Context, ErrorKind, Result, bail, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Element {
    F32,
    F16,
    I64,
    Other,
}
impl Element {
    fn from_code(code: u64) -> Self {
        match code {
            1 => Self::F32,
            10 => Self::F16,
            7 => Self::I64,
            _ => Self::Other,
        }
    }
}
impl From<ort::value::TensorElementType> for Element {
    fn from(kind: ort::value::TensorElementType) -> Self {
        use ort::value::TensorElementType as T;
        match kind {
            T::Float32 => Self::F32,
            T::Float16 => Self::F16,
            T::Int64 => Self::I64,
            _ => Self::Other,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dimension {
    Fixed(i64),
    Named(String),
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    pub name: String,
    pub element: Element,
    pub shape: Vec<Dimension>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signature {
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
}

/// More ports than any network Sumiya can use.
const MAX_PORTS: usize = 256;

pub fn signature(file: &[u8]) -> Result<Signature> {
    parse(file, false)
}

/// A model the reader installs must contain its own weights.
pub(crate) fn standalone(file: &[u8]) -> Result<Signature> {
    parse(file, true)
}
fn parse(file: &[u8], standalone: bool) -> Result<Signature> {
    let mut found = Signature::default();
    let mut constants = Vec::new();
    let mut graphs = 0;
    for field in Fields(file) {
        // ModelProto.graph
        let (7, Value::Bytes(graph)) = field? else {
            continue;
        };
        graphs += 1;
        for field in Fields(graph) {
            match field? {
                // GraphProto.initializer, whose field 8 is the name
                (5, Value::Bytes(tensor)) => {
                    for field in Fields(tensor) {
                        match field? {
                            (8, Value::Bytes(name)) => constants.push(name),
                            (13, Value::Bytes(_)) | (14, Value::Number(1)) if standalone => {
                                bail!(Unsupported, "the model uses external weights")
                            }
                            _ => {}
                        }
                    }
                }
                (11, Value::Bytes(raw)) => found.inputs.push(port(raw)?),
                (12, Value::Bytes(raw)) => found.outputs.push(port(raw)?),
                _ => {}
            }
            ensure!(
                found.inputs.len() <= MAX_PORTS && found.outputs.len() <= MAX_PORTS,
                Unsupported,
                "too many inputs or outputs"
            );
        }
    }
    ensure!(graphs == 1, Corrupt, "not an ONNX model");
    // Old exporters also list the weights among the inputs.
    found
        .inputs
        .retain(|p| !constants.contains(&p.name.as_bytes()));
    ensure!(
        !found.inputs.is_empty() && !found.outputs.is_empty(),
        Corrupt,
        "the model has no inputs or no outputs"
    );
    Ok(found)
}

fn port(raw: &[u8]) -> Result<Port> {
    let mut port = Port {
        name: String::new(),
        element: Element::Other,
        shape: Vec::new(),
    };
    for field in Fields(raw) {
        match field? {
            (1, Value::Bytes(name)) => port.name = text(name)?,
            (2, Value::Bytes(kind)) => {
                for field in Fields(kind) {
                    let (1, Value::Bytes(tensor)) = field? else {
                        continue;
                    };
                    for field in Fields(tensor) {
                        match field? {
                            (1, Value::Number(code)) => port.element = Element::from_code(code),
                            (2, Value::Bytes(shape)) => port.shape = dimensions(shape)?,
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(port)
}
fn dimensions(raw: &[u8]) -> Result<Vec<Dimension>> {
    let mut out = Vec::new();
    for field in Fields(raw) {
        let (1, Value::Bytes(dimension)) = field? else {
            continue;
        };
        let mut value = Dimension::Unknown;
        for field in Fields(dimension) {
            match field? {
                (1, Value::Number(n)) => value = Dimension::Fixed(n as i64),
                (2, Value::Bytes(name)) if !name.is_empty() => {
                    value = Dimension::Named(text(name)?);
                }
                _ => {}
            }
        }
        ensure!(out.len() < 16, Unsupported, "tensor with too many axes");
        out.push(value);
    }
    Ok(out)
}
fn text(raw: &[u8]) -> Result<String> {
    Ok(std::str::from_utf8(raw)
        .or_kind(ErrorKind::Corrupt, "name in the model")?
        .to_owned())
}

#[derive(Clone, Copy)]
pub(crate) enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
    /// Four or eight bytes.
    Fixed(&'a [u8]),
}
/// The fields of one protobuf message, in the order they were written.
pub(crate) struct Fields<'a>(pub &'a [u8]);
impl<'a> Fields<'a> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn number(&mut self) -> Result<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self
                .0
                .split_first()
                .or_kind(ErrorKind::Corrupt, "the model ends too early")?;
            self.0 = rest;
            // Only one bit fits in the tenth byte of a 64-bit varint.
            if shift == 63 && byte > 1 {
                break;
            }
            value |= u64::from(byte & 127) << shift;
            if byte < 128 {
                return Ok(value);
            }
        }
        bail!(Corrupt, "number too long in the model")
    }
    fn take(&mut self, count: u64) -> Result<&'a [u8]> {
        let (head, rest) = usize::try_from(count)
            .ok()
            .and_then(|n| self.0.split_at_checked(n))
            .or_kind(ErrorKind::Corrupt, "the model ends too early")?;
        self.0 = rest;
        Ok(head)
    }
    fn step(&mut self) -> Result<(u64, Value<'a>)> {
        let key = self.number()?;
        ensure!(
            (8..=u64::from(u32::MAX)).contains(&key),
            Corrupt,
            "invalid field number in the model"
        );
        let value = match key & 7 {
            0 => Value::Number(self.number()?),
            1 => Value::Fixed(self.take(8)?),
            2 => {
                let length = self.number()?;
                Value::Bytes(self.take(length)?)
            }
            5 => Value::Fixed(self.take(4)?),
            other => bail!(Corrupt, "unknown wire type {other} in the model"),
        };
        Ok((key >> 3, value))
    }
}
impl<'a> Iterator for Fields<'a> {
    type Item = Result<(u64, Value<'a>)>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        let step = self.step();
        if step.is_err() {
            self.0 = &[];
        }
        Some(step)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;

    pub(crate) fn bytes(field: u8, content: &[u8]) -> Vec<u8> {
        let mut out = vec![field << 3 | 2];
        let mut n = content.len();
        while n >= 128 {
            out.push(n as u8 | 128);
            n >>= 7;
        }
        out.push(n as u8);
        out.extend_from_slice(content);
        out
    }
    pub(crate) fn port_of(name: &str, element: u8, shape: &[Result<u8, &str>]) -> Vec<u8> {
        let shape: Vec<u8> = shape
            .iter()
            .flat_map(|d| match d {
                Ok(n) => bytes(1, &[8, *n]),
                Err(name) => bytes(1, &bytes(2, name.as_bytes())),
            })
            .collect();
        let tensor = [vec![8, element], bytes(2, &shape)].concat();
        [bytes(1, name.as_bytes()), bytes(2, &bytes(1, &tensor))].concat()
    }

    #[test]
    fn reads_ports_and_skips_weights() {
        let input = port_of("input", 10, &[Ok(1), Ok(3), Err("height"), Err("width")]);
        let weight = port_of("w", 1, &[Ok(4)]);
        let output = port_of("output", 1, &[Ok(1), Ok(3), Err("h"), Err("w")]);
        let graph = [
            bytes(5, &bytes(8, b"w")),
            bytes(11, &input),
            bytes(11, &weight),
            bytes(12, &output),
        ]
        .concat();
        let model = [vec![8, 8], bytes(7, &graph)].concat();
        let s = signature(&model).unwrap();
        assert_eq!(s.inputs.len(), 1);
        assert_eq!(s.inputs[0].element, Element::F16);
        assert_eq!(s.inputs[0].shape[1], Dimension::Fixed(3));
        assert_eq!(s.inputs[0].shape[2], Dimension::Named("height".into()));
        assert_eq!(s.outputs[0].element, Element::F32);
        assert!(signature(&model[..model.len() - 3]).is_err());
        assert!(signature(b"").is_err());
    }
    #[test]
    fn separate_weights_are_allowed_only_for_installed_components() {
        let port = port_of("x", 1, &[Ok(1), Ok(1), Err("h"), Err("w")]);
        let weight = [
            bytes(8, b"w"),
            bytes(13, &bytes(2, b"model.data")),
            vec![112, 1],
        ]
        .concat();
        let graph = [bytes(5, &weight), bytes(11, &port), bytes(12, &port)].concat();
        let file = bytes(7, &graph);
        assert!(signature(&file).is_ok());
        assert_eq!(
            standalone(&file).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }
    #[test]
    fn rejects_overflowing_lengths_instead_of_truncating_them() {
        let mut raw = vec![0x3a];
        raw.extend([0x80; 9]);
        raw.push(2); // 2^64, not an empty graph.
        assert!(Fields(&raw).next().unwrap().is_err());

        let mut largest = [0xff; 10];
        largest[9] = 1;
        assert_eq!(Fields(&largest).number().unwrap(), u64::MAX);
    }

    proptest! {
        #[test]
        fn never_panics(raw in proptest::collection::vec(any::<u8>(), 0..300)) {
            let _ = signature(&raw);
        }
    }
}
