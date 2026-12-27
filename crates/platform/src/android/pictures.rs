//! Pictures through the decoders of Android: HEIC on every version we run on, AVIF from
//! Android 12.
use super::sys::java;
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
    java::decode(bytes, most)
}
