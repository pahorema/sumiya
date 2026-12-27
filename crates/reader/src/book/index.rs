use crate::{info::ComicInfo, source::Stamp};
use serde::{Deserialize, Serialize};

/// Raised whenever the meaning of a saved [`BookIndex`] changes: older ones are made
/// again.
pub const INDEX_VERSION: i64 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BookFormat {
    #[default]
    Folder,
    Image,
    Zip,
    Epub,
    Tar,
    Rar,
    SevenZip,
}
impl BookFormat {
    pub fn name(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Image => "image",
            Self::Zip => "ZIP",
            Self::Epub => "EPUB",
            Self::Tar => "TAR",
            Self::Rar => "RAR",
            Self::SevenZip => "7z",
        }
    }
}

/// Where the bytes of a page are, so that reading one never searches for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// A file of the folder, or the book itself.
    File,
    /// Stored as it is at this offset.
    Plain(u64),
    /// The local header of a ZIP entry is at this offset.
    ZipStored(u64),
    ZipDeflated {
        at: u64,
        packed: u64,
    },
    /// The number of the entry in the archive.
    Entry(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "PageRow", into = "PageRow")]
pub struct PageEntry {
    /// The path inside the book, with `/` between folders. Used for showing and sorting,
    /// and in a folder to open the page. Nothing is written under this name.
    pub name: String,
    /// Bytes, as declared.
    pub size: u64,
    /// As shown, once turned the way the file asks. Filled in as pages are looked at.
    pub dims: Option<(u32, u32)>,
    pub(crate) place: Place,
}
/// Saved as a short list, because there can be thousands.
type PageRow = (String, u64, u32, u32, u8, u64, u64);
impl From<PageEntry> for PageRow {
    fn from(p: PageEntry) -> Self {
        let (kind, at, packed) = match p.place {
            Place::File => (0, 0, 0),
            Place::Plain(at) => (1, at, 0),
            Place::ZipStored(at) => (2, at, 0),
            Place::ZipDeflated { at, packed } => (3, at, packed),
            Place::Entry(n) => (4, u64::from(n), 0),
        };
        let (w, h) = p.dims.unwrap_or_default();
        (p.name, p.size, w, h, kind, at, packed)
    }
}
impl From<PageRow> for PageEntry {
    fn from((name, size, w, h, kind, at, packed): PageRow) -> Self {
        Self {
            name,
            size,
            dims: (w > 0 && h > 0).then_some((w, h)),
            place: match kind {
                1 => Place::Plain(at),
                2 => Place::ZipStored(at),
                3 => Place::ZipDeflated { at, packed },
                4 => Place::Entry(u32::try_from(at).unwrap_or(u32::MAX)),
                _ => Place::File,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TocEntry {
    pub title: String,
    pub page: u32,
}

/// Everything worth knowing about a book without opening it again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BookIndex {
    pub format: BookFormat,
    pub stamp: Stamp,
    /// In reading order.
    pub pages: Vec<PageEntry>,
    /// From ComicInfo.xml, or from the metadata of an EPUB.
    pub info: Option<ComicInfo>,
    /// The page to show as the cover, when it is not simply the first.
    pub cover: Option<u32>,
    pub toc: Vec<TocEntry>,
    /// Pages are compressed together: far jumps cost time, reading on does not.
    pub solid: bool,
    /// Other files of a RAR set, beside the first one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<(String, Stamp)>,
}
impl BookIndex {
    pub(crate) fn volumes_current(&self, first: &std::path::Path) -> bool {
        self.volumes.iter().all(|(name, stamp)| {
            *stamp != Stamp::default()
                && std::path::Path::new(name)
                    .file_name()
                    .is_some_and(|n| n == name.as_str())
                && sumiya_files::meta(&first.with_file_name(name))
                    .is_ok_and(|meta| Stamp::of(&meta) == *stamp)
        })
    }

    pub fn cover_page(&self) -> u32 {
        self.cover
            .filter(|c| (*c as usize) < self.pages.len())
            .unwrap_or(0)
    }
}
