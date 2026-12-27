//! Pictures through the decoders of Android: HEIC on every version we run on, AVIF from
//! Android 12.
use super::sys::java::{self, Arg};
use std::io;

/// Pixels as red, green, blue, alpha, one row after the other.
pub struct Still {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}
/// Decode, turned as the file says and in sRGB. A picture of more than `most` pixels is
/// refused before it takes any memory.
pub fn decode(bytes: &[u8], most: u64) -> io::Result<Still> {
    let most = i64::try_from(most).unwrap_or(i64::MAX);
    let mut answer = java::bytes("decode", &[Arg::Bytes(bytes), Arg::Number(most)])?;
    let size = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(answer.get(at..at + 4)?.try_into().ok()?))
    };
    let (width, height) = size(0)
        .zip(size(4))
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
    if (answer.len() - 8) as u64 != u64::from(width) * u64::from(height) * 4 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    answer.drain(..8);
    Ok(Still {
        width,
        height,
        pixels: answer,
    })
}
