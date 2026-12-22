//! Distinct identifier types, so a chapter can never be passed where a title is meant.
use serde::{Deserialize, Serialize};
use std::{fmt, num::ParseIntError, str::FromStr};

macro_rules! id {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub i64);
        impl $name {
            pub const fn get(self) -> i64 {
                self.0
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
        impl From<i64> for $name {
            fn from(value: i64) -> Self {
                Self(value)
            }
        }
        impl FromStr for $name {
            type Err = ParseIntError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                s.parse().map(Self)
            }
        }
    )+};
}

id! {
    /// One title of one source. The same work read from two sources has two of these.
    MangaId,
    ChapterId,
    /// The identifier an extension gives to one of its sources, stable across installs.
    SourceId,
    RepoId,
    /// Groups the editions of the same work across sources.
    WorkId,
    CollectionId,
    TagId,
    /// A bookmarked or favourite page.
    MarkId,
    SessionId,
    RootId,
}

impl SourceId {
    /// Titles that live on the reader's own disks.
    pub const LOCAL: Self = Self(0);
    pub const fn is_local(self) -> bool {
        self.0 == 0
    }
}

/// The Android package name of an extension.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PackageName(pub String);

impl PackageName {
    pub const LOCAL: &'static str = "local";
    pub fn local() -> Self {
        Self(Self::LOCAL.to_owned())
    }
    /// Titles restored from a backup wait here until their source is installed.
    pub fn unbound(source: SourceId) -> Self {
        Self(format!("unbound/{source}"))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn is_local(&self) -> bool {
        self.0 == Self::LOCAL
    }
    pub fn is_bound(&self) -> bool {
        !self.0.starts_with("unbound/")
    }
}
impl fmt::Display for PackageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl From<&str> for PackageName {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}
impl From<String> for PackageName {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// One page of one chapter. Pages count from zero everywhere in the code; only labels
/// and saved positions count from one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PageId {
    pub chapter: ChapterId,
    pub index: u32,
}
impl PageId {
    pub const fn new(chapter: ChapterId, index: u32) -> Self {
        Self { chapter, index }
    }
}
