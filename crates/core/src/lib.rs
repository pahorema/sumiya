//! Domain types, contracts and pure logic shared by every Sumiya crate.
//!
//! Nothing here touches the disk, the network, the GPU or the window: other crates
//! depend on this one, never the other way round.
#![forbid(unsafe_code)]

mod error;
mod event;
mod hash;
mod ids;
mod model;
mod paths;
mod picture;
mod query;
mod reading;
mod secret;
mod settings;
mod source;
pub mod text;
mod time;
mod upscaling;

pub use error::{Context, Error, ErrorKind, Result};
pub use event::{ComponentPhase, DownloadProgress, Event, Notice, NoticeLevel, UpscaleProgress};
pub use hash::{ContentHash, digest, hex};
pub use ids::*;
pub use model::*;
pub use paths::Paths;
pub use picture::Picture;
pub use query::*;
pub use reading::*;
pub use secret::SecretStore;
pub use settings::*;
pub use source::*;
pub use time::{Day, Timestamp};
pub use tokio_util::sync::CancellationToken;
pub use upscaling::*;
