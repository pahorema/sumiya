//! What the public catalogue can add to a title. The reader picks, nothing is written
//! without them.
use crate::{
    anilist::{AniList, Asked, Entry},
    matching::{Match, SAME_WORK, Subject, score},
};
use std::collections::HashMap;
use sumiya_core::{
    Alias, ContentKind, Ctl, LibraryQuery, MangaDetails, MangaId, Publication, Result, text,
};
use sumiya_library::{FieldEdit, Library, MangaField};

/// Entries offered for one title.
const OFFERS: usize = 6;
/// Tags that describe less than this much of a work are left out.
const TAG_RANK: u8 = 70;

#[derive(Clone, Debug, PartialEq)]
pub struct FieldProposal {
    pub now: FieldEdit,
    pub new: FieldEdit,
    /// The title has nothing there, so accepting it loses nothing.
    pub fills: bool,
}
/// One entry of the catalogue that may be this title.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub manga: MangaId,
    pub entry: Entry,
    pub fit: Match,
    /// Only what differs.
    pub fields: Vec<FieldProposal>,
    /// Names the title is not known by yet.
    pub aliases: Vec<Alias>,
}

impl From<&Entry> for Subject {
    fn from(e: &Entry) -> Self {
        let titles = &e.brief.titles;
        let mut names: Vec<String> = [&titles.english, &titles.romaji, &titles.native]
            .into_iter()
            .flatten()
            .chain(&e.synonyms)
            .cloned()
            .collect();
        names.dedup();
        let title = if names.is_empty() {
            String::new()
        } else {
            names.remove(0)
        };
        let mut people: Vec<String> = Vec::new();
        for p in e.authors().into_iter().chain(e.artists()) {
            for name in [
                Some(p),
                e.staff
                    .iter()
                    .find(|s| s.name == p)
                    .and_then(|s| s.native.as_deref()),
            ] {
                people.extend(
                    name.filter(|n| !people.iter().any(|q| q == n))
                        .map(str::to_owned),
                );
            }
        }
        Self {
            title,
            aliases: names,
            people,
            year: e.brief.year,
            chapters: e.chapters,
            kind: e.brief.kind,
        }
    }
}

fn aliases(e: &Entry) -> Vec<Alias> {
    let t = &e.brief.titles;
    let original = match e.brief.kind {
        ContentKind::Manhwa => "ko",
        ContentKind::Manhua => "zh",
        _ => "ja",
    };
    let named = |title: &Option<String>, language: &str| {
        title.clone().map(|title| Alias {
            title,
            language: Some(language.to_owned()),
        })
    };
    let mut out: Vec<Alias> = [
        named(&t.english, "en"),
        named(&t.romaji, &format!("{original}-Latn")),
        named(&t.native, original),
    ]
    .into_iter()
    .flatten()
    .collect();
    for title in &e.synonyms {
        if !out.iter().any(|a| a.title == *title) {
            out.push(Alias {
                title: title.clone(),
                language: None,
            });
        }
    }
    out
}

fn propose(d: &MangaDetails, entry: Entry, fit: Match) -> Proposal {
    let m = &d.manga;
    let join = |names: Vec<&str>| (!names.is_empty()).then(|| names.join(", "));
    let mut genres = entry.genres.clone();
    for tag in entry
        .tags
        .iter()
        .filter(|t| !t.spoiler && t.rank >= TAG_RANK)
    {
        if !genres.iter().any(|g| g.eq_ignore_ascii_case(&tag.name)) {
            genres.push(tag.name.clone());
        }
    }
    let news = vec![
        FieldEdit::Title(entry.brief.titles.best().to_owned()),
        FieldEdit::Author(join(entry.authors())),
        FieldEdit::Artist(join(entry.artists())),
        FieldEdit::Description(entry.description.clone()),
        FieldEdit::Genres(genres),
        FieldEdit::Publication(entry.brief.publication),
        FieldEdit::Kind(entry.brief.kind),
        FieldEdit::Year(entry.brief.year),
    ];
    let blank = |e: &FieldEdit| match e {
        FieldEdit::Title(s) => s.is_empty(),
        FieldEdit::Author(s)
        | FieldEdit::Artist(s)
        | FieldEdit::Description(s)
        | FieldEdit::Language(s)
        | FieldEdit::Publisher(s) => s.is_none(),
        FieldEdit::Genres(g) => g.is_empty(),
        FieldEdit::Publication(p) => *p == Publication::Unknown,
        FieldEdit::Kind(k) => *k == ContentKind::Unknown,
        FieldEdit::Year(y) => y.is_none(),
    };
    let fields = news
        .into_iter()
        .filter(|new| !blank(new))
        .map(|new| {
            let now = FieldEdit::current(m, new.field());
            FieldProposal {
                fills: blank(&now),
                now,
                new,
            }
        })
        .filter(|p| p.now != p.new)
        .collect();
    let known: Vec<String> = std::iter::once(&m.title)
        .chain(d.aliases.iter().map(|a| &a.title))
        .map(|t| text::title_key(t))
        .collect();
    Proposal {
        manga: m.id,
        aliases: aliases(&entry)
            .into_iter()
            .filter(|a| !known.contains(&text::title_key(&a.title)))
            .collect(),
        entry,
        fit,
        fields,
    }
}

/// Cheap to clone.
#[derive(Clone)]
pub struct Enricher {
    library: Library,
    catalogue: AniList,
}
impl Enricher {
    pub fn new(library: Library, catalogue: AniList) -> Self {
        Self { library, catalogue }
    }
    async fn details(&self, id: MangaId, ctl: &Ctl) -> Result<(MangaDetails, Option<i64>)> {
        let library = self.library.clone();
        self.library
            .exec()
            .disk(ctl, move || {
                Ok((library.get(id)?, library.work_links(id)?.0))
            })
            .await
    }

