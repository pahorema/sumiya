//! Title matching across sources and public metadata services.
//!
//! [`score`] says whether two titles are the same work and why, [`Grouper`] puts the
//! results of many sources together while they arrive, [`GlobalSearch`] asks those
//! sources, [`AniList`] reads the public catalogue, and [`Enricher`] offers what it says
//! to the reader, who decides field by field.
#![forbid(unsafe_code)]

mod anilist;
mod enrich;
mod matching;
mod names;
mod search;

pub use anilist::{
    AniList, Asked, Brief, Discover, Entry, EntryPage, Format, Person, Relation, RelationKind,
    Titles, TopicTag,
};
pub use enrich::{Enricher, FieldProposal, Proposal, group_library};
pub use matching::{
    Found, Grouper, Match, Reason, SAME_WORK, Subject, WorkCandidate, group, score,
};
pub use names::{Edition, aliases_in};
pub use search::{GlobalSearch, GlobalUpdate, SearchOptions, SourceState, SourceStatus};
