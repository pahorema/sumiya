//! Archives, folders, image decoding, page layout, folder scanning.
//!
//! Everything here is synchronous and says how to stop: callers choose the thread.
#![forbid(unsafe_code)]

mod book;
mod cbz;
mod image;
mod info;
pub mod layout;
mod limits;
mod naming;
mod scan;
mod shelf;
mod source;
mod watch;

pub use book::{
    Book, BookFormat, BookIndex, Classified, INDEX_VERSION, PageEntry, TocEntry, classify,
    is_archive_name,
};
pub use bytes::Bytes;
pub use cbz::{WrittenBook, write_cbz};
pub use image::{
    DecodeOptions, ImageFormat, ImageHead, Margins, Rows, decode, decode_scaled, is_page_name,
    margins, probe, rows, shrink, system_codecs, thumbnail_size, trimmed,
};
pub use info::{ComicInfo, MangaFlag, PageInfo};
pub use limits::{MAX_ENTRIES, MAX_HEIGHT, MAX_PAGE_BYTES, MAX_PAGES, MAX_PIXELS, MAX_WIDTH};
pub use naming::{NameGuess, guess, order_key};
pub use scan::{
    KnownFile, KnownFiles, ScanReport, ScannedBook, ScannedSeries, fingerprint, scan, series_info,
};
pub use shelf::{KEEP_INDEXES, Shelf};
pub use source::{ReadAt, Stamp};
pub use watch::{FolderChange, FolderWatch, watch};
