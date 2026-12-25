//! One thing the reader owns, in a form that means the same on every computer: no row
//! numbers, no paths. Backups and synchronisation both speak this language.
//!
//! A record is a set of fields. Each remembers when and where it was last changed, and
//! merging keeps the later change of every field. That makes merging commutative,
//! associative and idempotent: any number of computers that have seen the same records,
//! in any order and any number of times, end up with the same values.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{cmp::Ordering, collections::BTreeMap, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    // In the order they have to be written: what others refer to comes first.
    Category,
    Tag,
    Manga,
    Chapter,
    Mark,
    Collection,
    Session,
    Setting,
    Preference,
}
impl Kind {
    pub const ALL: [Self; 9] = [
        Self::Category,
        Self::Tag,
        Self::Manga,
        Self::Chapter,
        Self::Mark,
        Self::Collection,
        Self::Session,
        Self::Setting,
        Self::Preference,
    ];
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Category => "category",
            Self::Tag => "tag",
            Self::Manga => "manga",
            Self::Chapter => "chapter",
            Self::Mark => "mark",
            Self::Collection => "collection",
            Self::Session => "session",
            Self::Setting => "setting",
            Self::Preference => "preference",
        }
    }
}
impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the reader can choose to copy, synchronise or restore.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    /// Titles with their state, rating, notes and corrections.
    Library,
    /// Where every chapter was left, bookmarks and marked pages.
    Progress,
    Categories,
    Tags,
    Collections,
    Statistics,
    Settings,
    /// How single titles, sources and chapters are shown.
    Preferences,
    /// Links to reading trackers, without any login.
    Tracking,
    /// Which extensions were installed and where they came from.
    Extensions,
}
impl Section {
    pub const ALL: [Self; 10] = [
        Self::Library,
        Self::Progress,
        Self::Categories,
        Self::Tags,
        Self::Collections,
        Self::Statistics,
        Self::Settings,
        Self::Preferences,
        Self::Tracking,
        Self::Extensions,
    ];
    /// The section a field belongs to.
    pub(crate) fn of(kind: Kind, field: &str) -> Self {
        match kind {
            Kind::Category => Self::Categories,
            Kind::Tag => Self::Tags,
            Kind::Collection => Self::Collections,
            Kind::Manga if field.starts_with("cat:") => Self::Categories,
            Kind::Manga if field.starts_with("tag:") => Self::Tags,
            Kind::Manga if field.starts_with("track:") => Self::Tracking,
            Kind::Manga => Self::Library,
            Kind::Chapter | Kind::Mark => Self::Progress,
            Kind::Session => Self::Statistics,
            Kind::Setting => Self::Settings,
            Kind::Preference => Self::Preferences,
        }
    }
}

/// A field that only describes the thing, so that it can be made where it is missing.
/// It is never compared: sources change their descriptions all the time.
pub(crate) const INFO: &str = "info";

/// A value with the moment (milliseconds) and the device of its last change. `null` is
/// the usual value of a field, whatever that is: not in the library, never opened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    #[serde(rename = "v", default)]
    pub value: Value,
    #[serde(rename = "t")]
    pub at: i64,
    #[serde(rename = "d", default)]
    pub by: String,
}
impl Field {
    /// A total order on changes. The device, then the value itself, settle what
    /// happened in the same millisecond, the same way everywhere.
    pub(crate) fn rank(&self, other: &Self) -> Ordering {
        self.at
            .cmp(&other.at)
            .then_with(|| self.by.cmp(&other.by))
            .then_with(|| {
                if self.value == other.value {
                    Ordering::Equal
                } else {
                    self.value.to_string().cmp(&other.value.to_string())
                }
            })
    }
}
pub type Fields = BTreeMap<String, Field>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    #[serde(rename = "k")]
    pub kind: Kind,
    #[serde(rename = "i")]
    pub key: String,
    #[serde(rename = "f")]
    pub fields: Fields,
}

/// Take over every later change in `theirs`. Returns the fields that changed.
pub fn merge(mine: &mut Fields, theirs: &Fields) -> Vec<String> {
    let mut changed = Vec::new();
    for (name, field) in theirs {
        match mine.get(name) {
            Some(old) if old.rank(field) != Ordering::Less => {}
            _ => {
                mine.insert(name.clone(), field.clone());
                changed.push(name.clone());
            }
        }
    }
    changed
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;

    pub(crate) fn any_fields() -> impl Strategy<Value = Fields> {
        let field = (0..4i64, 0..3u8, 0..4i64).prop_map(|(at, by, value)| Field {
            value: if value == 0 {
                Value::Null
            } else {
                value.into()
            },
            at,
            by: format!("d{by}"),
        });
        proptest::collection::btree_map("[a-d]", field, 0..4)
    }
    fn joined(a: &Fields, b: &Fields) -> Fields {
        let mut out = a.clone();
        merge(&mut out, b);
        out
    }
    proptest! {
        #[test]
        fn merging_is_a_join(a in any_fields(), b in any_fields(), c in any_fields()) {
            prop_assert_eq!(joined(&a, &b), joined(&b, &a));
            prop_assert_eq!(joined(&joined(&a, &b), &c), joined(&a, &joined(&b, &c)));
            prop_assert_eq!(joined(&a, &a), a.clone());
            prop_assert_eq!(joined(&joined(&a, &b), &b), joined(&a, &b));
        }
    }
    #[test]
    fn the_wire_format() {
        let record = Record {
            kind: Kind::Manga,
            key: "5 /a".into(),
            fields: [(
                "state".to_owned(),
                Field {
                    value: 2.into(),
                    at: 7,
                    by: "d".into(),
                },
            )]
            .into(),
        };
        let raw = serde_json::to_string(&record).unwrap();
        assert_eq!(
            raw,
            r#"{"k":"manga","i":"5 /a","f":{"state":{"v":2,"t":7,"d":"d"}}}"#
        );
        assert_eq!(serde_json::from_str::<Record>(&raw).unwrap(), record);
    }
}
