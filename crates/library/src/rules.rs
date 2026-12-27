//! Rules of smart collections and filters, compiled to SQL with bound values.
//!
//! What a comparison means when it does not fit the field (a word against a number, "at
//! least" against a genre) is always "no", so any stored rule can be run.
use crate::row;
use sumiya_core::{
    CollectionId, Condition, Error, ErrorKind, Result, Rule, RuleBudget, RuleField, RuleOp,
    RuleValue, Timestamp, text,
};
use sumiya_database::{Connection, types::Value};

/// A boolean expression over `manga m` and `manga_stat t`, never NULL.
#[derive(Default)]
pub(crate) struct Filter {
    pub sql: String,
    pub values: Vec<Value>,
}

/// Compile a rule. Collections it mentions are looked up now.
pub(crate) fn compile(db: &Connection, rule: &Rule, now: Timestamp) -> Result<Filter> {
    let mut c = Compiler {
        db,
        now,
        inside: Vec::new(),
        budget: RuleBudget::default(),
        out: Filter::default(),
    };
    c.rule(rule)?;
    Ok(c.out)
}
/// The titles of a collection, filled by hand or by its rule.
pub(crate) fn compile_collection(
    db: &Connection,
    id: CollectionId,
    now: Timestamp,
) -> Result<Filter> {
    let mut c = Compiler {
        db,
        now,
        inside: Vec::new(),
        budget: RuleBudget::default(),
        out: Filter::default(),
    };
    c.collection(id)?;
    Ok(c.out)
}
pub(crate) fn collection_rule(db: &Connection, id: CollectionId) -> Result<Option<Rule>> {
    let raw: Option<String> = db
        .prepare_cached("SELECT rule FROM collection WHERE id=?")?
        .query_row([id.0], |r| r.get(0))?;
    Ok(raw.map(|raw| serde_json::from_str(&raw)).transpose()?)
}

struct Compiler<'a> {
    db: &'a Connection,
    now: Timestamp,
    /// Smart collections being expanded, to stop one that contains itself.
    inside: Vec<CollectionId>,
    budget: RuleBudget,
    out: Filter,
}

