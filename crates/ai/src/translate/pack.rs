//! Makes the weights small once, so that they open in seconds and leave the graphics
//! card room for pages: four bits for each number of the large matrices, with a scale
//! and a zero for every 32 of them, half precision for the rest. The result depends on
//! nothing but the published file, so it is the same on every computer.
use super::weights::{Stored, Weights};
use crate::onnx::{Kind, Place};
use half::{bf16, f16};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
};
use sumiya_core::{Context, Ctl, ErrorKind, Result, bail, ensure};

/// Numbers that share a scale.
pub const BLOCK: usize = 32;
const LEVELS: f32 = 15.;

/// A matrix `[out, in]` in four bits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Small {
    pub rows: i64,
    pub columns: i64,
    pub blocks: Place,
    pub scales: Place,
    pub zeros: Place,
}

/// The number an `F8_E4M3` byte stands for.
fn eighth(byte: u8) -> f32 {
    let (exponent, fraction) = (i32::from(byte >> 3 & 15), f32::from(byte & 7));
    let size = if exponent == 0 {
        fraction / 8. * 2f32.powi(-6)
    } else {
        (1. + fraction / 8.) * 2f32.powi(exponent - 7)
    };
    if byte & 128 == 0 { size } else { -size }
}
fn read(file: &mut File, place: &Place) -> Result<Vec<u8>> {
    let mut raw = vec![0; usize::try_from(place.length)?];
    file.seek(SeekFrom::Start(place.offset))?;
    file.read_exact(&mut raw)?;
    Ok(raw)
}
fn numbers(file: &mut File, weights: &Weights, name: &str) -> Result<Vec<f32>> {
    let stored = weights.get(name)?;
    let raw = read(file, &stored.place)?;
    let two = || raw.as_chunks::<2>().0.iter();
    Ok(match stored.kind {
        Kind::Bf16 => two().map(|b| bf16::from_le_bytes(*b).to_f32()).collect(),
        Kind::F16 => two().map(|b| f16::from_le_bytes(*b).to_f32()).collect(),
        Kind::F32 => raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect(),
        Kind::F8e4m3 => {
            let table: Vec<f32> = (0..=255).map(eighth).collect();
            let scale = weights.get(&format!("{name}_scale"))?;
            let scale = read(file, &scale.place)?;
            let scale = scale
                .first_chunk()
                .map(|b| f32::from_le_bytes(*b))
                .or_kind(ErrorKind::Corrupt, "scale")?;
            raw.iter().map(|b| table[usize::from(*b)] * scale).collect()
        }
        other => bail!(Unsupported, "{name} is stored as {other:?}"),
    })
}

/// The four bit numbers of a block with the scale and the zero that lose least.
fn squeeze(block: &[f32]) -> ([u8; BLOCK], f16, u8) {
    let low = block.iter().copied().fold(0f32, f32::min);
    let high = block.iter().copied().fold(0f32, f32::max);
    let mut best = ([0; BLOCK], f16::ONE, 0, f32::MAX);
    if high <= low {
        return ([0; BLOCK], f16::ONE, 0);
    }
    // Cutting the largest numbers a little often serves all the others.
    for step in 0..9 {
        let scale = f16::from_f32((high - low) * (1. - step as f32 * 0.04) / LEVELS);
        let size = scale.to_f32();
        if size <= 0. {
            continue;
        }
        let zero = (-low / (high - low) * LEVELS).round().clamp(0., LEVELS);
        let mut level = [0u8; BLOCK];
        let mut loss = 0.;
        for (l, v) in level.iter_mut().zip(block) {
            let n = (v / size + zero).round().clamp(0., LEVELS);
            let off = (n - zero) * size - v;
            loss += off * off;
            *l = n as u8;
        }
        if loss < best.3 {
            best = (level, scale, zero as u8, loss);
        }
    }
    (best.0, best.1, best.2)
}
/// Blocks, scales and zeros of some rows.
fn squeeze_rows(rows: &[f32], columns: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let per_row = columns / BLOCK;
    let count = rows.len() / columns;
    let mut blocks = Vec::with_capacity(rows.len() / 2);
    let mut scales = Vec::with_capacity(count * per_row * 2);
    let mut zeros = Vec::with_capacity(count * per_row.div_ceil(2));
    for row in rows.chunks_exact(columns) {
        for (i, block) in row.as_chunks::<BLOCK>().0.iter().enumerate() {
            let (level, scale, zero) = squeeze(block);
            blocks.extend(level.as_chunks::<2>().0.iter().map(|[a, b]| a | b << 4));
            scales.extend(scale.to_le_bytes());
            if i % 2 == 0 {
                zeros.push(zero);
            } else if let Some(last) = zeros.last_mut() {
                *last |= zero << 4;
            }
        }
    }
    (blocks, scales, zeros)
}

