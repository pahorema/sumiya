//! Covers of comic archives in the file manager.
//!
//! Windows loads this library in a process of its own, hands over the file as a stream
//! and asks for a picture. The library never learns the path, writes nothing, and gives up
//! after a few seconds: Explorer then shows the usual icon.
//!
//! On Linux file managers start a program for each cover. The application is that program
//! and calls [`thumbnail`].
#![deny(unsafe_code)]

#[cfg(windows)]
mod com;
mod cover;
#[cfg(not(windows))]
mod file;

#[cfg(windows)]
pub use com::{ComicThumbnail, DllCanUnloadNow, DllGetClassObject};
pub use cover::{Feed, cover};
#[cfg(not(windows))]
pub use file::thumbnail;
