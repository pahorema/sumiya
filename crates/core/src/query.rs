//! Questions the library answers: filters, smart collections, ordering, grouping.
use crate::{CollectionId, model::coded};
use serde::{Deserialize, Serialize};

/// A condition that can be nested. Smart collections store one of these.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    All(Vec<Rule>),
    Any(Vec<Rule>),
    Not(Box<Rule>),
    Is(Condition),
}
impl Rule {
    pub fn is(field: RuleField, op: RuleOp, value: impl Into<RuleValue>) -> Self {
        Self::Is(Condition {
            field,
            op,
            value: value.into(),
        })
    }
}

/// Counts every node, including groups and references to other collections.
#[derive(Default)]
pub struct RuleBudget {
    used: usize,
}

impl RuleBudget {
    /// Share a budget across all rules expanded for a single question.
    pub fn check(&mut self, rule: &Rule) -> crate::Result<()> {
        fn walk(rule: &Rule, depth: usize, count: &mut usize) -> bool {
            *count += 1;
            depth <= 12
                && *count <= 300
                && match rule {
                    Rule::All(list) | Rule::Any(list) => {
                        list.iter().all(|r| walk(r, depth + 1, count))
                    }
                    Rule::Not(inner) => walk(inner, depth + 1, count),
                    Rule::Is(_) => true,
                }
        }
        crate::ensure!(
            walk(rule, 0, &mut self.used),
            Invalid,
            "the rule is too complex"
        );
        Ok(())
    }
}

/// Check a rule before saving it.
pub fn check_rule(rule: &Rule) -> crate::Result<()> {
    RuleBudget::default().check(rule)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub field: RuleField,
    pub op: RuleOp,
    pub value: RuleValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleField {
    Title,
    Author,
    Artist,
    Genre,
    Tag,
    Category,
    Collection,
    Language,
    Source,
    Scanlator,
    Notes,
    /// Compared with [`crate::ReadingState`] codes.
    State,
    /// Compared with [`crate::Publication`] codes.
    Publication,
    /// Compared with [`crate::ContentKind`] codes.
    Kind,
    Rating,
    Year,
    Chapters,
    Unread,
    Saved,
    Bookmarks,
    /// Percentage of chapters read.
    Progress,
    /// These three compare the number of days gone by.
    AddedDays,
    ReadDays,
    UpdatedDays,
    Favorite,
    Pinned,
    Local,
    Tracked,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleOp {
    Is,
    IsNot,
    Contains,
    AtLeast,
    AtMost,
    /// The field holds nothing. The value is ignored.
    Empty,
    NotEmpty,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RuleValue {
    Flag(bool),
    Number(f64),
    Text(String),
}
impl From<bool> for RuleValue {
    fn from(v: bool) -> Self {
        Self::Flag(v)
    }
}
impl From<f64> for RuleValue {
    fn from(v: f64) -> Self {
        Self::Number(v)
    }
}
impl From<i32> for RuleValue {
    fn from(v: i32) -> Self {
        Self::Number(f64::from(v))
    }
}
impl From<i64> for RuleValue {
    fn from(v: i64) -> Self {
        Self::Number(v as f64)
    }
}
impl From<&str> for RuleValue {
    fn from(v: &str) -> Self {
        Self::Text(v.to_owned())
    }
}
impl From<String> for RuleValue {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}

coded! {
    /// The first four codes are those of the setting saved by version 0.2.
    SortKey {
        #[default] Title = 0,
        LastRead = 1,
        Unread = 2,
        Chapters = 3,
        Author = 4,
        Added = 5,
        Updated = 6,
        Rating = 7,
        Year = 8,
        Progress = 9,
        Source = 10,
        Artist = 11,
        Publication = 12,
        Random = 13,
        /// The order the reader gave to a collection. Elsewhere, the title.
        Manual = 14,
    }
}
coded! {
    GroupBy {
        #[default] None = 0,
        Category = 1,
        State = 2,
        Source = 3,
        Author = 4,
        Genre = 5,
        Language = 6,
        Publication = 7,
        Year = 8,
        Tag = 9,
        Work = 10,
    }
}

/// What the library screen asks for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryQuery {
    pub text: String,
    pub rule: Option<Rule>,
    pub collection: Option<CollectionId>,
    pub sort: SortKey,
    pub descending: bool,
    /// Titles opened but never added are left out unless this is set.
    pub include_unsaved: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rules_are_readable_json() {
        let rule = Rule::All(vec![
            Rule::is(RuleField::Unread, RuleOp::AtLeast, 1),
            Rule::Not(Box::new(Rule::is(RuleField::Genre, RuleOp::Is, "Horror"))),
        ]);
        let raw = serde_json::to_string(&rule).unwrap();
        assert_eq!(
            raw,
            r#"{"all":[{"is":{"field":"unread","op":"at_least","value":1.0}},{"not":{"is":{"field":"genre","op":"is","value":"Horror"}}}]}"#
        );
        assert_eq!(serde_json::from_str::<Rule>(&raw).unwrap(), rule);
    }
}