enum Kind {
    /// One column of text that is never NULL.
    Text(&'static str),
    /// A table of names: `SELECT manga FROM {0}`, with the column of the name.
    Names(&'static str, &'static str),
    /// An expression that may be NULL when there is nothing to compare.
    Number(&'static str),
    /// A count or a code, where zero stands for nothing.
    Count(&'static str),
    Flag(&'static str),
    Language,
    Source,
    Scanlator,
    Collection,
}
fn kind(field: RuleField) -> Kind {
    match field {
        RuleField::Title => Kind::Text("m.title"),
        RuleField::Notes => Kind::Text("m.notes"),
        RuleField::Author => Kind::Names("manga_person WHERE role=0", "name"),
        RuleField::Artist => Kind::Names("manga_person WHERE role=1", "name"),
        RuleField::Genre => Kind::Names("manga_genre WHERE 1", "genre"),
        RuleField::Tag => Kind::Names("manga_tag b JOIN tag g ON g.id=b.tag WHERE 1", "g.name"),
        RuleField::Category => Kind::Names("membership WHERE 1", "name"),
        RuleField::Collection => Kind::Collection,
        RuleField::Language => Kind::Language,
        RuleField::Source => Kind::Source,
        RuleField::Scanlator => Kind::Scanlator,
        RuleField::State => Kind::Count("m.state"),
        RuleField::Publication => Kind::Count("m.publication"),
        RuleField::Kind => Kind::Count("m.kind"),
        RuleField::Rating => Kind::Number("m.rating"),
        RuleField::Year => Kind::Number("m.year"),
        RuleField::Chapters => Kind::Count("t.total"),
        RuleField::Unread => Kind::Count("t.unread"),
        RuleField::Saved => Kind::Count("t.saved"),
        RuleField::Bookmarks => Kind::Count("t.bookmarks"),
        RuleField::Progress => Kind::Number("100.0*(t.total-t.unread)/nullif(t.total,0)"),
        RuleField::AddedDays => Kind::Number("(?-m.added)/86400"),
        RuleField::ReadDays => Kind::Number("(?-t.visited)/86400"),
        RuleField::UpdatedDays => Kind::Number("(?-t.latest)/86400"),
        RuleField::Favorite => Kind::Flag("m.favorite"),
        RuleField::Pinned => Kind::Flag("m.pinned"),
        RuleField::Local => Kind::Flag("(m.source=0)"),
        RuleField::Tracked => Kind::Flag("EXISTS(SELECT 1 FROM tracking WHERE manga=m.id)"),
    }
}

/// Every visible group once, found by hopping along the index.
const SCANLATORS: &str = "WITH RECURSIVE g(name) AS (
      SELECT (SELECT scanlator FROM chapter WHERE scanlator IS NOT NULL AND NOT hidden
        ORDER BY scanlator COLLATE NOCASE LIMIT 1)
      UNION ALL SELECT (SELECT scanlator FROM chapter WHERE scanlator IS NOT NULL AND NOT hidden
        AND scanlator COLLATE NOCASE>g.name ORDER BY scanlator COLLATE NOCASE LIMIT 1) FROM g WHERE g.name IS NOT NULL
    ) SELECT name FROM g WHERE name IS NOT NULL";

pub(crate) fn number(value: &RuleValue) -> Option<f64> {
    match value {
        RuleValue::Number(n) => Some(*n),
        RuleValue::Text(s) => s.trim().parse().ok(),
        RuleValue::Flag(_) => None,
    }
    .filter(|n: &f64| n.is_finite())
}
pub(crate) fn words(value: &RuleValue) -> String {
    match value {
        RuleValue::Text(s) => s.trim().to_owned(),
        RuleValue::Number(n) => n.to_string(),
        RuleValue::Flag(b) => b.to_string(),
    }
}
pub(crate) fn flag(value: &RuleValue) -> bool {
    match value {
        RuleValue::Flag(b) => *b,
        RuleValue::Number(n) => *n != 0.,
        RuleValue::Text(s) => !matches!(s.trim(), "" | "0" | "false"),
    }
}

impl Compiler<'_> {
    fn add(&mut self, sql: &str) {
        self.out.sql.push_str(sql);
    }
    fn bind(&mut self, sql: &str, values: impl IntoIterator<Item = Value>) {
        self.add(sql);
        self.out.values.extend(values);
    }

    fn rule(&mut self, rule: &Rule) -> Result<()> {
        self.budget.check(rule)?;
        self.node(rule)
    }
    fn node(&mut self, rule: &Rule) -> Result<()> {
        match rule {
            Rule::All(list) => self.join(list, " AND ", "1"),
            Rule::Any(list) => self.join(list, " OR ", "0"),
            Rule::Not(inner) => {
                self.add("NOT (");
                self.node(inner)?;
                self.add(")");
                Ok(())
            }
            Rule::Is(condition) => self.condition(condition),
        }
    }
    fn join(&mut self, list: &[Rule], word: &str, none: &str) -> Result<()> {
        if list.is_empty() {
            self.add(none);
            return Ok(());
        }
        self.add("(");
        for (i, rule) in list.iter().enumerate() {
            if i > 0 {
                self.add(word);
            }
            self.node(rule)?;
        }
        self.add(")");
        Ok(())
    }

    fn condition(&mut self, c: &Condition) -> Result<()> {
        // "Is not" is exactly the opposite of "is", also when the field is empty.
        if c.op == RuleOp::IsNot || c.op == RuleOp::NotEmpty {
            let op = if c.op == RuleOp::IsNot {
                RuleOp::Is
            } else {
                RuleOp::Empty
            };
            self.add("NOT (");
            self.positive(c, op)?;
            self.add(")");
            return Ok(());
        }
        self.positive(c, c.op)
    }
    fn positive(&mut self, c: &Condition, op: RuleOp) -> Result<()> {
        let kind = kind(c.field);
        let key = || Value::Text(text::title_key(&words(&c.value)));
        let name = || Value::Text(words(&c.value));
        match (kind, op) {
            (Kind::Text(column), RuleOp::Is) => self.bind(&format!("title_key({column})=?"), [key()]),
            (Kind::Text(column), RuleOp::Contains) => {
                self.bind(&format!("instr(title_key({column}),?)>0"), [key()]);
            }
            (Kind::Text(column), RuleOp::Empty) => self.add(&format!("{column}=''")),

            (Kind::Names(table, column), RuleOp::Is) => self.bind(
                &format!("m.id IN (SELECT manga FROM {table} AND {column}=?)"),
                [name()],
            ),
            (Kind::Names(table, column), RuleOp::Contains) => self.bind(
                &format!("m.id IN (SELECT manga FROM {table} AND instr(title_key({column}),?)>0)"),
                [key()],
            ),
            (Kind::Names(table, _), RuleOp::Empty) => {
                self.add(&format!("m.id NOT IN (SELECT manga FROM {table})"));
            }

            (Kind::Number(e) | Kind::Count(e), RuleOp::Is | RuleOp::AtLeast | RuleOp::AtMost) => {
                let Some(n) = number(&c.value) else {
                    self.add("0");
                    return Ok(());
                };
                let sign = match op {
                    RuleOp::AtLeast => ">=",
                    RuleOp::AtMost => "<=",
                    _ => "=",
                };
                self.expression(&format!("coalesce({e}{sign}?,0)"));
                self.out.values.push(Value::Real(n));
            }
            (Kind::Number(e), RuleOp::Empty) => self.expression(&format!("({e}) IS NULL")),
            (Kind::Count(e), RuleOp::Empty) => self.add(&format!("{e}=0")),

            (Kind::Flag(e), RuleOp::Is) => {
                let want = i32::from(flag(&c.value));
                self.add(&format!("({e})={want}"));
            }
            (Kind::Flag(e), RuleOp::Empty) => self.add(&format!("({e})=0")),

            // "pt" also finds "pt-BR".
            (Kind::Language, RuleOp::Is) => self.bind(
                "coalesce(m.language=? COLLATE NOCASE OR substr(m.language,1,length(?)+1)=?||'-' COLLATE NOCASE,0)",
                [name(), name(), name()],
            ),
            (Kind::Language, RuleOp::Contains) => {
                self.bind("(m.language IS NOT NULL AND instr(title_key(m.language),?)>0)", [key()]);
            }
            (Kind::Language, RuleOp::Empty) => self.add("coalesce(m.language,'')=''"),

            // Identifiers do not fit a floating point number, so they come as text.
            (Kind::Source, RuleOp::Is) => match words(&c.value).parse::<i64>() {
                Ok(id) => self.bind("m.source=?", [Value::Integer(id)]),
                Err(_) => self.bind(
                    "m.source IN (SELECT id FROM source WHERE name=? COLLATE NOCASE)",
                    [name()],
                ),
            },
            (Kind::Source, RuleOp::Contains) => self.bind(
                "m.source IN (SELECT id FROM source WHERE instr(title_key(name),?)>0)",
                [key()],
            ),
            (Kind::Source, RuleOp::Empty) => self.add("m.source=0"),

            (Kind::Scanlator, RuleOp::Is) => self.bind(
                "m.id IN (SELECT manga FROM chapter WHERE scanlator=? COLLATE NOCASE AND NOT hidden)",
                [name()],
            ),
            (Kind::Scanlator, RuleOp::Contains) => self.bind(
                &format!(
                    "m.id IN (SELECT manga FROM chapter WHERE scanlator COLLATE NOCASE IN
                      (SELECT name FROM ({SCANLATORS}) WHERE instr(title_key(name),?)>0) AND NOT hidden)"
                ),
                [key()],
            ),
            (Kind::Scanlator, RuleOp::Empty) => {
                self.add("NOT EXISTS(SELECT 1 FROM chapter WHERE manga=m.id AND scanlator IS NOT NULL AND NOT hidden)");
            }

            (Kind::Collection, RuleOp::Is) => {
                let wanted = words(&c.value);
                let id = row::collect(
                    self.db,
                    "SELECT id FROM collection WHERE id=?1 OR name=?2 COLLATE NOCASE ORDER BY id!=?1 LIMIT 1",
                    (wanted.parse::<i64>().ok(), &wanted),
                    |r| r.get(0).map(CollectionId),
                )?;
                match id.first() {
                    Some(id) => self.collection(*id)?,
                    None => self.add("0"),
                }
            }
            (Kind::Collection, RuleOp::Empty) => {
                self.add("m.id NOT IN (SELECT manga FROM collection_item)");
            }
            _ => self.add("0"),
        }
        Ok(())
    }
    /// An expression that mentions the present moment as its first `?`.
    fn expression(&mut self, sql: &str) {
        let moments = sql.matches("(?-").count();
        self.add(sql);
        for _ in 0..moments {
            self.out.values.push(Value::Integer(self.now.0));
        }
    }
    fn collection(&mut self, id: CollectionId) -> Result<()> {
        if self.inside.contains(&id) || self.inside.len() >= 8 {
            self.add("0");
            return Ok(());
        }
        let rule = collection_rule(self.db, id).map_err(|e| match e.kind() {
            ErrorKind::NotFound => Error::new(ErrorKind::NotFound, format!("collection {id}")),
            _ => e,
        })?;
        match rule {
            Some(rule) => {
                self.inside.push(id);
                self.add("(");
                self.rule(&rule)?;
                self.add(")");
                self.inside.pop();
            }
            None => self.bind(
                "m.id IN (SELECT manga FROM collection_item WHERE collection=?)",
                [Value::Integer(id.0)],
            ),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use proptest::prelude::*;
    use std::collections::HashSet;
    use sumiya_core::{LibraryQuery, MangaDetails, MangaId, ReadingState};

    const FIELDS: [RuleField; 28] = [
        RuleField::Title,
        RuleField::Author,
        RuleField::Artist,
        RuleField::Genre,
        RuleField::Tag,
        RuleField::Category,
        RuleField::Collection,
        RuleField::Language,
        RuleField::Source,
        RuleField::Scanlator,
        RuleField::Notes,
        RuleField::State,
        RuleField::Publication,
        RuleField::Kind,
        RuleField::Rating,
        RuleField::Year,
        RuleField::Chapters,
        RuleField::Unread,
        RuleField::Saved,
        RuleField::Bookmarks,
        RuleField::Progress,
        RuleField::AddedDays,
        RuleField::ReadDays,
        RuleField::UpdatedDays,
        RuleField::Favorite,
        RuleField::Pinned,
        RuleField::Local,
        RuleField::Tracked,
    ];
    const OPS: [RuleOp; 7] = [
        RuleOp::Is,
        RuleOp::IsNot,
        RuleOp::Contains,
        RuleOp::AtLeast,
        RuleOp::AtMost,
        RuleOp::Empty,
        RuleOp::NotEmpty,
    ];

    /// The same questions answered in Rust from the page of a title.
    struct Oracle {
        now: Timestamp,
        tracked: HashSet<MangaId>,
        by_hand: i64,
        smart: i64,
    }
    impl Oracle {
        fn rule(&self, m: &MangaDetails, rule: &Rule) -> bool {
            match rule {
                Rule::All(list) => list.iter().all(|r| self.rule(m, r)),
                Rule::Any(list) => list.iter().any(|r| self.rule(m, r)),
                Rule::Not(inner) => !self.rule(m, inner),
                Rule::Is(c) => match c.op {
                    RuleOp::IsNot => !self.is(m, c.field, RuleOp::Is, &c.value),
                    RuleOp::NotEmpty => !self.is(m, c.field, RuleOp::Empty, &c.value),
                    op => self.is(m, c.field, op, &c.value),
                },
            }
        }
        fn is(&self, d: &MangaDetails, field: RuleField, op: RuleOp, value: &RuleValue) -> bool {
            let m = &d.manga;
            let names = |list: Vec<String>| match op {
                RuleOp::Is => list.iter().any(|n| n.eq_ignore_ascii_case(&words(value))),
                RuleOp::Contains => list
                    .iter()
                    .any(|n| text::title_key(n).contains(&text::title_key(&words(value)))),
                RuleOp::Empty => list.is_empty(),
                _ => false,
            };
            let line = |s: &str| match op {
                RuleOp::Is => text::title_key(s) == text::title_key(&words(value)),
                RuleOp::Contains => text::title_key(s).contains(&text::title_key(&words(value))),
                RuleOp::Empty => s.is_empty(),
                _ => false,
            };
            let number = |v: Option<f64>, zero_is_empty: bool| match (op, number(value), v) {
                (RuleOp::Empty, _, v) => v.is_none() || (zero_is_empty && v == Some(0.)),
                (RuleOp::Is, Some(n), Some(v)) => v == n,
                (RuleOp::AtLeast, Some(n), Some(v)) => v >= n,
                (RuleOp::AtMost, Some(n), Some(v)) => v <= n,
                _ => false,
            };
            let set = |on: bool| match op {
                RuleOp::Is => on == flag(value),
                RuleOp::Empty => !on,
                _ => false,
            };
            let days = |t: Option<Timestamp>| t.map(|t| ((self.now.0 - t.0) / 86_400) as f64);
            let split = |s: &Option<String>| {
                row::people(s.as_deref().unwrap_or_default())
                    .map(str::to_owned)
                    .collect()
            };
            match field {
                RuleField::Title => line(&m.title),
                RuleField::Notes => line(&m.notes),
                RuleField::Author => names(split(&m.author)),
                RuleField::Artist => names(split(&m.artist)),
                RuleField::Genre => names(m.genres.clone()),
                RuleField::Tag => names(d.tags.clone()),
                RuleField::Category => names(d.categories.clone()),
                RuleField::Scanlator => names(
                    d.chapters
                        .iter()
                        .filter_map(|c| c.scanlator.clone())
                        .collect(),
                ),
                RuleField::Collection => match op {
                    RuleOp::Is
                        if words(value) == self.by_hand.to_string()
                            || words(value).eq_ignore_ascii_case("Hand") =>
                    {
                        d.collections.contains(&CollectionId(self.by_hand))
                    }
                    RuleOp::Is if words(value) == self.smart.to_string() => d.counts.unread > 2,
                    RuleOp::Empty => d.collections.is_empty(),
                    _ => false,
                },
                RuleField::Language => {
                    let has = m.language.clone().unwrap_or_default();
                    let want = words(value);
                    match op {
                        RuleOp::Is => {
                            m.language.is_some()
                                && (has.eq_ignore_ascii_case(&want)
                                    || has
                                        .to_ascii_lowercase()
                                        .starts_with(&format!("{}-", want.to_ascii_lowercase())))
                        }
                        RuleOp::Contains => m.language.is_some() && line(&has),
                        RuleOp::Empty => has.is_empty(),
                        _ => false,
                    }
                }
                RuleField::Source => match op {
                    RuleOp::Is => {
                        words(value) == m.source.to_string()
                            || (words(value).parse::<i64>().is_err()
                                && !m.source.is_local()
                                && d.source_name.eq_ignore_ascii_case(&words(value)))
                    }
                    RuleOp::Contains => !m.source.is_local() && line(&d.source_name),
                    RuleOp::Empty => m.source.is_local(),
                    _ => false,
                },
                RuleField::State => number(Some(m.state.code() as f64), true),
                RuleField::Publication => number(Some(m.publication.code() as f64), true),
                RuleField::Kind => number(Some(m.kind.code() as f64), true),
                RuleField::Rating => number(m.rating.map(f64::from), false),
                RuleField::Year => number(m.year.map(f64::from), false),
                RuleField::Chapters => number(Some(d.counts.total.into()), true),
                RuleField::Unread => number(Some(d.counts.unread.into()), true),
                RuleField::Saved => number(Some(d.counts.saved.into()), true),
                RuleField::Bookmarks => number(Some(d.counts.bookmarks.into()), true),
                RuleField::Progress => number(
                    (d.counts.total > 0)
                        .then(|| 100. * f64::from(d.counts.read()) / f64::from(d.counts.total)),
                    false,
                ),
                RuleField::AddedDays => number(days(m.added), false),
                RuleField::ReadDays => number(days(d.counts.visited), false),
                RuleField::UpdatedDays => number(days(d.counts.latest), false),
                RuleField::Favorite => set(m.favorite),
                RuleField::Pinned => set(m.pinned),
                RuleField::Local => set(m.source.is_local()),
                RuleField::Tracked => set(self.tracked.contains(&m.id)),
            }
        }
    }

    fn value() -> impl Strategy<Value = RuleValue> {
        prop_oneof![
            any::<bool>().prop_map(RuleValue::Flag),
            (0..8i32).prop_map(|n| RuleValue::Number(n.into())),
            prop_oneof![
                Just(0.),
                Just(25.),
                Just(50.),
                Just(100.),
                Just(2010.),
                Just(f64::NAN)
            ]
            .prop_map(RuleValue::Number),
            prop::sample::select(vec![
                "Drama", "drama", "ACTION", "slice", "Anna Uno", "anna", "Group 1", "group", "en",
                "EN", "pt", "pt-br", "Source 7", "source", "7", "0", "Weekend", "week", "Gift", "",
                "%", "'", "\"", "Città", "citta", "1", "2", "Hand", "good", "é",
            ])
            .prop_map(|s| RuleValue::Text(s.to_owned())),
            "\\PC{0,6}".prop_map(RuleValue::Text),
        ]
    }
    fn rule() -> impl Strategy<Value = Rule> {
        let leaf = (
            prop::sample::select(FIELDS.to_vec()),
            prop::sample::select(OPS.to_vec()),
            value(),
        )
            .prop_map(|(field, op, value)| Rule::Is(Condition { field, op, value }));
        leaf.prop_recursive(4, 24, 5, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..5).prop_map(Rule::All),
                prop::collection::vec(inner.clone(), 0..5).prop_map(Rule::Any),
                inner.prop_map(|r| Rule::Not(Box::new(r))),
            ]
        })
    }

