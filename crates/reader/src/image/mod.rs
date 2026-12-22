//! Pictures: telling what they are, decoding them, making them small, trimming them.
mod color;
mod decode;
mod format;
mod margins;
mod probe;
mod scale;
mod system;

pub use decode::{DecodeOptions, decode, decode_scaled};
pub(crate) use format::extension;
pub use format::{ImageFormat, is_page_name};
pub use margins::{Margins, Rows, margins, rows, trimmed};
pub use probe::{ImageHead, probe};
pub use scale::{shrink, thumbnail_size};
pub use system::system_codecs;

use std::sync::Arc;

/// Room for a picture, already in the shared form it will keep: filling it in place
/// saves copying the whole picture once more.
pub(crate) fn canvas(width: u32, height: u32) -> Arc<[u8]> {
    std::iter::repeat_n(0, width as usize * height as usize * 4).collect()
}
