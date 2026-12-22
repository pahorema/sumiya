//! What a reading tracker knows about a title, in one vocabulary for every service.
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};
use sumiya_core::{Day, Error, MangaId, ReadingState, Timestamp, bail};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    AniList,
    MyAnimeList,
}
impl Service {
    pub const ALL: [Self; 2] = [Self::AniList, Self::MyAnimeList];
    /// The name in the database and in the settings.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AniList => "anilist",
            Self::MyAnimeList => "myanimelist",
        }
    }
    /// Titles imported without a source belong to a source of their own. Extensions
    /// only use positive identifiers.
    pub(crate) const fn placeholder(self) -> i64 {
        match self {
            Self::AniList => -1,
            Self::MyAnimeList => -2,
        }
    }
}
impl fmt::Display for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for Service {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Error> {
        Ok(match s {
            "anilist" => Self::AniList,
            "myanimelist" => Self::MyAnimeList,
            other => bail!(Invalid, "tracking service {other}"),
        })
    }
}

/// How a reader counts scores on a service. Sumiya itself keeps 1 to 100.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScoreScale {
    #[default]
    Hundred,
    /// 0.1 to 10.
    TenDecimal,
    Ten,
    Stars,
    /// Sad, neutral, happy.
    Smileys,
}
impl ScoreScale {
    const ALL: [Self; 5] = [
        Self::Hundred,
        Self::TenDecimal,
        Self::Ten,
        Self::Stars,
        Self::Smileys,
    ];
    pub(crate) fn code(self) -> i64 {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0) as i64
    }
    pub(crate) fn from_code(code: i64) -> Self {
        usize::try_from(code)
            .ok()
            .and_then(|n| Self::ALL.get(n).copied())
            .unwrap_or_default()
    }
    /// The number shown on this scale for a score from 1 to 100.
    pub fn show(self, score: u8) -> f32 {
        let s = f32::from(score.clamp(1, 100));
        match self {
            Self::Hundred => s,
            Self::TenDecimal => s / 10.,
            Self::Ten => (s / 10.).round().max(1.),
            Self::Stars => ((s + 10.) / 20.).floor().clamp(1., 5.),
            Self::Smileys if s <= 35. => 1.,
            Self::Smileys if s <= 60. => 2.,
            Self::Smileys => 3.,
        }
    }
    /// The score from 1 to 100 a number on this scale stands for.
    pub fn read(self, shown: f32) -> Option<u8> {
        if !shown.is_finite() || shown <= 0. {
            return None;
        }
        let s = match self {
            Self::Hundred => shown,
            Self::TenDecimal | Self::Ten => shown * 10.,
            Self::Stars => shown * 20. - 10.,
            Self::Smileys if shown < 1.5 => 35.,
            Self::Smileys if shown < 2.5 => 60.,
            Self::Smileys => 85.,
        };
        Some(s.round().clamp(1., 100.) as u8)
    }
    /// Whether two scores look the same to someone using this scale. Sending a 73 and
    /// getting back a 70 is not a change made by anyone.
    pub fn same(self, a: Option<u8>, b: Option<u8>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => (self.show(a) - self.show(b)).abs() < 0.05,
            (a, b) => a == b,
        }
    }
}

/// The reader's own entry on a service.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Identifier of the entry itself, where the service has one.
    pub id: Option<String>,
    pub state: ReadingState,
    pub progress: u32,
    pub volumes: u32,
    /// 1 to 100.
    pub score: Option<u8>,
    pub started: Option<Day>,
    pub finished: Option<Day>,
    pub private: bool,
    /// Being read again after it was completed.
    pub rereading: bool,
    pub updated: Option<Timestamp>,
}

/// Fields to change in an [`Entry`]; everything else stays as it is on the service.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<ReadingState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volumes: Option<u32>,
    /// Zero takes the score away.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started: Option<Day>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished: Option<Day>,
}
impl Change {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
    #[cfg(test)]
    pub(crate) fn apply(&self, entry: &mut Entry) {
        if let Some(state) = self.state {
            entry.state = state;
        }
        entry.progress = self.progress.unwrap_or(entry.progress);
        entry.volumes = self.volumes.unwrap_or(entry.volumes);
        if let Some(score) = self.score {
            entry.score = (score > 0).then_some(score);
        }
        entry.started = self.started.or(entry.started);
        entry.finished = self.finished.or(entry.finished);
    }
}