    #[test]
    fn sql_and_rust_agree() {
        let t = Fixture::new();
        t.varied(60);
        let by_hand = t.lib.create_collection("Hand", "", None).unwrap();
        let some: Vec<_> = t.all().iter().step_by(4).copied().collect();
        t.lib.add_to_collection(by_hand, &some).unwrap();
        let smart = t
            .lib
            .create_collection(
                "Behind",
                "",
                Some(Rule::is(RuleField::Unread, RuleOp::AtLeast, 3)),
            )
            .unwrap();
        let now = Timestamp::now();
        let tracked = t
            .lib
            .database()
            .read(|db| {
                row::collect(db, "SELECT manga FROM tracking", [], |r| {
                    r.get(0).map(MangaId)
                })
            })
            .unwrap()
            .into_iter()
            .collect();
        let oracle = Oracle {
            now,
            tracked,
            by_hand: by_hand.0,
            smart: smart.0,
        };
        let pages: Vec<_> = t.all().iter().map(|id| t.lib.get(*id).unwrap()).collect();
        let run = |rule: &Rule| -> HashSet<MangaId> {
            t.lib
                .database()
                .read(|db| {
                    let f = compile(db, rule, now)?;
                    row::collect_with(
                        db,
                        &format!(
                            "SELECT m.id FROM manga m JOIN manga_stat t ON t.manga=m.id WHERE {}",
                            f.sql
                        ),
                        &f.values,
                        |r| r.get(0).map(MangaId),
                    )
                })
                .unwrap()
                .into_iter()
                .collect()
        };
        // Every field with every operator, then random trees.
        let mut hits = 0;
        for field in FIELDS {
            for op in OPS {
                for value in [
                    RuleValue::Flag(true),
                    RuleValue::Number(1.),
                    RuleValue::Number(50.),
                    "drama".into(),
                    "Anna Uno".into(),
                    "en".into(),
                    "Source 7".into(),
                    "Weekend".into(),
                    "Gift".into(),
                    "Group 1".into(),
                    "hand".into(),
                    by_hand.0.to_string().into(),
                    smart.0.to_string().into(),
                    "citta".into(),
                    "7".into(),
                ] {
                    let rule = Rule::is(field, op, value);
                    let found = run(&rule);
                    let expected: HashSet<_> = pages
                        .iter()
                        .filter(|m| oracle.rule(m, &rule))
                        .map(|m| m.manga.id)
                        .collect();
                    assert_eq!(found, expected, "{rule:?}");
                    hits += usize::from(!found.is_empty() && found.len() < pages.len());
                }
            }
        }
        assert!(hits > 400, "the data is too uniform: {hits}");
        let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
            failure_persistence: None,
            ..ProptestConfig::with_cases(400)
        });
        runner
            .run(&rule(), |rule| {
                let found = run(&rule);
                for m in &pages {
                    prop_assert_eq!(
                        found.contains(&m.manga.id),
                        oracle.rule(m, &rule),
                        "{}",
                        m.manga.title
                    );
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn nested_collections_share_one_complexity_limit() {
        let t = Fixture::new();
        let group = Rule::Any(vec![Rule::is(RuleField::Unread, RuleOp::AtLeast, 1); 100]);
        t.lib.create_collection("One", "", Some(group)).unwrap();
        let repeated = Rule::All(vec![Rule::is(RuleField::Collection, RuleOp::Is, "One"); 3]);
        let id = t.lib.create_collection("Two", "", Some(repeated)).unwrap();
        let query = LibraryQuery {
            collection: Some(id),
            ..Default::default()
        };
        assert_eq!(t.lib.count(&query).unwrap_err().kind(), ErrorKind::Invalid);
    }

    #[test]
    fn a_collection_may_mention_another_but_not_itself() {
        let t = Fixture::new();
        let a = t.title_at("/a", "A", &["1"]);
        t.lib.set_state(&[a], ReadingState::Reading).unwrap();
        let one = t
            .lib
            .create_collection("One", "", Some(Rule::is(RuleField::State, RuleOp::Is, 2)))
            .unwrap();
        let two = t
            .lib
            .create_collection(
                "Two",
                "",
                Some(Rule::is(
                    RuleField::Collection,
                    RuleOp::Is,
                    one.0.to_string(),
                )),
            )
            .unwrap();
        let query = |c| LibraryQuery {
            collection: Some(c),
            ..LibraryQuery::default()
        };
        assert_eq!(t.lib.summaries(&query(two)).unwrap().len(), 1);
        t.lib
            .edit_collection(
                one,
                "One",
                "",
                Some(Rule::is(RuleField::Collection, RuleOp::Is, "two")),
            )
            .unwrap();
        assert_eq!(t.lib.summaries(&query(two)).unwrap().len(), 0);
        let deep = (0..40).fold(Rule::All(Vec::new()), |r, _| Rule::Not(Box::new(r)));
        assert!(sumiya_core::check_rule(&deep).is_err());
        assert!(t.lib.create_collection("Deep", "", Some(deep)).is_err());
    }
}
