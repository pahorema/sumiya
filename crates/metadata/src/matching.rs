//! Whether two titles are the same work.
//!
//! The name decides, the people confirm or deny, everything else only leans. Being
//! wrong in one direction is worse: two works joined by mistake mix up what was read,
//! two editions left apart cost one click. So sequels, spin-offs, coloured or collected
//! editions and namesakes by someone else are kept apart on purpose.
use crate::names::{Edition, Name, aliases_in};
use std::collections::{HashMap, HashSet};
use sumiya_core::{Alias, ContentKind, Manga, MangaSummary, SourceId, SourceManga, text};

/// From here on two titles are treated as one work.
pub const SAME_WORK: f32 = 0.72;
/// Below this something speaks against it.
const AGAINST: f32 = 0.3;

/// What is known about a title when it is compared.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Subject {
    pub title: String,
    pub aliases: Vec<String>,
    pub people: Vec<String>,
    pub year: Option<i32>,
    pub chapters: Option<u32>,
    pub kind: ContentKind,
}
fn split_people<'a>(names: impl IntoIterator<Item = &'a Option<String>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names
        .into_iter()
        .flatten()
        .flat_map(|n| n.split([',', ';', '/', '&']))
        .map(str::trim)
    {
        if !name.is_empty() && !out.iter().any(|o| o == name) {
            out.push(name.to_owned());
        }
    }
    out
}
impl From<&SourceManga> for Subject {
    fn from(m: &SourceManga) -> Self {
        Self {
            title: m.title.clone(),
            aliases: m.description.as_deref().map(aliases_in).unwrap_or_default(),
            people: split_people([&m.author, &m.artist]),
            ..Self::default()
        }
    }
}
impl From<&MangaSummary> for Subject {
    fn from(m: &MangaSummary) -> Self {
        Self {
            title: m.title.clone(),
            aliases: Vec::new(),
            people: split_people([&m.author, &m.artist]),
            year: m.year,
            chapters: (m.counts.total > 0).then_some(m.counts.total),
            kind: m.kind,
        }
    }
}
impl Subject {
    pub fn of(m: &Manga, aliases: &[Alias], chapters: u32) -> Self {
        let mut names: Vec<String> = aliases.iter().map(|a| a.title.clone()).collect();
        names.extend(m.description.as_deref().map(aliases_in).unwrap_or_default());
        Self {
            title: m.title.clone(),
            aliases: names,
            people: split_people([&m.author, &m.artist]),
            year: m.year,
            chapters: (chapters > 0).then_some(chapters),
            kind: m.kind,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Reason {
    SameTitle,
    /// One is known by the name of the other.
    SameAlias,
    /// Spelled a little differently.
    SimilarTitle,
    SamePeople,
    SameYear,
    DifferentPeople,
    /// Another part, season or sequel.
    DifferentPart,
    /// Coloured, collected, a novel, a fan work.
    DifferentEdition,
    /// One name goes on where the other stops, as spin-offs do.
    MoreWords,
    DifferentYear,
    DifferentKind,
    DifferentLength,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Match {
    /// From 0 to 1. See [`SAME_WORK`].
    pub confidence: f32,
    pub reasons: Vec<Reason>,
}
impl Match {
    pub fn is_same(&self) -> bool {
        self.confidence >= SAME_WORK
    }
}

struct Person {
    /// The words of the name in alphabetical order.
    words: Vec<String>,
    latin: bool,
}
impl Person {
    fn new(name: &str) -> Option<Self> {
        let forms = text::search_forms(name);
        let form = forms.last()?;
        let mut words: Vec<String> = form.split(' ').map(str::to_owned).collect();
        words.sort_unstable();
        Some(Self {
            latin: form.is_ascii(),
            words,
        })
    }
    /// Nothing when the names cannot be compared.
    fn same(&self, other: &Self) -> Option<bool> {
        if self.latin != other.latin {
            return None;
        }
        if self.words == other.words {
            return Some(true);
        }
        let (a, b) = (self.words.join(" "), other.words.join(" "));
        if a.replace(' ', "") == b.replace(' ', "") || text::similarity(&a, &b) >= 0.86 {
            return Some(true);
        }
        // "E. Oda" and "Oda Eiichiro": initials stand for names.
        let fits = |x: &[String], y: &[String]| {
            x.len() == y.len()
                && x.len() > 1
                && x.iter().all(|w| {
                    y.iter()
                        .any(|v| v == w || (w.len() == 1 && v.starts_with(w.as_str())))
                })
        };
        // A single name is often a pen name, or half of one.
        let part = |x: &[String], y: &[String]| {
            x.len() == 1 && x[0].chars().count() > 3 && y.contains(&x[0])
        };
        Some(
            fits(&self.words, &other.words)
                || fits(&other.words, &self.words)
                || part(&self.words, &other.words)
                || part(&other.words, &self.words),
        )
    }
}

/// A subject prepared for many comparisons.
struct Profile {
    title: Name,
    aliases: Vec<Name>,
    people: Vec<Person>,
    year: Option<i32>,
    chapters: Option<u32>,
    kind: ContentKind,
}
impl Profile {
    fn new(s: &Subject) -> Self {
        let title = Name::new(&s.title);
        let mut seen: HashSet<Vec<String>> = HashSet::from([title.forms.clone()]);
        Self {
            aliases: s
                .aliases
                .iter()
                .take(40)
                .map(|a| Name::new(a))
                .filter(|n| !n.is_empty() && seen.insert(n.forms.clone()))
                .collect(),
            title,
            people: s
                .people
                .iter()
                .take(12)
                .filter_map(|p| Person::new(p))
                .collect(),
            year: s.year,
            chapters: s.chapters,
            kind: s.kind,
        }
    }
    /// What a title says about its edition holds for its aliases too.
    fn editions(&self) -> &std::collections::BTreeSet<Edition> {
        &self.title.editions
    }
    fn keys(&self) -> impl Iterator<Item = &String> {
        self.title
            .tight
            .iter()
            .chain(self.aliases.iter().flat_map(|a| &a.tight))
    }
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Likeness {
    None,
    /// One contains all the words of the other, in order, and more.
    Longer,
    Near(f32),
    Same,
}
/// Of a name, how much may be wrong for it to be a slip.
const SLIP: f32 = 0.14;

fn likeness(a: &Name, b: &Name) -> Likeness {
    if a.tight.iter().any(|x| b.tight.contains(x)) {
        return Likeness::Same;
    }
    if (a.letters ^ b.letters).count_ones() > 8 {
        return Likeness::None;
    }
    let mut best = Likeness::None;
    for (x, y) in a
        .forms
        .iter()
        .flat_map(|x| b.forms.iter().map(move |y| (x, y)))
    {
        let (short, long) = if x.len() < y.len() { (x, y) } else { (y, x) };
        if long
            .strip_prefix(short.as_str())
            .is_some_and(|rest| rest.starts_with(' '))
            || long
                .strip_suffix(short.as_str())
                .is_some_and(|rest| rest.ends_with(' '))
        {
            if best < Likeness::Longer {
                best = Likeness::Longer;
            }
            continue;
        }
        let near = if same_words(short, long) {
            Some(0.95)
        } else {
            slip(short, long)
        };
        if let Some(near) = near.map(Likeness::Near).filter(|n| *n > best) {
            best = near;
        }
    }
    best
}
/// The same words in another order.
fn same_words(a: &str, b: &str) -> bool {
    let sorted = |s: &str| {
        let mut words: Vec<String> = s.split(' ').map(str::to_owned).collect();
        words.sort_unstable();
        words
    };
    a.len() == b.len() && a.contains(' ') && sorted(a) == sorted(b)
}
/// How alike two names are when only a letter here and there differs. A different
/// number is never a slip, and neither is one word more.
fn slip(short: &str, long: &str) -> Option<f32> {
    let (x, y): (Vec<char>, Vec<char>) = (short.chars().collect(), long.chars().collect());
    let longest = x.len().max(y.len());
    let limit = (longest as f32 * SLIP) as usize;
    if x.len().min(y.len()) < 5 || limit == 0 {
        return None;
    }
    let edits = edits_within(&x, &y, limit)?;
    let digits =
        |s: &[char]| -> Vec<char> { s.iter().copied().filter(char::is_ascii_digit).collect() };
    let words: Vec<&str> = long.split(' ').collect();
    let missing = short.split(' ').all(|w| words.contains(&w));
    (!missing && digits(&x) == digits(&y)).then(|| 1. - edits as f32 / longest as f32)
}
/// The edit distance with swaps of neighbours, when it is at most `limit`. Only the
/// cells near the diagonal are looked at, so comparing thousands of names is cheap.
fn edits_within(a: &[char], b: &[char], limit: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > limit {
        return None;
    }
    let far = limit + 1;
    let width = b.len() + 1;
    let mut before = vec![far; width];
    let mut last: Vec<usize> = (0..width).map(|j| j.min(far)).collect();
    let mut row = vec![far; width];
    let mut least_before = 0;
    for i in 1..=a.len() {
        let (from, to) = (i.saturating_sub(limit).max(1), (i + limit).min(b.len()));
        row.fill(far);
        if i <= limit {
            row[0] = i;
        }
        let mut least = row[0];
        for j in from..=to {
            let change = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (last[j] + 1).min(row[j - 1] + 1).min(last[j - 1] + change);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(before[j - 2] + 1);
            }
            row[j] = best.min(far);
            least = least.min(row[j]);
        }
        // A swap reaches back two rows, so one hopeless row is not the end yet.
        if least > limit && least_before >= limit {
            return None;
        }
        least_before = least;
        std::mem::swap(&mut before, &mut last);
        std::mem::swap(&mut last, &mut row);
    }
    Some(last[b.len()]).filter(|d| *d <= limit)
}

fn compare(a: &Profile, b: &Profile) -> Match {
    let mut reasons = Vec::new();
    // The best pair of names, and whether both are the titles themselves.
    let mut name = likeness(&a.title, &b.title);
    let mut common = a.title.is_common() || b.title.is_common();
    let mut by_alias = false;
    if name != Likeness::Same {
        let pairs = a
            .aliases
            .iter()
            .map(|x| (x, &b.title))
            .chain(b.aliases.iter().map(|y| (&a.title, y)))
            .chain(
                a.aliases
                    .iter()
                    .flat_map(|x| b.aliases.iter().map(move |y| (x, y))),
            );
        for (x, y) in pairs {
            let found = likeness(x, y);
            if found == Likeness::Same || (found > name && matches!(found, Likeness::Near(_))) {
                name = found;
                by_alias = true;
                common = x.is_common() || y.is_common();
                if name == Likeness::Same {
                    break;
                }
            }
        }
    }
    let mut confidence = match name {
        Likeness::Same => {
            reasons.push(if by_alias {
                Reason::SameAlias
            } else {
                Reason::SameTitle
            });
            match (by_alias, common) {
                (false, false) => 0.86,
                (false, true) => 0.78,
                (true, false) => 0.82,
                (true, true) => 0.73,
            }
        }
        Likeness::Near(alike) => {
            reasons.push(Reason::SimilarTitle);
            // Enough by itself only for one slip in a long name.
            if common { 0.45 } else { 0.39 + alike * 0.35 }
        }
        Likeness::Longer => {
            reasons.push(Reason::MoreWords);
            0.4
        }
        Likeness::None => 0.,
    };
    if confidence == 0. {
        return Match::default();
    }

    let mut known = false;
    let mut shared = false;
    for (x, y) in a
        .people
        .iter()
        .flat_map(|x| b.people.iter().map(move |y| (x, y)))
    {
        if let Some(same) = x.same(y) {
            known = true;
            shared |= same;
        }
    }
    if shared {
        reasons.push(Reason::SamePeople);
        confidence += match name {
            Likeness::Same => 0.12,
            Likeness::Near(_) => 0.18,
            // Spin-offs are often by the same author, so this proves nothing.
            _ => 0.05,
        };
    } else if known {
        reasons.push(Reason::DifferentPeople);
        confidence *= if by_alias || common { 0.2 } else { 0.32 };
    }
    if a.title.parts != b.title.parts {
        reasons.push(Reason::DifferentPart);
        confidence = confidence.min(0.25);
    }
    if a.editions() != b.editions() {
        reasons.push(Reason::DifferentEdition);
        confidence = confidence.min(0.28);
    }
    let novel = |k| k == ContentKind::Novel;
    if a.kind != ContentKind::Unknown && b.kind != ContentKind::Unknown && a.kind != b.kind {
        reasons.push(Reason::DifferentKind);
        confidence = if novel(a.kind) != novel(b.kind) {
            confidence.min(0.28)
        } else {
            confidence * 0.9
        };
    }
    if let (Some(x), Some(y)) = (a.year, b.year) {
        match (x - y).abs() {
            0 | 1 => {
                reasons.push(Reason::SameYear);
                confidence += 0.03;
            }
            // Translations and new editions come years later.
            2..=7 => {}
            _ => {
                reasons.push(Reason::DifferentYear);
                confidence *= if shared { 0.97 } else { 0.8 };
            }
        }
    }
    if let (Some(x), Some(y)) = (a.chapters, b.chapters) {
        let ratio = f64::from(x.min(y)) / f64::from(x.max(y).max(1));
        if ratio < 0.2 && x.max(y) >= 20 {
            reasons.push(Reason::DifferentLength);
            confidence *= if shared { 0.98 } else { 0.93 };
        }
    }
    reasons.sort_unstable();
    Match {
        confidence: confidence.clamp(0., 1.),
        reasons,
    }
}

/// Compare two titles.
pub fn score(a: &Subject, b: &Subject) -> Match {
    compare(&Profile::new(a), &Profile::new(b))
}

fn pieces(key: &str) -> Vec<[char; 3]> {
    let chars: Vec<char> = key.chars().collect();
    let mut out: Vec<[char; 3]> = chars.windows(3).map(|w| [w[0], w[1], w[2]]).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// One result of one source.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub source: SourceId,
    pub manga: SourceManga,
}
/// Results of several sources that are the same work.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkCandidate {
    /// The name most sources use.
    pub title: String,
    pub items: Vec<Found>,
    /// What sets this edition apart, when its title says so.
    pub editions: Vec<Edition>,
    /// How sure it is that all of these belong together. One item alone is sure.
    pub confidence: f32,
}
impl WorkCandidate {
    pub fn sources(&self) -> usize {
        self.items
            .iter()
            .map(|i| i.source)
            .collect::<HashSet<_>>()
            .len()
    }
    pub fn cover(&self) -> Option<(SourceId, &str)> {
        self.items
            .iter()
            .find_map(|i| Some((i.source, i.manga.cover.as_deref()?)))
    }
    pub fn author(&self) -> Option<&str> {
        self.items
            .iter()
            .find_map(|i| i.manga.author.as_deref().filter(|a| !a.trim().is_empty()))
    }
}

/// Puts results together one at a time, as they arrive.
#[derive(Default)]
pub struct Grouper {
    works: Vec<Group>,
    /// Groups by the spelling of any of their names.
    by_name: HashMap<String, Vec<usize>>,
    /// Every spelling with its group and how many pieces of three letters it has, and
    /// the spellings each piece is in: finds names that are only nearly the same.
    spellings: Vec<(usize, u32)>,
    by_piece: HashMap<[char; 3], Vec<usize>>,
    seen: HashSet<(SourceId, String)>,
}
struct Group {
    work: WorkCandidate,
    members: Vec<Profile>,
    names: HashMap<String, u32>,
}
impl Grouper {
    pub fn add(&mut self, source: SourceId, manga: SourceManga) {
        if manga.title.trim().is_empty() || !self.seen.insert((source, manga.url.clone())) {
            return;
        }
        let profile = Profile::new(&Subject::from(&manga));
        let mut near: Vec<usize> = profile
            .keys()
            .filter_map(|k| self.by_name.get(k))
            .flatten()
            .copied()
            .collect();
        near.sort_unstable();
        near.dedup();
        let mut best = self.fit(&profile, near.into_iter());
        if best.is_none() {
            best = self.fit(&profile, self.nearly(&profile).into_iter());
        }
        let at = match best {
            Some((at, confidence)) => {
                self.works[at].work.confidence = self.works[at].work.confidence.min(confidence);
                at
            }
            None => {
                self.works.push(Group {
                    work: WorkCandidate {
                        title: manga.title.clone(),
                        items: Vec::new(),
                        editions: profile.editions().iter().copied().collect(),
                        confidence: 1.,
                    },
                    members: Vec::new(),
                    names: HashMap::new(),
                });
                self.works.len() - 1
            }
        };
        for key in profile.keys() {
            let groups = self.by_name.entry(key.clone()).or_default();
            if !groups.contains(&at) {
                groups.push(at);
                let pieces = pieces(key);
                for piece in &pieces {
                    self.by_piece
                        .entry(*piece)
                        .or_default()
                        .push(self.spellings.len());
                }
                self.spellings.push((at, pieces.len() as u32));
            }
        }
        let group = &mut self.works[at];
        let count = group.names.entry(manga.title.clone()).or_default();
        *count += 1;
        if *count > group.names.get(&group.work.title).copied().unwrap_or(0) {
            group.work.title.clone_from(&manga.title);
        }
        group.work.items.push(Found { source, manga });
        group.members.push(profile);
    }
    /// Groups with a name that shares enough pieces with one of these: every slip costs
    /// at most four of them.
    fn nearly(&self, profile: &Profile) -> Vec<usize> {
        let mut out = Vec::new();
        for key in profile.keys() {
            let pieces = pieces(key);
            let mut shared: HashMap<usize, u32> = HashMap::new();
            for name in pieces.iter().filter_map(|p| self.by_piece.get(p)).flatten() {
                *shared.entry(*name).or_default() += 1;
            }
            for (name, count) in shared {
                let (group, all) = self.spellings[name];
                let most = all.max(pieces.len() as u32);
                let slips = ((most + 5) as f32 * SLIP) as u32;
                if most - count <= slips * 4 {
                    out.push(group);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
    /// The group this belongs to: like at least one member, and contradicted by none.
    fn fit(&self, profile: &Profile, among: impl Iterator<Item = usize>) -> Option<(usize, f32)> {
        among
            .filter_map(|at| {
                let mut best = 0f32;
                for member in &self.works[at].members {
                    let m = compare(profile, member);
                    let denied = m.reasons.iter().any(|r| {
                        matches!(
                            r,
                            Reason::DifferentPeople
                                | Reason::DifferentPart
                                | Reason::DifferentEdition
                        )
                    });
                    if denied && m.confidence <= AGAINST {
                        return None;
                    }
                    best = best.max(m.confidence);
                }
                (best >= SAME_WORK).then_some((at, best))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
    }
    pub fn len(&self) -> usize {
        self.works.len()
    }
    pub fn is_empty(&self) -> bool {
        self.works.is_empty()
    }
    /// The groups in the order they appeared.
    pub fn works(&self) -> impl Iterator<Item = &WorkCandidate> {
        self.works.iter().map(|g| &g.work)
    }
    /// The groups that answer a query best come first; among equals, those more sources
    /// know.
    pub fn ranked(&self, query: &str) -> Vec<WorkCandidate> {
        let wanted = Name::new(query);
        let mut list: Vec<(f32, usize, &Group)> = self
            .works
            .iter()
            .map(|g| {
                let relevance = g
                    .members
                    .iter()
                    .flat_map(|p| {
                        std::iter::once((&p.title, 1.)).chain(p.aliases.iter().map(|a| (a, 0.95)))
                    })
                    .map(|(name, weight)| relevance(&wanted, name) * weight)
                    .fold(0., f32::max);
                // An exact answer that only one source has still beats a loose one.
                let marked = if g.work.editions.is_empty() { 0. } else { 0.02 };
                ((relevance - marked).max(0.), g.work.sources(), g)
            })
            .collect();
        list.sort_by(|a, b| {
            let step = |r: f32| (r * 20.).round() as i32;
            step(b.0).cmp(&step(a.0)).then(b.1.cmp(&a.1))
        });
        list.into_iter().map(|(_, _, g)| g.work.clone()).collect()
    }
}
fn relevance(wanted: &Name, name: &Name) -> f32 {
    let mut best = 0f32;
    for (q, n) in wanted
        .forms
        .iter()
        .flat_map(|q| name.forms.iter().map(move |n| (q, n)))
    {
        let r = if q == n {
            1.
        } else if n.starts_with(q.as_str()) {
            0.9
        } else if q.split(' ').all(|w| n.split(' ').any(|v| v.starts_with(w))) {
            0.8
        } else if n.contains(q.as_str()) {
            0.7
        } else {
            text::similarity(q, n) * 0.7
        };
        best = best.max(r);
    }
    best
}

/// Put results that are all there already into groups.
pub fn group(results: Vec<(SourceId, SourceManga)>) -> Vec<WorkCandidate> {
    let mut grouper = Grouper::default();
    for (source, manga) in results {
        grouper.add(source, manga);
    }
    grouper.works.into_iter().map(|g| g.work).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// `title|alias|alias @ person, person @ year`
    fn subject(line: &str) -> Subject {
        let mut parts = line.split('@').map(str::trim);
        let mut names = parts
            .next()
            .unwrap_or_default()
            .split('|')
            .map(|s| s.trim().to_owned());
        Subject {
            title: names.next().unwrap_or_default(),
            aliases: names.collect(),
            people: parts
                .next()
                .unwrap_or_default()
                .split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect(),
            year: parts.next().and_then(|y| y.parse().ok()),
            ..Subject::default()
        }
    }

    const SAME: &[(&str, &str)] = &[
        ("Berserk", "Berserk"),
        ("Berserk @ Kentarou Miura", "BERSERK @ Miura Kentaro"),
        ("Fullmetal Alchemist", "Full Metal Alchemist"),
        (
            "Fullmetal Alchemist @ Hiromu Arakawa",
            "Fulmetal Alchemist @ Arakawa Hiromu",
        ),
        ("ナルト", "Naruto"),
        ("Shoujo Kakumei Utena", "Shōjo Kakumei Utena"),
        ("進撃の巨人 | Attack on Titan", "Attack on Titan"),
        (
            "Shingeki no Kyojin | Attack on Titan @ Hajime Isayama",
            "L'attacco dei giganti | Attack on Titan @ Isayama Hajime",
        ),
        (
            "One Piece @ Eiichiro Oda @ 1997",
            "One Piece @ E. Oda @ 1997",
        ),
        ("One Piece @ 尾田栄一郎", "One Piece @ Eiichiro Oda"),
        (
            "Don't Toy With Me, Miss Nagatoro",
            "Dont Toy with Me Miss Nagatoro",
        ),
        ("Solo Leveling [ITA]", "Solo Leveling (EN)"),
        ("Tower of God Part 1", "Tower of God"),
        (
            "Kaiji Part 2 @ Nobuyuki Fukumoto",
            "Kaiji II @ Fukumoto Nobuyuki",
        ),
        ("[Oshi no Ko]", "Oshi no Ko"),
        ("Hunter x Hunter", "HUNTER×HUNTER"),
        (
            "Vagabond @ Takehiko Inoue, Eiji Yoshikawa",
            "Vagabond @ Inoue Takehiko",
        ),
        ("Monster @ Naoki Urasawa", "Monster @ Urasawa Naoki"),
        ("Yotsuba&!", "Yotsuba to! | Yotsuba&!"),
        (
            "Naruto (Official Colored)",
            "Naruto - Digital Colored Comics",
        ),
        (
            "20th Century Boys @ Urasawa",
            "20th Century Boys @ Naoki Urasawa",
        ),
        ("Fullmetal Alchemist", "Fullmetal Alchemits"),
    ];
    const DIFFERENT: &[(&str, &str)] = &[
        // Sequels and seasons.
        ("Kaiji Part 1 @ Fukumoto", "Kaiji Part 2 @ Fukumoto"),
        ("Tower of God", "Tower of God Season 2"),
        (
            "Naruto @ Kishimoto",
            "Boruto: Naruto Next Generations @ Kishimoto",
        ),
        ("Tokyo Ghoul @ Sui Ishida", "Tokyo Ghoul:re @ Sui Ishida"),
        (
            "Dragon Ball @ Akira Toriyama",
            "Dragon Ball Super @ Akira Toriyama",
        ),
        ("Gantz", "Gantz 2"),
        // Spin-offs.
        ("Attack on Titan", "Attack on Titan: Before the Fall"),
        ("Fate/stay night", "Fate/Zero"),
        (
            "The Seven Deadly Sins @ Suzuki Nakaba",
            "The Seven Deadly Sins: Seven Days @ Suzuki Nakaba",
        ),
        ("Overlord", "Overlord: The Undead King Oh!"),
        // Editions.
        ("One Piece", "One Piece (Official Colored)"),
        ("Berserk @ Miura", "Berserk Deluxe Edition @ Miura"),
        ("Solo Leveling", "Solo Leveling (Novel)"),
        ("Bleach", "Bleach (Official)"),
        ("Death Note", "Death Note (Oneshot)"),
        // Fan works.
        ("Naruto", "(Naruto) After the Rain"),
        ("One Piece", "One Piece (Doujinshi)"),
        // Namesakes.
        ("Monster @ Naoki Urasawa", "Monster @ Alan Moore"),
        ("Blood @ Someone Here", "Blood @ Another Person"),
        ("Horizon @ Jeong Ji-Hun", "Horizon @ Rossi Marco"),
        ("Eden @ Hiroki Endo", "EDEN @ Tsuruoka Hachisu"),
        // Only alike.
        ("Blue Lock", "Blue Box"),
        ("Hajime no Ippo", "Hajime no Koe"),
        ("Black Clover", "Black Cat"),
        ("Kimi ni Todoke", "Kimi no Na wa"),
        ("Aoi Hana", "Aoi Hono"),
        ("My Hero Academia", "My Home Academia Girl"),
        ("Area 51", "Area 88"),
        ("Love Story", "Love Stony"),
        ("Akuma no Hana", "Akuma no Hane"),
    ];

    #[test]
    fn labelled_pairs() {
        let mut wrong = Vec::new();
        for (pairs, same) in [(SAME, true), (DIFFERENT, false)] {
            for (a, b) in pairs {
                let m = score(&subject(a), &subject(b));
                if m.is_same() != same {
                    wrong.push(format!("{a} / {b}: {m:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
    #[test]
    fn reasons_explain() {
        let m = score(
            &subject("Kaiji Part 1 @ Fukumoto"),
            &subject("Kaiji Part 2 @ Fukumoto"),
        );
        assert_eq!(
            m.reasons,
            [Reason::SameTitle, Reason::SamePeople, Reason::DifferentPart]
        );
        let m = score(
            &subject("Monster @ Naoki Urasawa"),
            &subject("Monster @ Alan Moore"),
        );
        assert_eq!(m.reasons, [Reason::SameTitle, Reason::DifferentPeople]);
        let long = Subject {
            chapters: Some(300),
            ..subject("Horizon")
        };
        let short = Subject {
            chapters: Some(3),
            ..subject("Horizon")
        };
        assert_eq!(
            score(&long, &short).reasons,
            [Reason::SameTitle, Reason::DifferentLength]
        );
        assert_eq!(
            score(&subject("One Piece"), &subject("Vinland Saga")),
            Match::default()
        );
    }

    fn result(source: i64, title: &str, author: Option<&str>) -> (SourceId, SourceManga) {
        (
            SourceId(source),
            SourceManga {
                url: format!("/{source}/{title}/{author:?}"),
                title: title.into(),
                author: author.map(str::to_owned),
                ..SourceManga::default()
            },
        )
    }
    fn shape(list: &[WorkCandidate]) -> Vec<(String, usize)> {
        let mut out: Vec<_> = list
            .iter()
            .map(|w| (w.title.clone(), w.items.len()))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn groups_whatever_the_order() {
        let results = vec![
            result(1, "Monster", Some("Naoki Urasawa")),
            result(2, "Monster", Some("Urasawa Naoki")),
            result(3, "Monster", Some("Alan Moore")),
            result(1, "Monster (Official)", None),
            result(1, "Naruto", None),
            result(2, "NARUTO", None),
            result(3, "Naruto", None),
            result(4, "ナルト", None),
            result(2, "Naruto (Official Colored)", None),
            result(3, "Naruto Gaiden", None),
        ];
        let expected = [
            ("Monster".to_owned(), 1),
            ("Monster".to_owned(), 2),
            ("Monster (Official)".to_owned(), 1),
            ("Naruto".to_owned(), 4),
            ("Naruto (Official Colored)".to_owned(), 1),
            ("Naruto Gaiden".to_owned(), 1),
        ];
        let mut order = results;
        for _ in 0..order.len() {
            order.rotate_left(1);
            let works = group(order.clone());
            assert_eq!(shape(&works), expected);
        }
        let mut grouper = Grouper::default();
        for (source, manga) in order.clone().into_iter().chain(order) {
            grouper.add(source, manga);
        }
        let ranked = grouper.ranked("naruto");
        assert_eq!(
            (ranked[0].title.as_str(), ranked[0].sources(), ranked.len()),
            ("Naruto", 4, 6)
        );
        assert_eq!(ranked[1].editions, [Edition::Color]);
    }

    #[test]
    fn slips_are_found_among_many() {
        let mut grouper = Grouper::default();
        for (source, title) in [
            (1, "Fullmetal Alchemist"),
            (2, "Fulmetal Alchemist"),
            (3, "Fullmetal Alchemits"),
            (4, "Alchemist Fullmetal"),
        ] {
            let (source, manga) = result(source, title, None);
            grouper.add(source, manga);
        }
        assert!(
            grouper.len() <= 2,
            "{:?}",
            grouper.works().map(|w| &w.title).collect::<Vec<_>>()
        );
        assert!(grouper.works().next().unwrap().items.len() >= 3);
    }

    #[test]
    fn a_long_search_stays_quick() {
        let names: Vec<String> = (0..1500u32)
            .map(|n| {
                let word = |k: u32| {
                    [
                        "silver", "garden", "hunter", "moon", "clock", "river", "paper", "ghost",
                    ][(k % 8) as usize]
                };
                format!("{} {} {} {}", word(n), word(n / 8), word(n / 64), n / 5)
            })
            .collect();
        let start = std::time::Instant::now();
        let works = group(
            names
                .iter()
                .enumerate()
                .map(|(i, n)| result(i as i64 % 40, n, None))
                .collect(),
        );
        assert!(works.len() > 300);
        // Unoptimised code on a busy machine; the real thing takes a fraction of it.
        assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
        println!("{:?}", start.elapsed());
    }

    proptest! {
        #[test]
        fn the_quick_distance_is_the_true_one(a in "[abc]{0,14}", b in "[abc]{0,14}", limit in 0..6usize) {
            let chars = |s: &str| s.chars().collect::<Vec<_>>();
            let truth = text::edit_distance(&a, &b);
            prop_assert_eq!(edits_within(&chars(&a), &chars(&b), limit), (truth <= limit).then_some(truth));
        }
        #[test]
        fn order_of_arguments_does_not_matter(
            a in "[A-Za-zあ-ん ():0-9]{0,24}", b in "[A-Za-zあ-ん ():0-9]{0,24}",
            p in "[A-Z][a-z]{0,6} [A-Z][a-z]{0,6}", q in "[A-Z][a-z]{0,6} [A-Z][a-z]{0,6}", y in 1990..2020i32, z in 1990..2020i32,
        ) {
            let a = Subject { people: vec![p], year: Some(y), ..subject(&a) };
            let b = Subject { people: vec![q], year: Some(z), ..subject(&b) };
            let (x, y) = (score(&a, &b), score(&b, &a));
            prop_assert!((x.confidence - y.confidence).abs() < 1e-5, "{:?} {:?}", x, y);
            prop_assert!((0. ..=1.).contains(&x.confidence));
        }
        #[test]
        fn a_title_is_itself(a in "[a-z]{4,9} [a-z]{4,9}") {
            prop_assert!(score(&subject(&a), &subject(&a)).is_same());
        }
    }
}