/// A title as a service describes it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteTitle {
    pub id: String,
    pub title: String,
    /// Other names, in any language.
    pub titles: Vec<String>,
    pub url: String,
    pub cover: Option<String>,
    pub description: Option<String>,
    pub chapters: Option<u32>,
    pub volumes: Option<u32>,
    pub year: Option<i32>,
    pub publication: sumiya_core::Publication,
    pub authors: Vec<String>,
    /// A novel, which shares its title with the manga made from it.
    pub novel: bool,
    /// The same title on MyAnimeList, when AniList knows it.
    pub myanimelist: Option<String>,
}

/// A title together with the reader's entry for it, if there is one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tracked {
    pub title: RemoteTitle,
    pub entry: Option<Entry>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Suggestion {
    pub title: RemoteTitle,
    /// 0 to 1.
    pub confidence: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Account {
    pub service: Service,
    pub user: String,
    pub name: String,
    pub scale: ScoreScale,
    pub synced: Option<Timestamp>,
    /// The service refuses the saved login.
    pub expired: bool,
    /// Changes waiting to be sent.
    pub waiting: u32,
}

/// A title of the library tied to one on a service.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Link {
    pub manga: MangaId,
    pub service: Service,
    pub remote: String,
    pub title: String,
    pub url: String,
    /// Chapters in all, when the service knows.
    pub total: Option<u32>,
    /// The entry as it was after the last exchange.
    pub entry: Entry,
    pub synced: Option<Timestamp>,
    /// Changes not sent yet, and why the last attempt failed.
    pub waiting: Option<Change>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConflictField {
    State,
    Score,
}
/// Changed on both sides since the last exchange. Values are [`ReadingState`] codes or
/// scores from 0 (none) to 100.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    #[serde(skip)]
    pub link: Option<(MangaId, Service)>,
    #[serde(skip)]
    pub title: String,
    pub field: ConflictField,
    pub here: i64,
    pub there: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    Here,
    There,
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn scales() {
        use ScoreScale as S;
        assert_eq!(S::Stars.show(70), 4.);
        assert_eq!(S::Stars.read(4.), Some(70));
        assert_eq!((S::Smileys.read(1.), S::Smileys.show(35)), (Some(35), 1.));
        assert_eq!((S::Smileys.read(3.), S::Smileys.show(85)), (Some(85), 3.));
        assert_eq!(S::Ten.read(8.), Some(80));
        assert_eq!(S::TenDecimal.show(73), 7.3);
        assert_eq!(S::Hundred.read(0.), None);
        assert!(S::Ten.same(Some(73), Some(70)) && !S::Hundred.same(Some(73), Some(70)));
        assert!(!S::Ten.same(Some(5), None));
    }
    #[test]
    fn a_change_touches_only_its_fields() {
        let change = Change {
            state: Some(ReadingState::Completed),
            progress: Some(6),
            ..Change::default()
        };
        let mut e = Entry {
            score: Some(80),
            progress: 2,
            ..Entry::default()
        };
        change.apply(&mut e);
        assert_eq!(
            (e.progress, e.score, e.state),
            (6, Some(80), ReadingState::Completed)
        );
        assert_eq!(
            serde_json::to_string(&change).unwrap(),
            r#"{"state":3,"progress":6}"#
        );
    }
    proptest! {
        #[test]
        fn a_round_trip_never_looks_like_a_change(score in 1..=100u8, scale in 0..5i64) {
            let scale = ScoreScale::from_code(scale);
            let back = scale.read(scale.show(score));
            prop_assert!(scale.same(Some(score), back), "{scale:?} {score} {back:?}");
            prop_assert_eq!(ScoreScale::from_code(scale.code()), scale);
        }
        #[test]
        fn better_never_looks_worse(a in 1..=100u8, b in 1..=100u8, scale in 0..5i64) {
            let scale = ScoreScale::from_code(scale);
            if a <= b {
                prop_assert!(scale.show(a) <= scale.show(b));
            }
        }
    }
}
