//! Bounds on everything that comes from outside.

/// One page, compressed or not.
pub const MAX_PAGE_BYTES: u64 = 48 << 20;
/// Entries of any kind in one archive, files in one folder.
pub const MAX_ENTRIES: usize = 100_000;
pub const MAX_PAGES: usize = 30_000;
/// Widest and tallest picture.
pub const MAX_WIDTH: u32 = 24_000;
pub const MAX_HEIGHT: u32 = 48_000;
/// Pixels of the largest picture: strips joined into one file reach this.
pub const MAX_PIXELS: u64 = 160_000_000;
/// Bytes of pictures being decoded at the same moment, all threads together.
pub(crate) const DECODING_BYTES: u64 = 1 << 30;
/// Folders inside folders.
pub(crate) const MAX_DEPTH: usize = 16;
/// Handles kept open for each archive.
pub(crate) const IDLE_HANDLES: usize = 4;
/// Memory an archive's own dictionary may take.
pub(crate) const MAX_DICTIONARY: u64 = 256 << 20;
/// Pages of a solid archive kept because the decoder walked over them.
pub(crate) const SOLID_KEEP: u64 = 96 << 20;
/// Oversized members a solid decoder may pass to reach a page.
pub(crate) const SOLID_SKIP: u64 = 256 << 20;
/// XML documents: one, and all those of one book.
pub(crate) const MAX_XML: u64 = 4 << 20;
pub(crate) const MAX_XML_TOTAL: u64 = 64 << 20;
