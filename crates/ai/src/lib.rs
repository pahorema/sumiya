//! Text recognition, translation, panels and dictionary. Every network runs on the
//! graphics card of this computer or not at all, and nothing a page contains leaves it.
//!
//! [`Ai`] is the way in. It reads pages, translates them, lays the translation out where
//! the text was, finds panels and looks up words, and keeps the results in the profile.
#![forbid(unsafe_code)]

mod balloons;
mod clean;
pub mod dictionary;
mod fonts;
mod geometry;
mod language;
mod letters;
mod lines;
mod onnx;
mod panels;
mod raster;
mod read;
mod regions;
mod service;
mod store;
mod translate;
mod typeset;
mod vision;

pub use clean::Patch;
pub use geometry::Rect;
pub use language::Language;
pub use panels::Layout;
pub use read::{PageText, Region, TextLine};
pub use service::{Ai, Current, Locate, Part, Sheet, components, located};
pub use store::{TEXT_EDITED, TRANSLATION_EDITED};
pub use typeset::{LetterLine, Lettering};
