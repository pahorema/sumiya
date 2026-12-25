//! Where each tensor is inside a `.safetensors` file. Only the header is read.
use crate::onnx::{Kind, Place};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs::File, io::Read, path::Path};
use sumiya_core::{Context, ErrorKind, Result, ensure};

/// A header lists names and shapes; ours are around a hundred kilobytes.
const LIMIT: u64 = 16 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    pub kind: Kind,
    pub shape: Vec<i64>,
    pub place: Place,
}
pub struct Weights(HashMap<String, Stored>);

#[derive(Deserialize)]
struct Entry {
    dtype: String,
    shape: Vec<i64>,
    data_offsets: (u64, u64),
}

impl Weights {
    pub fn open(file: &Path) -> Result<Self> {
        let total = file.metadata()?.len();
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .or_kind(ErrorKind::Invalid, "weights without a name")?;
        let mut reader = File::open(file)?;
        let mut size = [0; 8];
        reader.read_exact(&mut size)?;
        let size = u64::from_le_bytes(size);
        ensure!(
            size <= LIMIT.min(total.saturating_sub(8)),
            Corrupt,
            "{name}: header of {size} bytes"
        );
        let mut header = vec![0; size as usize];
        reader.read_exact(&mut header)?;
        Self::parse(&header, name, total)
    }
    fn parse(header: &[u8], name: &str, total: u64) -> Result<Self> {
        let raw: HashMap<String, serde_json::Value> = serde_json::from_slice(header)?;
        let start = 8 + header.len() as u64;
        let mut all = HashMap::with_capacity(raw.len());
        for (key, value) in raw {
            if key == "__metadata__" {
                continue;
            }
            let entry: Entry = serde_json::from_value(value)?;
            let (kind, width) = match entry.dtype.as_str() {
                "F32" => (Kind::F32, 4),
                "F16" => (Kind::F16, 2),
                "BF16" => (Kind::Bf16, 2),
                "F8_E4M3" => (Kind::F8e4m3, 1),
                other => sumiya_core::bail!(Unsupported, "{key} has the type {other}"),
            };
            let (from, to) = entry.data_offsets;
            let count = entry
                .shape
                .iter()
                .try_fold(width, |n: i64, d| (*d > 0).then(|| n.checked_mul(*d))?);
            ensure!(
                from <= to
                    && to <= total.saturating_sub(start)
                    && count == Some((to - from) as i64),
                Corrupt,
                "{key} does not fit its place"
            );
            all.insert(
                key,
                Stored {
                    kind,
                    shape: entry.shape,
                    place: Place {
                        file: name.to_owned(),
                        offset: start + from,
                        length: to - from,
                    },
                },
            );
        }
        Ok(Self(all))
    }
    pub fn get(&self, name: &str) -> Result<&Stored> {
        self.0
            .get(name)
            .or_kind(ErrorKind::Corrupt, format!("the weights have no {name}"))
    }
    /// Every tensor, by name.
    pub fn sorted(&self) -> Vec<(&str, &Stored)> {
        let mut all: Vec<(&str, &Stored)> = self.0.iter().map(|(n, s)| (n.as_str(), s)).collect();
        all.sort_by_key(|(name, _)| *name);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn places_and_damage() {
        let header = br#"{"__metadata__":{"format":"pt"},"a.weight":{"dtype":"BF16","shape":[2,3],"data_offsets":[0,12]}}"#;
        let total = 8 + header.len() as u64 + 12;
        let weights = Weights::parse(header, "w.safetensors", total).unwrap();
        let a = weights.get("a.weight").unwrap();
        assert_eq!(
            (a.kind, a.place.offset, a.place.length),
            (Kind::Bf16, 8 + header.len() as u64, 12)
        );
        assert!(weights.get("b").is_err());
        assert!(Weights::parse(header, "w", total - 1).is_err());
        let wrapped = br#"{"x":{"dtype":"BF16","shape":[1],"data_offsets":[18446744073709551613,18446744073709551615]}}"#;
        assert!(Weights::parse(wrapped, "w", total).is_err());
        assert!(
            Weights::parse(
                b"{\"a\":{\"dtype\":\"F32\",\"shape\":[9],\"data_offsets\":[0,12]}}",
                "w",
                999
            )
            .is_err()
        );
        assert!(
            Weights::parse(
                b"{\"a\":{\"dtype\":\"I8\",\"shape\":[1],\"data_offsets\":[0,1]}}",
                "w",
                999
            )
            .is_err()
        );
    }
}
