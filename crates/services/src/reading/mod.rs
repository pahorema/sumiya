//! What happens between a page on disk and a page on screen, without a window.
mod engine;
mod pages;
mod panels;
mod plan;
mod text;

pub use engine::{
    BAND, Band, Craft, Drawing, Engine, Enhance, Enhanced, Fitted, Layers, Model, PageBytes, View,
    Want,
};
pub(crate) use pages::{jpeg, png, write_picture};
pub use panels::{Area, FindPanels, gutters, reading_order};
pub use plan::{Movement, Neighbour, Pace, Situation, plan};
pub use text::{Lettered, PageWords, ReadText, TextRegion};
