//! What services announce while they work. Screens listen and refresh only what changed.
use crate::{ChapterId, DownloadState, MangaId, SourceId};

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// These titles changed: their row, their counters or their cover.
    Manga(Vec<MangaId>),
    /// Titles were added to or removed from the library, or many changed at once.
    Library,
    /// Changes to chapters, including reading state, hidden groups and page marks.
    /// An empty list means the whole title.
    Chapters(MangaId, Vec<ChapterId>),
    Categories,
    Collections,
    /// Rows entered, left or moved in the queue.
    Queue,
    Download(DownloadProgress),
    /// Repositories, extensions or sources changed.
    Extensions,
    SourceHealth(SourceId),
    /// The preferences of a source were saved: what it lists may be different now.
    SourcePreferences(SourceId),
    Component {
        id: String,
        phase: ComponentPhase,
    },
    /// A library update moved forward: titles done, titles in all, new chapters.
    LibraryUpdate {
        done: u32,
        total: u32,
        found: u32,
    },
    /// Folder scan: archives seen, archives in all.
    Scan {
        done: u32,
        total: u32,
    },
    Tracking(MangaId),
    Sync {
        running: bool,
    },
    /// Long work started by the reader moved forward, began or ended.
    Task,
    Settings,
    /// Available RAM changed the automatic page budget.
    Memory,
    /// The counters of the sidebar or the link to Discord changed.
    Status,
    Notice(Notice),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DownloadProgress {
    pub chapter: ChapterId,
    pub manga: MangaId,
    pub state: DownloadState,
    pub completed: u32,
    pub pages: Option<u32>,
    pub bytes: u64,
    /// Averaged over the last few seconds.
    pub bytes_per_second: u64,
    pub seconds_left: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ComponentPhase {
    Downloading { bytes: u64, total: u64 },
    Verifying,
    Installing,
    Ready,
    Removed,
    Failed(crate::Error),
}
// Errors are compared by what the reader sees of them.
impl PartialEq for crate::Error {
    fn eq(&self, other: &Self) -> bool {
        self.kind() == other.kind() && self.to_string() == other.to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Success,
    Warning,
    Error,
}
/// A message for the reader, as a localisation key and its values.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub level: NoticeLevel,
    pub key: &'static str,
    pub args: Vec<(&'static str, String)>,
}
impl Notice {
    pub fn new(level: NoticeLevel, key: &'static str) -> Self {
        Self {
            level,
            key,
            args: Vec::new(),
        }
    }
    #[must_use]
    pub fn arg(mut self, name: &'static str, value: impl ToString) -> Self {
        self.args.push((name, value.to_string()));
        self
    }
    pub fn from_error(e: &crate::Error) -> Self {
        Self {
            level: NoticeLevel::Error,
            key: e.message_key(),
            args: e.args().to_vec(),
        }
    }
}
