//! Covers of comic archives in File Explorer.
//!
//! Windows loads this library in a process of its own, hands over the file as a stream
//! and asks for a picture. The library never learns the path, writes nothing, and gives up
//! after a few seconds: Explorer then shows the usual icon.
#![deny(unsafe_code)]

mod com;
mod cover;

pub use com::{ComicThumbnail, DllCanUnloadNow, DllGetClassObject};
pub use cover::{Feed, cover};
