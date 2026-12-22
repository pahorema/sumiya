//! From decoded pictures to what the eye sees.
//!
//! A page at rest is drawn one texel per pixel of the screen: it was resampled for
//! exactly that size, in linear light, on a worker thread. While the reader zooms, the
//! full picture is drawn through its mip levels until the exact one is ready. Colour
//! adjustments are a shader, so moving a slider costs one frame and no decoding.
#![forbid(unsafe_code)]

mod adjust;
mod resample;
mod texture;

pub use adjust::{adjusted, adjustment, prewarm};
pub use resample::{Kernel, resample, resample_rows, thumbnail};
pub use texture::{PageTexture, TextureStats, Textures};
