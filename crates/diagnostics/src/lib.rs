//! What the application knows about itself: logs on disk and live measurements.
#![forbid(unsafe_code)]

pub mod logs;
pub mod metrics;

pub use logs::{LogConfig, LogGuard};
pub use metrics::{Counter, Gauge, Metric, Summary, Timer};
