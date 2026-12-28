//! Neural networks on the graphics card, and only there: ONNX Runtime sessions, the
//! networks that enlarge pages, tiles, measurements of the card.
//!
//! [`Engine`] owns the card: it opens sessions, decides who runs next and frees memory.
//! [`Upscaler`] enlarges pages on top of it; [`Network`] runs anything else.
#![deny(unsafe_code)]

mod analysis;
mod calibrate;
mod custom;
mod engine;
mod gate;
mod gpu;
#[cfg(test)]
mod gpu_tests;
mod models;
mod network;
mod onnx;
mod plan;
mod precision;
mod profiles;
mod sessions;
mod store;
mod tiles;
mod upscale;

pub use analysis::{Analysis, analyse};
pub use calibrate::{BenchReport, CalibrationStep};
pub use custom::{CustomModel, CustomModels};
pub use engine::{DirectMl, OrtRuntime};
pub use gpu::{Vendor, driver_number};
pub use models::{Arch, Model, ModelChoice, Overrides, Use, bucket, official_models, select};
pub use network::{Network, NetworkOptions, Tensor, TensorData};
pub use onnx::{Dimension, Element, Port};
pub use profiles::GpuProfile;
pub use sessions::{Engine, EngineStats, ResidentInfo};
pub use tiles::Area;
pub use upscale::{OutputLimit, TileUpdate, Timing, Updates, UpscaleRequest, Upscaled, Upscaler};

/// The graphics card in use.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct GpuInfo {
    pub name: String,
    pub vendor: Vendor,
    pub vram_total: u64,
    /// What this process may still take, considering every other program.
    pub vram_free: u64,
    /// The card can read and calculate with half-precision weights.
    pub halves: bool,
    pub driver: String,
    /// Libraries made for CUDA can work with it: a card of NVIDIA with NVIDIA's driver.
    pub cuda: bool,
    /// CUDA compute capability, on NVIDIA cards.
    pub compute: Option<(u32, u32)>,
}
