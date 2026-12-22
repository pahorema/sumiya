//! A rule while it is being written: a tree of groups and conditions that can be
//! incomplete, and the way to a stored rule and back. Pure.
use sumiya_core::{Condition, Rule, RuleField, RuleOp, RuleValue};

pub type NodeId = u32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Join {
    #[default]
    All,
    Any,
    /// None of what is inside.
    None,
}
impl Join {
    pub const ALL: [Self; 3] = [Self::All, Self::Any, Self::None];
}
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Group {
        id: NodeId,
        join: Join,
        items: Vec<Node>,
    },
    Leaf {
        id: NodeId,
        condition: Condition,
    },
}
impl Node {
    pub fn id(&self) -> NodeId {
        match self {
            Self::Group { id, .. } | Self::Leaf { id, .. } => *id,
        }
    }
}

/// What kind of control a field asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Text,
    /// One of the names in use.
    Name,
    /// One of a few fixed values.
    Code,
    Number,
    Stars,
    Flag,
}
pub fn input(field: RuleField) -> Input {
    use RuleField::*;
    match field {
        Title | Notes => Input::Text,
        Author | Artist | Genre | Tag | Category | Collection | Language | Source | Scanlator => {
            Input::Name
        }
        State | Publication | Kind => Input::Code,
        Rating => Input::Stars,
        Year | Chapters | Unread | Saved | Bookmarks | Progress | AddedDays | ReadDays
        | UpdatedDays => Input::Number,
        Favorite | Pinned | Local | Tracked => Input::Flag,
    }
}
/// Fields in the order they are offered. That a title is in the library goes without
/// saying.
pub const FIELDS: [RuleField; 27] = {
    use RuleField::*;
    [
        Genre,
        Tag,
        Category,
        State,
        Rating,
        Unread,
        Progress,
        Saved,
        Author,
        Artist,
        Title,
        Source,
        Language,
        Publication,
        Kind,
        Year,
        Chapters,
        Bookmarks,
        AddedDays,
        ReadDays,
        UpdatedDays,
        Collection,
        Scanlator,
        Notes,
        Pinned,
        Local,
        Tracked,
    ]
};
/// Comparisons that make sense for a field, the usual one first.
pub fn ops(field: RuleField) -> &'static [RuleOp] {
    use RuleOp::*;
    match (input(field), field) {
        (Input::Text, _) => &[Contains, Is, IsNot, Empty, NotEmpty],
        (_, RuleField::Collection | RuleField::Category | RuleField::Tag) => {
            &[Is, IsNot, Empty, NotEmpty]
        }
        (Input::Name, _) => &[Is, IsNot, Contains, Empty, NotEmpty],
        (Input::Code, _) => &[Is, IsNot],
        (
            Input::Number | Input::Stars,
            RuleField::Year | RuleField::Rating | RuleField::ReadDays,
        ) => &[AtLeast, AtMost, Is, IsNot, Empty, NotEmpty],
        (Input::Number | Input::Stars, _) => &[AtLeast, AtMost, Is, IsNot],
        (Input::Flag, _) => &[Is],
    }
}
/// Does this comparison need something to compare with?
pub fn takes_value(op: RuleOp) -> bool {
    !matches!(op, RuleOp::Empty | RuleOp::NotEmpty)
}
/// The value a new condition starts with.
fn first_value(field: RuleField) -> RuleValue {
    match input(field) {
        Input::Text | Input::Name => String::new().into(),
        Input::Code => 0i64.into(),
        Input::Stars => 80i64.into(),
        Input::Flag => true.into(),
        Input::Number => match field {
            RuleField::Year => 2015i64,
            RuleField::Progress => 50,
            RuleField::AddedDays | RuleField::ReadDays | RuleField::UpdatedDays => 30,
            _ => 1,
        }
        .into(),
    }
}
fn fresh(field: RuleField) -> Condition {
    Condition {
        field,
        op: ops(field)[0],
        value: first_value(field),
    }
}
/// A condition that says something. An empty name would match nothing by accident.
fn is_whole(c: &Condition) -> bool {
    !takes_value(c.op)
        || match &c.value {
            RuleValue::Text(s) => !s.trim().is_empty(),
            RuleValue::Number(n) => n.is_finite(),
            RuleValue::Flag(_) => true,
        }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tree {
    root: Node,
    next: NodeId,
}
impl Default for Tree {
    fn default() -> Self {
        let mut tree = Self {
            root: Node::Group {
                id: 0,
                join: Join::All,
                items: Vec::new(),
            },
            next: 1,
        };
        tree.add(0);
        tree
    }
}

impl Tree {
    pub fn root(&self) -> &Node {
        &self.root
    }
    fn id(&mut self) -> NodeId {
        self.next += 1;
        self.next - 1
    }
    pub fn from_rule(rule: &Rule) -> Self {
        let mut tree = Self {
            root: Node::Group {
                id: 0,
                join: Join::All,
                items: Vec::new(),
            },
            next: 1,
        };
        let node = tree.read(rule, false);
        match node {
            Node::Group { join, items, .. } => tree.root = Node::Group { id: 0, join, items },
            leaf @ Node::Leaf { .. } => {
                tree.root = Node::Group {
                    id: 0,
                    join: Join::All,
                    items: vec![leaf],
                }
            }
        }
        tree
    }
    fn read(&mut self, rule: &Rule, not: bool) -> Node {
        let id = self.id();
        match rule {
            Rule::Not(inner) => self.read(inner, !not),
            Rule::Is(c) => {
                let mut condition = c.clone();
                if !not {
                    return Node::Leaf { id, condition };
                }
                let turned = match (c.op, &c.value) {
                    (RuleOp::Is, RuleValue::Flag(on)) if input(c.field) == Input::Flag => {
                        condition.value = (!on).into();
                        RuleOp::Is
                    }
                    (RuleOp::Is, _) => RuleOp::IsNot,
                    (RuleOp::IsNot, _) => RuleOp::Is,
                    (RuleOp::Empty, _) => RuleOp::NotEmpty,
                    (RuleOp::NotEmpty, _) => RuleOp::Empty,
                    // "At least" and "contains" have no opposite of their own: titles
                    // without a value fail both ways round.
                    _ => {
                        let leaf = Node::Leaf {
                            id: self.id(),
                            condition,
                        };
                        return Node::Group {
                            id,
                            join: Join::None,
                            items: vec![leaf],
                        };
                    }
                };
                condition.op = turned;
                Node::Leaf { id, condition }
            }
            Rule::Any(list) => {
                let items = list.iter().map(|r| self.read(r, false)).collect();
                Node::Group {
                    id,
                    join: if not { Join::None } else { Join::Any },
                    items,
                }
            }
            Rule::All(list) if not => {
                // Not all of them: at least one that does not hold.
                let items = list.iter().map(|r| self.read(r, true)).collect();
                Node::Group {
                    id,
                    join: Join::Any,
                    items,
                }
            }
            Rule::All(list) => {
                let items = list.iter().map(|r| self.read(r, false)).collect();
                Node::Group {
                    id,
                    join: Join::All,
                    items,
                }
            }
        }
    }
    /// The rule as it stands. Conditions still to be filled in are left out; nothing
    /// when there is nothing else.
    pub fn rule(&self) -> Option<Rule> {
        fn write(node: &Node) -> Option<Rule> {
            match node {
                Node::Leaf { condition, .. } => {
                    is_whole(condition).then(|| Rule::Is(condition.clone()))
                }
                Node::Group { join, items, .. } => {
                    let list: Vec<Rule> = items.iter().filter_map(write).collect();
                    if list.is_empty() {
                        return None;
                    }
                    Some(match join {
                        Join::All => Rule::All(list),
                        Join::Any => Rule::Any(list),
                        Join::None => Rule::Not(Box::new(Rule::Any(list))),
                    })
                }
            }
        }
        write(&self.root)
    }
    /// Some condition is not filled in yet.
    pub fn is_unfinished(&self) -> bool {
        fn any(node: &Node) -> bool {
            match node {
                Node::Leaf { condition, .. } => !is_whole(condition),
                Node::Group { items, .. } => items.iter().any(any),
            }
        }
        any(&self.root)
    }

    fn find(&mut self, id: NodeId) -> Option<&mut Node> {
        fn walk(node: &mut Node, id: NodeId) -> Option<&mut Node> {
            if node.id() == id {
                return Some(node);
            }
            match node {
                Node::Group { items, .. } => items.iter_mut().find_map(|n| walk(n, id)),
                Node::Leaf { .. } => None,
            }
        }
        walk(&mut self.root, id)
    }
    pub fn condition(&mut self, id: NodeId) -> Option<&mut Condition> {
        match self.find(id)? {
            Node::Leaf { condition, .. } => Some(condition),
            Node::Group { .. } => None,
        }
    }
    /// A new condition at the end of a group, about something not asked there yet.
    pub fn add(&mut self, group: NodeId) -> Option<NodeId> {
        let id = self.id();
        let Node::Group { items, .. } = self.find(group)? else {
            return None;
        };
        let used = |f: RuleField| {
            items
                .iter()
                .any(|n| matches!(n, Node::Leaf { condition, .. } if condition.field == f))
        };
        let field = FIELDS.into_iter().find(|f| !used(*f)).unwrap_or(FIELDS[0]);
        items.push(Node::Leaf {
            id,
            condition: fresh(field),
        });
        Some(id)
    }
    /// A new group inside a group, with one condition to start from.
    pub fn add_group(&mut self, group: NodeId) -> Option<NodeId> {
        let id = self.id();
        let Node::Group { items, join, .. } = self.find(group)? else {
            return None;
        };
        // Inside "all" one wants "any", and the other way round.
        let join = if *join == Join::All {
            Join::Any
        } else {
            Join::All
        };
        items.push(Node::Group {
            id,
            join,
            items: Vec::new(),
        });
        self.add(id);
        Some(id)
    }
    /// Take something away. A group left empty goes too, except the outermost.
    pub fn remove(&mut self, id: NodeId) {
        fn walk(node: &mut Node, id: NodeId) {
            if let Node::Group { items, .. } = node {
                items.retain(|n| n.id() != id);
                items.iter_mut().for_each(|n| walk(n, id));
                items.retain(|n| !matches!(n, Node::Group { items, .. } if items.is_empty()));
            }
        }
        walk(&mut self.root, id);
    }
    pub fn set_join(&mut self, id: NodeId, to: Join) {
        if let Some(Node::Group { join, .. }) = self.find(id) {
            *join = to;
        }
    }
    pub fn set_field(&mut self, id: NodeId, field: RuleField) {
        if let Some(c) = self.condition(id)
            && c.field != field
        {
            // "Year is at least 2010" makes no sense as "chapters is at least 2010".
            *c = fresh(field);
        }
    }
    pub fn set_op(&mut self, id: NodeId, op: RuleOp) {
        if let Some(c) = self.condition(id) {
            c.op = op;
        }
    }
    pub fn set_value(&mut self, id: NodeId, value: RuleValue) {
        if let Some(c) = self.condition(id) {
            c.value = value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn is(field: RuleField, op: RuleOp, value: impl Into<RuleValue>) -> Rule {
        Rule::is(field, op, value)
    }
    #[test]
    fn every_field_has_comparisons_and_a_value() {
        for field in FIELDS {
            let c = fresh(field);
            assert!(ops(field).contains(&c.op));
            let blank = matches!(input(field), Input::Text | Input::Name);
            assert_eq!(is_whole(&c), !blank, "{field:?}");
        }
    }
    #[test]
    fn a_tree_grows_and_shrinks() {
        let mut t = Tree::default();
        assert!(t.is_unfinished() && t.rule().is_none());
        let Node::Group { items, .. } = t.root() else {
            panic!()
        };
        let first = items[0].id();
        t.set_value(first, "Horror".to_owned().into());
        assert_eq!(
            t.rule(),
            Some(Rule::All(vec![is(RuleField::Genre, RuleOp::Is, "Horror")]))
        );
        let group = t.add_group(0).unwrap();
        t.set_join(group, Join::None);
        let Some(Node::Group { items, .. }) = t.find(group).cloned() else {
            panic!()
        };
        let inner = items[0].id();
        t.set_field(inner, RuleField::Unread);
        t.set_value(inner, 5i64.into());
        assert_eq!(
            t.rule(),
            Some(Rule::All(vec![
                is(RuleField::Genre, RuleOp::Is, "Horror"),
                Rule::Not(Box::new(Rule::Any(vec![is(
                    RuleField::Unread,
                    RuleOp::AtLeast,
                    5i64
                )]))),
            ]))
        );
        t.remove(inner);
        t.set_op(first, RuleOp::Empty);
        t.set_value(first, String::new().into());
        assert!(!t.is_unfinished());
        t.remove(first);
        assert!(t.rule().is_none());
        assert!(t.add(0).is_some());
    }

    /// What a rule says when each condition holds or not, by its number.
    fn holds(rule: &Rule, facts: &dyn Fn(&Condition) -> bool) -> bool {
        match rule {
            Rule::All(list) => list.iter().all(|r| holds(r, facts)),
            Rule::Any(list) => list.iter().any(|r| holds(r, facts)),
            Rule::Not(inner) => !holds(inner, facts),
            Rule::Is(c) => facts(c),
        }
    }
    fn any_rule() -> impl Strategy<Value = Rule> {
        let leaf = (0usize..6, 0usize..5).prop_map(|(n, op)| match n {
            0 => is(RuleField::Pinned, RuleOp::Is, op % 2 == 0),
            1 => is(
                RuleField::Unread,
                [RuleOp::AtLeast, RuleOp::AtMost][op % 2],
                3i64,
            ),
            2 => is(RuleField::Title, RuleOp::Contains, "x"),
            _ => is(
                [RuleField::Genre, RuleField::Tag, RuleField::Author][n - 3],
                [
                    RuleOp::Is,
                    RuleOp::IsNot,
                    RuleOp::Empty,
                    RuleOp::NotEmpty,
                    RuleOp::Contains,
                ][op],
                "a",
            ),
        });
        leaf.prop_recursive(4, 24, 4, |inner| {
            prop_oneof![
                proptest::collection::vec(inner.clone(), 1..4).prop_map(Rule::All),
                proptest::collection::vec(inner.clone(), 1..4).prop_map(Rule::Any),
                inner.prop_map(|r| Rule::Not(Box::new(r))),
            ]
        })
    }
    proptest! {
        /// Opening a rule and saving it untouched keeps what it means.
        #[test]
        fn rules_survive_the_editor(rule in any_rule(), seed: u64) {
            let facts = |c: &Condition| {
                // Fields are true or false together with their opposites.
                let bit = |n: u32| seed >> n & 1 == 1;
                let on = c.field as u32 * 3;
                match (c.op, &c.value) {
                    (RuleOp::Is, RuleValue::Flag(want)) => bit(on % 60) == *want,
                    (RuleOp::Is, _) => bit(on % 60),
                    (RuleOp::IsNot, _) => !bit(on % 60),
                    (RuleOp::Empty, _) => bit((on + 1) % 60),
                    (RuleOp::NotEmpty, _) => !bit((on + 1) % 60),
                    (RuleOp::AtMost, _) => bit((on + 2) % 60),
                    _ => bit((on + 7) % 60),
                }
            };
            let again = Tree::from_rule(&rule).rule().expect("every condition is whole");
            prop_assert_eq!(holds(&again, &facts), holds(&rule, &facts), "{:?} became {:?}", rule, again);
            prop_assert_eq!(Tree::from_rule(&again).rule(), Some(again));
        }
    }
}
