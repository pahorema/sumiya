//! What the library is made of.
use crate::{
    ChapterId, CollectionId, Error, MangaId, MarkId, PackageName, RepoId, Rule, SourceId, TagId,
    Timestamp, WorkId,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// An enum stored as a small integer, in SQLite and in saved settings.
macro_rules! coded {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident = $code:literal),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(into = "i64", from = "i64")]
        pub enum $name { $($(#[$vdoc])* $variant),+ }
        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
            pub const fn code(self) -> i64 {
                match self { $(Self::$variant => $code),+ }
            }
            /// Unknown codes, written by a later version, read as the default.
            pub fn from_code(code: i64) -> Self {
                match code { $($code => Self::$variant,)+ _ => Self::default() }
            }
        }
        impl From<$name> for i64 { fn from(v: $name) -> i64 { v.code() } }
        impl From<i64> for $name { fn from(v: i64) -> Self { Self::from_code(v) } }
    };
}
pub(crate) use coded;

coded! {
    /// Where the publication of a work stands, with the codes of the source API.
    Publication {
        #[default] Unknown = 0,
        Ongoing = 1,
        Completed = 2,
        Licensed = 3,
        Finished = 4,
        Cancelled = 5,
        Hiatus = 6,
    }
}
coded! {
    /// Where the reader stands with a title.
    ReadingState {
        #[default] Unset = 0,
        Planned = 1,
        Reading = 2,
        Completed = 3,
        Paused = 4,
        Dropped = 5,
    }
}
coded! {
    ContentKind {
        #[default] Unknown = 0,
        Manga = 1,
        Manhwa = 2,
        Manhua = 3,
        Comic = 4,
        Artbook = 5,
        Novel = 6,
    }
}
coded! {
    MarkKind {
        #[default] Bookmark = 0,
        Favourite = 1,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Manga {
    pub id: MangaId,
    pub package: PackageName,
    pub source: SourceId,
    /// Opaque to us: whatever the source uses to find the title again. For local
    /// titles, an absolute path.
    pub url: String,
    pub title: String,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub description: Option<String>,
    pub genres: Vec<String>,
    pub publication: Publication,
    pub kind: ContentKind,
    pub cover_url: Option<String>,
    pub language: Option<String>,
    pub year: Option<i32>,
    pub publisher: Option<String>,
    pub memo: Option<String>,
    pub favorite: bool,
    pub state: ReadingState,
    /// 1 to 100.
    pub rating: Option<u8>,
    pub pinned: bool,
    pub notes: String,
    pub work: Option<WorkId>,
    pub added: Option<Timestamp>,
    pub refreshed: Option<Timestamp>,
    /// Bumped whenever the picture to show for this title changes.
    pub cover_revision: i64,
}
impl Default for PackageName {
    fn default() -> Self {
        Self::local()
    }
}

/// Counters kept up to date by the database as chapters change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MangaCounts {
    pub total: u32,
    pub unread: u32,
    pub saved: u32,
    pub bookmarks: u32,
    /// The last time any chapter was open.
    pub visited: Option<Timestamp>,
    /// The newest chapter's arrival.
    pub latest: Option<Timestamp>,
}
impl MangaCounts {
    pub fn read(&self) -> u32 {
        self.total.saturating_sub(self.unread)
    }
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.
        } else {
            self.read() as f32 / self.total as f32
        }
    }
}

/// One title as the library shows it: everything a tile, a row or a filter needs, with
/// no JSON to parse and no second query.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MangaSummary {
    pub id: MangaId,
    pub work: Option<WorkId>,
    pub package: PackageName,
    pub source: SourceId,
    pub source_name: String,
    pub title: String,
    pub author: Option<String>,
    pub artist: Option<String>,
    pub genres: Vec<String>,
    pub publication: Publication,
    pub kind: ContentKind,
    pub language: Option<String>,
    pub year: Option<i32>,
    pub favorite: bool,
    pub state: ReadingState,
    pub rating: Option<u8>,
    pub pinned: bool,
    pub counts: MangaCounts,
    pub added: Option<Timestamp>,
    pub cover_revision: i64,
    /// Average colour of the cover, `0xRRGGBB`, once it has been seen.
    pub tint: Option<u32>,
    pub categories: Vec<String>,
    pub tags: Vec<String>,
    /// Set for local titles.
    pub path: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chapter {
    pub id: ChapterId,
    pub manga: MangaId,
    /// Opaque for sources, an absolute path for local chapters.
    pub url: String,
    pub title: String,
    pub number: Option<f64>,
    pub volume: Option<f64>,
    pub scanlator: Option<String>,
    pub language: Option<String>,
    pub uploaded: Option<Timestamp>,
    pub fetched: Option<Timestamp>,
    pub memo: Option<String>,
    /// Order given by the source: zero is the newest.
    pub position: i64,
    pub pages: Option<u32>,
    pub offline: bool,
    /// The last page reached, counted from one. Zero when never opened.
    pub progress: u32,
    /// How far into that page, from 0 to 1.
    pub offset: f32,
    pub visited: Option<Timestamp>,
    pub finished: bool,
    pub bookmark: bool,
    pub bytes: u64,
}