    /// Entries that may be this title, best first. One already linked is the only
    /// answer. Below [`SAME_WORK`] an entry is offered but should not be taken for sure.
    pub async fn propose(&self, id: MangaId, asked: Asked, ctl: &Ctl) -> Result<Vec<Proposal>> {
        let (details, linked) = self.details(id, ctl).await?;
        if let Some(linked) = linked {
            return Ok(vec![self.propose_entry(id, linked, asked, ctl).await?]);
        }
        let subject = Subject::of(&details.manga, &details.aliases, details.counts.total);
        let mut offers: Vec<(Match, Entry)> = Vec::new();
        // The title as the source writes it, then its other names, until one is found.
        for name in std::iter::once(&subject.title)
            .chain(&subject.aliases)
            .take(4)
        {
            let page = self.catalogue.search(name, true, 1, asked, ctl).await?;
            for entry in page.items {
                if !offers.iter().any(|(_, e)| e.brief.id == entry.brief.id) {
                    offers.push((score(&subject, &Subject::from(&entry)), entry));
                }
            }
            if offers.iter().any(|(m, _)| m.confidence >= SAME_WORK) {
                break;
            }
        }
        offers.sort_by(|a, b| {
            b.0.confidence
                .total_cmp(&a.0.confidence)
                .then(b.1.popularity.cmp(&a.1.popularity))
        });
        offers.truncate(OFFERS);
        Ok(offers
            .into_iter()
            .map(|(fit, entry)| propose(&details, entry, fit))
            .collect())
    }
    /// What one entry, picked by the reader, would change.
    pub async fn propose_entry(
        &self,
        id: MangaId,
        entry: i64,
        asked: Asked,
        ctl: &Ctl,
    ) -> Result<Proposal> {
        let (details, _) = self.details(id, ctl).await?;
        let entry = self.catalogue.entry(entry, asked, ctl).await?;
        let subject = Subject::of(&details.manga, &details.aliases, details.counts.total);
        let fit = score(&subject, &Subject::from(&entry));
        Ok(propose(&details, entry, fit))
    }

    /// Take over the accepted fields, and only those, link the title to the entry, and
    /// add the names if wanted. The fields count as the reader's own: a refresh from the
    /// source leaves them alone, and [`Library::reset`] undoes them. Blocks on the disk.
    pub fn apply(&self, proposal: &Proposal, accepted: &[MangaField], names: bool) -> Result<()> {
        let edits: Vec<FieldEdit> = proposal
            .fields
            .iter()
            .filter(|p| accepted.contains(&p.new.field()))
            .map(|p| p.new.clone())
            .collect();
        if !edits.is_empty() {
            self.library.edit(proposal.manga, edits)?;
        }
        if names && !proposal.aliases.is_empty() {
            self.library
                .add_aliases(proposal.manga, &proposal.aliases)?;
        }
        self.library.link_work(
            proposal.manga,
            Some(proposal.entry.brief.id),
            proposal.entry.myanimelist,
        )?;
        Ok(())
    }
}

/// Put the editions of the same work that the library already holds under one work,
/// wherever the reader has not decided otherwise. Returns how many works got editions.
/// Blocks on the disk; meant for the background.
pub fn group_library(library: &Library) -> Result<usize> {
    let titles = library.summaries(&LibraryQuery {
        include_unsaved: true,
        ..LibraryQuery::default()
    })?;
    let mut names = library.all_aliases()?;
    let subjects: Vec<(MangaId, Option<sumiya_core::WorkId>, Subject)> = titles
        .iter()
        .map(|m| {
            let mut s = Subject::from(m);
            s.aliases = names.remove(&m.id).unwrap_or_default();
            (m.id, m.work, s)
        })
        .collect();
    // Only titles that share a spelling are worth a closer look.
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, (_, _, s)) in subjects.iter().enumerate() {
        for name in std::iter::once(&s.title).chain(&s.aliases) {
            for key in crate::names::keys(name) {
                let at = by_name.entry(key).or_default();
                if at.last() != Some(&i) {
                    at.push(i);
                }
            }
        }
    }
    let mut done = vec![false; subjects.len()];
    let mut grouped = 0;
    for i in 0..subjects.len() {
        if done[i] {
            continue;
        }
        let mut members = vec![i];
        let near = std::iter::once(&subjects[i].2.title)
            .chain(&subjects[i].2.aliases)
            .flat_map(|n| crate::names::keys(n));
        let mut near: Vec<usize> = near
            .filter_map(|k| by_name.get(&k))
            .flatten()
            .copied()
            .filter(|j| *j > i)
            .collect();
        near.sort_unstable();
        near.dedup();
        for j in near {
            // Everyone has to agree with everyone, so one vague title cannot join two
            // different works.
            if !done[j]
                && members
                    .iter()
                    .all(|m| score(&subjects[*m].2, &subjects[j].2).is_same())
            {
                members.push(j);
                done[j] = true;
            }
        }
        let first = subjects[i].1;
        if members.len() > 1 && (first.is_none() || members.iter().any(|m| subjects[*m].1 != first))
        {
            let ids: Vec<MangaId> = members.iter().map(|m| subjects[*m].0).collect();
            grouped += usize::from(library.group_editions(&ids, false)?.is_some());
        }
    }
    Ok(grouped)
}