/// Where every tensor of the packed file is, derived from the published one alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub small: Vec<(String, Small)>,
    pub half: Vec<(String, Stored)>,
    pub size: u64,
}
impl Layout {
    pub fn get(&self, name: &str) -> Option<&Small> {
        self.small.iter().find(|(n, _)| n == name).map(|(_, s)| s)
    }
    pub fn half(&self, name: &str) -> Option<&Stored> {
        self.half.iter().find(|(n, _)| n == name).map(|(_, s)| s)
    }
    pub fn plan(weights: &Weights, file: &str) -> Result<Self> {
        let mut size = 0u64;
        let mut take = |length: u64| {
            let offset = size.next_multiple_of(4096);
            size = offset + length;
            Place {
                file: file.to_owned(),
                offset,
                length,
            }
        };
        let (mut small, mut half) = (Vec::new(), Vec::new());
        for (name, stored) in weights.sorted() {
            if name.ends_with("_scale") {
                continue;
            }
            if name.ends_with("_proj.weight") {
                let [rows, columns] = stored.shape[..] else {
                    bail!(Unsupported, "{name} is not a matrix")
                };
                ensure!(
                    columns % BLOCK as i64 == 0,
                    Unsupported,
                    "{name} has {columns} columns"
                );
                let per_row = columns as u64 / BLOCK as u64;
                small.push((
                    name.to_owned(),
                    Small {
                        rows,
                        columns,
                        blocks: take(rows as u64 * columns as u64 / 2),
                        scales: take(rows as u64 * per_row * 2),
                        zeros: take(rows as u64 * per_row.div_ceil(2)),
                    },
                ));
            } else {
                // Normalisation is worked out in full precision.
                let (kind, width) = if stored.shape.len() == 1 {
                    (Kind::F32, 4)
                } else {
                    (Kind::F16, 2)
                };
                let place = take(stored.shape.iter().product::<i64>() as u64 * width);
                half.push((
                    name.to_owned(),
                    Stored {
                        kind,
                        shape: stored.shape.clone(),
                        place,
                    },
                ));
            }
        }
        Ok(Self { small, half, size })
    }

    /// Write the packed file, which appears complete or not at all.
    pub fn write(&self, weights: &Weights, from: &Path, to: &Path, ctl: &Ctl) -> Result<()> {
        let mut source = File::open(from)?;
        let part = to.with_extension("part");
        let mut out = BufWriter::with_capacity(1 << 20, File::create(&part)?);
        out.get_ref().set_len(self.size)?;
        let mut put = |place: &Place, parts: &[Vec<u8>]| -> Result<()> {
            ensure!(
                parts.iter().map(|p| p.len() as u64).sum::<u64>() == place.length,
                Internal,
                "a packed tensor has the wrong size"
            );
            out.seek(SeekFrom::Start(place.offset))?;
            for part in parts {
                out.write_all(part)?;
            }
            Ok(())
        };
        let threads = std::thread::available_parallelism()
            .map_or(4, usize::from)
            .saturating_sub(2)
            .max(1);
        for (name, small) in &self.small {
            ctl.check()?;
            let all = numbers(&mut source, weights, name)?;
            let columns = small.columns as usize;
            let share = (small.rows as usize).div_ceil(threads) * columns;
            let parts = std::thread::scope(|scope| {
                let work: Vec<_> = all
                    .chunks(share)
                    .map(|rows| scope.spawn(move || squeeze_rows(rows, columns)))
                    .collect();
                work.into_iter()
                    .map(|w| w.join().ok())
                    .collect::<Option<Vec<_>>>()
            })
            .or_kind(ErrorKind::Internal, "packing stopped")?;
            let (mut blocks, mut scales, mut zeros) = (Vec::new(), Vec::new(), Vec::new());
            for (b, s, z) in parts {
                blocks.push(b);
                scales.push(s);
                zeros.push(z);
            }
            put(&small.blocks, &blocks)?;
            put(&small.scales, &scales)?;
            put(&small.zeros, &zeros)?;
        }
        for (name, stored) in &self.half {
            ctl.check()?;
            let all = numbers(&mut source, weights, name)?;
            let raw = if stored.kind == Kind::F32 {
                all.iter().flat_map(|v| v.to_le_bytes()).collect()
            } else {
                all.iter()
                    .flat_map(|v| f16::from_f32(*v).to_le_bytes())
                    .collect()
            };
            put(&stored.place, &[raw])?;
        }
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(part, to)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn small_floats() {
        assert_eq!(eighth(0), 0.);
        assert_eq!(eighth(0x38), 1.);
        assert_eq!(eighth(0xc4), -3.);
        assert_eq!(eighth(0x7e), 448.);
        assert_eq!(eighth(1), 2f32.powi(-9));
    }
    proptest! {
        #[test]
        fn nothing_is_far_off(block in proptest::collection::vec(-2f32..2., BLOCK)) {
            let (level, scale, zero) = squeeze(&block);
            let span = block.iter().copied().fold(0f32, f32::max) - block.iter().copied().fold(0f32, f32::min);
            let mut loss = 0.;
            for (l, v) in level.iter().zip(&block) {
                prop_assert!(*l < 16);
                loss += ((f32::from(*l) - f32::from(zero)) * scale.to_f32() - v).powi(2);
            }
            // Never worse than rounding without any search.
            prop_assert!((loss / BLOCK as f32).sqrt() <= span / LEVELS + 1e-3);
        }
        #[test]
        fn a_row_has_its_blocks(rows in 1..4usize, blocks in 1..5usize) {
            let (b, s, z) = squeeze_rows(&vec![0.5; rows * blocks * BLOCK], blocks * BLOCK);
            prop_assert_eq!((b.len(), s.len(), z.len()), (rows * blocks * 16, rows * blocks * 2, rows * blocks.div_ceil(2)));
        }
    }
}