/// A title opened on its own page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MangaDetails {
    pub manga: Manga,
    pub counts: MangaCounts,
    pub source_name: String,
    pub aliases: Vec<Alias>,
    pub categories: Vec<String>,
    pub tags: Vec<String>,
    pub collections: Vec<CollectionId>,
    pub chapters: Vec<Chapter>,
    /// Other sources of the same work, already in the database.
    pub editions: Vec<MangaSummary>,
    /// Seconds spent reading it.
    pub seconds: u64,
    pub tint: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alias {
    pub title: String,
    /// BCP 47, when known.
    pub language: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    pub name: String,
    pub position: i64,
    pub count: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    pub id: TagId,
    pub name: String,
    pub color: Option<u32>,
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Collection {
    pub id: CollectionId,
    pub name: String,
    pub description: String,
    /// A smart collection fills itself with whatever matches.
    pub rule: Option<Rule>,
    pub position: i64,
    pub count: u32,
}

/// A bookmarked page, or a page kept among the favourites.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageMark {
    pub id: MarkId,
    pub chapter: ChapterId,
    pub manga: MangaId,
    pub manga_title: String,
    pub chapter_title: String,
    /// Counted from zero.
    pub page: u32,
    pub kind: MarkKind,
    pub note: String,
    pub created: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub manga: MangaId,
    pub chapter: ChapterId,
    pub title: String,
    pub chapter_title: String,
    pub progress: u32,
    pub pages: Option<u32>,
    pub finished: bool,
    pub offline: bool,
    pub visited: Timestamp,
    pub cover_revision: i64,
    pub path: Option<PathBuf>,
}

/// A chapter that appeared during a library update.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub manga: MangaId,
    pub chapter: ChapterId,
    pub title: String,
    pub chapter_title: String,
    pub detected: Timestamp,
    pub uploaded: Option<Timestamp>,
    pub finished: bool,
    pub offline: bool,
    pub cover_revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    pub id: RepoId,
    pub name: String,
    pub url: String,
    /// SHA-256 of the publisher's certificate.
    pub fingerprint: String,
    pub refreshed: Option<Timestamp>,
    pub extensions: u32,
    pub updates: u32,
}

/// How a chapter ends up in the queue and what becomes of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadState {
    #[default]
    Queued,
    Active,
    Paused,
    Failed,
    Done,
}
impl DownloadState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Failed => "failed",
            Self::Done => "done",
        }
    }
}
impl std::str::FromStr for DownloadState {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Error> {
        Ok(match s {
            "queued" => Self::Queued,
            "active" => Self::Active,
            "paused" => Self::Paused,
            "failed" => Self::Failed,
            "done" => Self::Done,
            other => crate::bail!(Corrupt, "download state {other}"),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Download {
    pub chapter: ChapterId,
    pub manga: MangaId,
    pub source: SourceId,
    pub title: String,
    pub chapter_title: String,
    pub state: DownloadState,
    pub priority: i64,
    pub attempts: u32,
    /// Not before this moment: a retry waiting its turn, or a scheduled job.
    pub ready: Option<Timestamp>,
    pub completed: u32,
    pub pages: Option<u32>,
    pub bytes: u64,
    pub upscale: bool,
    pub error: Option<String>,
    pub progress: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codes_survive_storage() {
        for s in ReadingState::ALL {
            assert_eq!(ReadingState::from_code(s.code()), *s);
        }
        assert_eq!(Publication::from_code(99), Publication::Unknown);
        assert_eq!(serde_json::to_string(&ReadingState::Paused).unwrap(), "4");
        assert_eq!(
            serde_json::from_str::<ReadingState>("4").unwrap(),
            ReadingState::Paused
        );
    }
}
