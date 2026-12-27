//! What narrows a shelf: conditions picked one by one, and the panel they are picked in.
use super::LibraryScreen;
use crate::{Ui, kit::*};
use rune::TextEdit;
use std::collections::{HashMap, HashSet};
use sumiya_core::{
    ContentKind, Publication, ReadingState, Rule, RuleField, RuleOp, RuleValue, text::fold,
};
use sumiya_i18n::{Named, language_name, number, t, t_args};
use sumiya_library::{Facet, Facets};
use sumiya_services::lists::Shelves;

/// One condition. Several about the same thing widen each other, about different
/// things they narrow.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub field: RuleField,
    pub op: RuleOp,
    pub value: RuleValue,
    /// What the reader calls the value.
    pub label: String,
    pub exclude: bool,
}
impl Pick {
    pub fn new(
        field: RuleField,
        op: RuleOp,
        value: impl Into<RuleValue>,
        label: impl Into<String>,
    ) -> Self {
        Self {
            field,
            op,
            value: value.into(),
            label: label.into(),
            exclude: false,
        }
    }
    fn same(&self, other: &Self) -> bool {
        self.field == other.field && self.op == other.op && self.value == other.value
    }
    fn rule(&self) -> Rule {
        let rule = Rule::is(self.field, self.op, self.value.clone());
        if self.exclude {
            Rule::Not(Box::new(rule))
        } else {
            rule
        }
    }
    /// What the chip says.
    pub fn caption(&self) -> String {
        if self.exclude {
            t_args("filter-without", &[("name", &self.label)])
        } else {
            self.label.clone()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filters {
    pub picks: Vec<Pick>,
    /// Genres, tags and categories have to be all there, not just one of them.
    pub every: bool,
}
impl Filters {
    pub fn is_empty(&self) -> bool {
        self.picks.is_empty()
    }
    pub fn clear(&mut self) {
        self.picks.clear();
    }
    /// Included, excluded, or neither.
    pub fn state(&self, pick: &Pick) -> Option<bool> {
        self.picks.iter().find(|p| p.same(pick)).map(|p| !p.exclude)
    }
    /// Off, wanted, unwanted, off again.
    pub fn cycle(&mut self, pick: Pick) {
        match self.picks.iter().position(|p| p.same(&pick)) {
            None => self.picks.push(pick),
            Some(i) if self.picks[i].exclude => {
                self.picks.remove(i);
            }
            Some(i) => self.picks[i].exclude = true,
        }
    }
    /// A bound on a number: replaces the one of the same kind.
    pub fn bound(&mut self, field: RuleField, op: RuleOp, pick: Option<Pick>) {
        self.picks.retain(|p| p.field != field || p.op != op);
        self.picks.extend(pick);
    }
    pub fn number(&self, field: RuleField, op: RuleOp) -> Option<f64> {
        self.picks
            .iter()
            .find(|p| p.field == field && p.op == op)
            .and_then(|p| match p.value {
                RuleValue::Number(n) => Some(n),
                _ => None,
            })
    }
    pub fn remove(&mut self, i: usize) {
        if i < self.picks.len() {
            self.picks.remove(i);
        }
    }

    pub fn rule(&self) -> Option<Rule> {
        let mut parts: Vec<Rule> = Vec::new();
        let mut done: Vec<RuleField> = Vec::new();
        for pick in &self.picks {
            if pick.exclude {
                parts.push(pick.rule());
                continue;
            }
            if done.contains(&pick.field) {
                continue;
            }
            done.push(pick.field);
            let mut same: Vec<Rule> = self
                .picks
                .iter()
                .filter(|p| p.field == pick.field && !p.exclude)
                .map(Pick::rule)
                .collect();
            let several = matches!(
                pick.field,
                RuleField::Genre | RuleField::Tag | RuleField::Category
            );
            let bound = matches!(pick.op, RuleOp::AtLeast | RuleOp::AtMost);
            if same.len() == 1 || bound || (several && self.every) {
                parts.append(&mut same);
            } else {
                parts.push(Rule::Any(same));
            }
        }
        match parts.len() {
            0 => None,
            1 => parts.pop(),
            _ => Some(Rule::All(parts)),
        }
    }
}

/// The parts of the panel, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    State,
    Category,
    Tag,
    Genre,
    Rating,
    Year,
    Language,
    Source,
    Publication,
    Kind,
    Author,
    Artist,
    Scanlator,
}
const PARTS: [(Part, RuleField); 13] = [
    (Part::State, RuleField::State),
    (Part::Category, RuleField::Category),
    (Part::Tag, RuleField::Tag),
    (Part::Genre, RuleField::Genre),
    (Part::Rating, RuleField::Rating),
    (Part::Year, RuleField::Year),
    (Part::Language, RuleField::Language),
    (Part::Source, RuleField::Source),
    (Part::Publication, RuleField::Publication),
    (Part::Kind, RuleField::Kind),
    (Part::Author, RuleField::Author),
    (Part::Artist, RuleField::Artist),
    (Part::Scanlator, RuleField::Scanlator),
];
/// Choices shown before asking for more.
const FEW: usize = 7;
const MORE: usize = 60;

struct Choice {
    pick: Pick,
    count: u32,
}

/// The panel and what it offers.
#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pub search: TextEdit,
    choices: HashMap<Part, Vec<Choice>>,
    years: Vec<i32>,
    shut: HashSet<Part>,
    /// How many choices of a part are shown, where not the usual few.
    shown: HashMap<Part, usize>,
}

fn quick() -> Vec<Pick> {
    use RuleOp::AtLeast;
    vec![
        Pick::new(RuleField::Unread, AtLeast, 1, t("filter-unread")),
        Pick::new(RuleField::Saved, AtLeast, 1, t("filter-saved")),
        Pick::new(RuleField::Bookmarks, AtLeast, 1, t("filter-bookmarked")),
        Pick::new(RuleField::Pinned, RuleOp::Is, true, t("filter-pinned")),
        Pick::new(RuleField::Local, RuleOp::Is, true, t("filter-local")),
    ]
}
/// A condition on a code: zero, "not known", is how rules say empty.
fn code(field: RuleField, value: &str, label: String) -> Pick {
    match value.parse::<i64>() {
        Ok(0) => Pick::new(field, RuleOp::Empty, true, label),
        Ok(n) => Pick::new(field, RuleOp::Is, n, label),
        Err(_) => Pick::new(field, RuleOp::Is, value, label),
    }
}
/// The condition for one value of a field, as the panel makes it.
pub fn pick_of(field: RuleField, value: &str, label: Option<&str>) -> Pick {
    let as_code = || value.parse::<i64>().unwrap_or_default();
    match field {
        RuleField::State => code(
            field,
            value,
            ReadingState::from_code(as_code()).name().into_owned(),
        ),
        RuleField::Publication => code(
            field,
            value,
            Publication::from_code(as_code()).name().into_owned(),
        ),
        RuleField::Kind => code(
            field,
            value,
            ContentKind::from_code(as_code()).name().into_owned(),
        ),
        RuleField::Language => Pick::new(field, RuleOp::Is, value, language_name(value)),
        RuleField::Source if value == "0" => {
            Pick::new(RuleField::Local, RuleOp::Is, true, t("filter-local"))
        }
        RuleField::Year => Pick::new(
            field,
            RuleOp::Is,
            f64::from(value.parse::<i32>().unwrap_or_default()),
            value,
        ),
        _ => Pick::new(
            field,
            RuleOp::Is,
            value,
            label.filter(|l| !l.is_empty()).unwrap_or(value),
        ),
    }
}

impl Panel {
    pub fn fill(&mut self, facets: Facets, shelves: &Shelves) {
        let from = |field: RuleField, list: Vec<Facet>| -> Vec<Choice> {
            list.into_iter()
                .map(|f| Choice {
                    pick: pick_of(field, &f.value, Some(&f.label)),
                    count: f.count,
                })
                .collect()
        };
        self.years = facets
            .years
            .iter()
            .filter_map(|f| f.value.parse().ok())
            .collect();
        self.choices = [
            (Part::State, from(RuleField::State, facets.states)),
            (Part::Genre, from(RuleField::Genre, facets.genres)),
            (Part::Language, from(RuleField::Language, facets.languages)),
            (Part::Source, from(RuleField::Source, facets.sources)),
            (
                Part::Publication,
                from(RuleField::Publication, facets.publications),
            ),
            (Part::Kind, from(RuleField::Kind, facets.kinds)),
            (Part::Author, from(RuleField::Author, facets.authors)),
            (Part::Artist, from(RuleField::Artist, facets.artists)),
            (
                Part::Scanlator,
                from(RuleField::Scanlator, facets.scanlators),
            ),
        ]
        .into();
        let named = |field: RuleField, name: &str, count: u32| Choice {
            pick: pick_of(field, name, None),
            count,
        };
        self.choices.insert(
            Part::Category,
            shelves
                .categories
                .iter()
                .map(|c| named(RuleField::Category, &c.name, c.count))
                .collect(),
        );
        self.choices.insert(
            Part::Tag,
            shelves
                .tags
                .iter()
                .map(|g| named(RuleField::Tag, &g.name, g.count))
                .collect(),
        );
    }

    pub fn view(&self, filters: &Filters, width: f32, kept: u32) -> El {
        let c = p();
        let needle = fold(self.search.text.trim());
        let mut list = col().w_full().px(16.).pb(24.);
        let quick: Vec<El> = quick()
            .into_iter()
            .filter(|pick| needle.is_empty() || fold(&pick.label).contains(&needle))
            .map(|pick| toggle(filters.state(&pick), pick))
            .collect();
        let mut found = !quick.is_empty();
        if found {
            list = list.child(
                row()
                    .w_full()
                    .gaps(6., 6.)
                    .flex_wrap()
                    .pt(4.)
                    .pb(8.)
                    .children(quick),
            );
        }
        for (part, field) in PARTS {
            let section = match part {
                Part::Rating if needle.is_empty() => Some(self.rating(filters)),
                Part::Year if needle.is_empty() && self.years.len() > 1 => Some(self.year(filters)),
                Part::Rating | Part::Year => None,
                _ => self.choices(part, filters, &needle, kept),
            };
            let Some(section) = section else { continue };
            found = true;
            let shut = needle.is_empty() && self.shut.contains(&part);
            let on = filters.picks.iter().filter(|p| p.field == field).count();
            list = list.child(heading(part, field, shut, on, !needle.is_empty()));
            if !shut {
                list = list.child(section);
            }
        }
        if !found && !needle.is_empty() {
            list = list.child(label(t("empty-search"), body(13., 480.), c.ink3).py(16.));
        }
        col()
            .key("filters")
            .role("region")
            .label(t("filters"))
            .w(width)
            .h_full()
            .fill(if frame().mobile { c.surface } else { c.bg })
            .border_sides([0., 0., 0., touch(1., 0.)], c.line)
            .child(
                row()
                    .w_full()
                    .pl(16.)
                    .pr(10.)
                    .py(10.)
                    .gap(6.)
                    .center_y()
                    .child(field_with_keys(
                        Field {
                            key: "filter-search",
                            glyph: Some(&icons::SEARCH),
                            hint: t("filter-search"),
                            edit: &self.search,
                        },
                        |ui, e, tx| {
                            if e.key != rune::Key::Escape {
                                return false;
                            }
                            ui.with::<LibraryScreen, _>(|s, _| {
                                if s.panel.search.text.is_empty() {
                                    s.panel.open = false;
                                    tx.focus("filters-toggle", true);
                                } else {
                                    s.panel.search = TextEdit::new("");
                                    tx.scroll_to_instant("filter-list", 0., 0.);
                                }
                            });
                            true
                        },
                        |ui: &mut Ui| ui.edit::<LibraryScreen>(|s| &mut s.panel.search),
                        |_, tx| tx.scroll_to_instant("filter-list", 0., 0.),
                        |_, _| {},
                    ))
                    .children((!frame().mobile).then(|| {
                        tool("filters-close", &icons::CLOSE, t("close"), |ui, tx| {
                            ui.with::<LibraryScreen, _>(|s, _| s.panel.open = false);
                            tx.focus("filters-toggle", true);
                        })
                    })),
            )
            .child(scroller("filter-list", list))
    }

    fn choices(&self, part: Part, filters: &Filters, needle: &str, kept: u32) -> Option<El> {
        let c = p();
        let all = self.choices.get(&part)?;
        let fits =
            |choice: &&Choice| needle.is_empty() || fold(&choice.pick.label).contains(needle);
        // One known genre or author still narrows a shelf when other titles lack it.
        if let [only] = all.as_slice()
            && needle.is_empty()
            && only.count == kept
            && !matches!(part, Part::Category | Part::Tag)
            && filters.state(&only.pick).is_none()
        {
            return None;
        }
        let limit = self.shown.get(&part).copied().unwrap_or(FEW);
        let mut list = col().w_full();
        let mut shown = 0;
        let mut total = 0;
        for choice in all.iter().filter(fits) {
            total += 1;
            let state = filters.state(&choice.pick);
            // What is in use is never hidden behind "more".
            if shown >= limit && state.is_none() {
                continue;
            }
            shown += 1;
            list = list.child(line_of(part, choice, state));
        }
        if total == 0 {
            return None;
        }
        if matches!(part, Part::Genre | Part::Tag | Part::Category)
            && filters
                .picks
                .iter()
                .filter(|p| p.field == PARTS[part as usize].1 && !p.exclude)
                .count()
                > 1
        {
            let every = filters.every;
            list = list.child(
                row()
                    .w_full()
                    .h(34.)
                    .px(6.)
                    .gap(10.)
                    .center_y()
                    .child(
                        label(t("filter-every"), body(12.5, 500.), c.ink2)
                            .grow(1.)
                            .shrink()
                            .truncate(),
                    )
                    .child(switch(
                        format!("every-{part:?}"),
                        t("filter-every"),
                        every,
                        move |ui, on| {
                            ui.with::<LibraryScreen, _>(|s, ui| s.narrow(ui, |f| f.every = on));
                        },
                    )),
            );
        }
        if shown < total {
            let next = limit + MORE;
            list = list.child(
                row()
                    .key(format!("more-{part:?}"))
                    .role("button")
                    .label(t("more"))
                    .focusable(true)
                    .h(28.)
                    .px(6.)
                    .center_y()
                    .self_start()
                    .radius(3.)
                    .hover(c.hover)
                    .cursor(Cursor::Pointer)
                    .child(label(
                        t_args("filter-more", &[("count", &number((total - shown) as f64))]),
                        body(12., 560.),
                        c.accent_ink,
                    ))
                    .on_press(move |ui: &mut Ui| {
                        ui.with::<LibraryScreen, _>(|s, _| s.panel.shown.insert(part, next));
                    }),
            );
        }
        Some(list.pb(6.))
    }

    fn rating(&self, filters: &Filters) -> El {
        let least = filters.number(RuleField::Rating, RuleOp::AtLeast);
        row().w_full().px(4.).pb(10.).child(stars(
            "filter-rating",
            least.map(|n| n as u8),
            |ui, value| {
                ui.with::<LibraryScreen, _>(|s, ui| {
                    s.narrow(ui, |f| {
                        let pick = value.map(|v| {
                            let stars = number(f64::from(v) / 20.);
                            let label = t_args("filter-rating-from", &[("stars", &stars)]);
                            Pick::new(RuleField::Rating, RuleOp::AtLeast, f64::from(v), label)
                        });
                        f.bound(RuleField::Rating, RuleOp::AtLeast, pick);
                    });
                });
            },
        ))
    }
    fn year(&self, filters: &Filters) -> El {
        let (Some(&newest), Some(&oldest)) = (self.years.first(), self.years.last()) else {
            return el();
        };
        let from = filters
            .number(RuleField::Year, RuleOp::AtLeast)
            .map_or(oldest, |n| n as i32);
        let to = filters
            .number(RuleField::Year, RuleOp::AtMost)
            .map_or(newest, |n| n as i32);
        let step = |key: &'static str,
                    title: &'static str,
                    value: i32,
                    low: i32,
                    high: i32,
                    op: RuleOp| {
            let set = move |ui: &mut Ui, year: i32| {
                ui.with::<LibraryScreen, _>(|s, ui| {
                    s.narrow(ui, |f| {
                        let end = if op == RuleOp::AtLeast {
                            year <= oldest
                        } else {
                            year >= newest
                        };
                        let label = t_args(title, &[("year", &year.to_string())]);
                        let pick = (!end).then(|| Pick::new(RuleField::Year, op, year, label));
                        f.bound(RuleField::Year, op, pick);
                    });
                });
            };
            stepper(
                key,
                t_args(title, &[("year", "")]).trim().to_owned(),
                value.to_string(),
                (value > low).then_some(move |ui: &mut Ui| set(ui, value - 1)),
                (value < high).then_some(move |ui: &mut Ui| set(ui, value + 1)),
            )
        };
        let first = step(
            "year-from",
            "filter-year-from",
            from,
            oldest,
            to,
            RuleOp::AtLeast,
        );
        let last = step(
            "year-to",
            "filter-year-to",
            to,
            from,
            newest,
            RuleOp::AtMost,
        );
        if frame().text > 1.3 {
            let bound = |title: &str, control| {
                row()
                    .w_full()
                    .center_y()
                    .gap(8.)
                    .child(
                        label(
                            t_args(title, &[("year", "")]).trim().to_owned(),
                            body(12., 500.),
                            p().ink2,
                        )
                        .grow(1.)
                        .shrink()
                        .truncate(),
                    )
                    .child(control)
            };
            return col()
                .w_full()
                .px(4.)
                .pb(10.)
                .gap(6.)
                .child(bound("filter-year-from", first))
                .child(bound("filter-year-to", last));
        }
        row()
            .w_full()
            .px(4.)
            .pb(10.)
            .gap(8.)
            .center_y()
            .child(first)
            .child(label("–", body(13., 500.), p().ink3))
            .child(last)
    }
}

fn heading(part: Part, field: RuleField, shut: bool, on: usize, searching: bool) -> El {
    let c = p();
    let title = match part {
        Part::Rating => t("rating"),
        Part::Year => t("rule-field-year"),
        _ => field.name(),
    };
    let mut head = row()
        .key(format!("part-{part:?}"))
        .label(title.clone())
        .w_full()
        .h(touch(36., 48.))
        .mt(4.)
        .gap(8.)
        .center_y()
        .border_sides([1., 0., 0., 0.], c.line)
        .child(
            label(title, display(15., 620.), c.ink)
                .grow(1.)
                .shrink()
                .truncate(),
        );
    if on > 0 {
        head = head.child(label(number(on as f64), figures(12.5, 600.), c.accent_ink));
    }
    if searching {
        // Matches are always expanded, without changing the saved fold state.
        return head.role("heading").level(2);
    }
    head.role("button")
        .expanded(!shut)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .child(
            icon(&icons::DOWN, 14.)
                .color(c.ink3)
                .icon_rotation(if shut {
                    -std::f32::consts::FRAC_PI_2
                } else {
                    0.
                }),
        )
        .on_press(move |ui: &mut Ui| {
            ui.with::<LibraryScreen, _>(|s, _| {
                if !s.panel.shut.remove(&part) {
                    s.panel.shut.insert(part);
                }
            });
        })
}
fn mark(state: Option<bool>) -> El {
    let c = p();
    row()
        .size(16., 16.)
        .center()
        .radius(3.)
        .fill(match state {
            Some(true) => c.accent,
            _ => Color::TRANSPARENT,
        })
        .border(
            1.5,
            match state {
                Some(true) => c.accent,
                Some(false) => c.danger,
                None => c.line_strong,
            },
        )
        .child(match state {
            Some(true) => icon(&icons::CHECK, 12.).color(c.on_accent),
            Some(false) => icon(&icons::MINUS, 12.).color(c.danger),
            None => el(),
        })
        .a11y_hidden()
}
fn line_of(part: Part, choice: &Choice, state: Option<bool>) -> El {
    let c = p();
    let pick = choice.pick.clone();
    let name = if pick.field == RuleField::Local {
        t("sources-local").into_owned()
    } else {
        pick.label.clone()
    };
    let line = row()
        .key(format!("choice-{part:?}-{name}"))
        .role("checkbox");
    let line = if state == Some(false) {
        let excluded = t_args("filter-without", &[("name", &name)]);
        line.label(format!("{excluded}, {}", choice.count))
            .checked_mixed()
    } else {
        line.label(format!("{name}, {}", choice.count))
            .checked(state == Some(true))
    };
    line.focusable(true)
        .w_full()
        .h((touch(28., 44.) * frame().text).round())
        .px(6.)
        .gap(9.)
        .center_y()
        .radius(3.)
        .hover(c.hover)
        .cursor(Cursor::Pointer)
        .child(mark(state))
        .child(
            label(
                name,
                body(12.5, if state.is_some() { 600. } else { 480. }),
                if state.is_some() { c.ink } else { c.ink2 },
            )
            .grow(1.)
            .shrink()
            .truncate(),
        )
        .child(label(
            number(f64::from(choice.count)),
            figures(12.5, 500.),
            c.ink3,
        ))
        .on_press(move |ui: &mut Ui| {
            let pick = pick.clone();
            ui.with::<LibraryScreen, _>(|s, ui| s.narrow(ui, |f| f.cycle(pick)));
        })
}
fn toggle(state: Option<bool>, pick: Pick) -> El {
    let c = p();
    let out = state == Some(false);
    let shown = Pick {
        exclude: out,
        ..pick.clone()
    };
    let face = chip(
        format!("quick-{:?}", pick.field),
        shown.caption(),
        state == Some(true),
        {
            let pick = pick.clone();
            move |ui, _| {
                let pick = pick.clone();
                ui.with::<LibraryScreen, _>(|s, ui| s.narrow(ui, |f| f.cycle(pick)));
            }
        },
    );
    if out { face.border(1., c.danger) } else { face }
}

/// The conditions in force, each with the way to take it away.
pub fn chips(filters: &Filters) -> Vec<El> {
    let c = p();
    filters
        .picks
        .iter()
        .enumerate()
        .map(|(i, pick)| {
            let caption = pick.caption();
            row()
                .key(format!("active-{i}"))
                .role("button")
                .label(t_args("filter-remove", &[("name", &caption)]))
                .help(t_args("filter-remove", &[("name", &caption)]))
                .focusable(true)
                .h((26. * frame().text).round())
                .pl(9.)
                .pr(6.)
                .gap(6.)
                .center_y()
                .radius(3.)
                .fill(c.accent_soft)
                .hover(c.hover)
                .cursor(Cursor::Pointer)
                .child(
                    label(caption, body(12., 580.), c.accent_ink)
                        .nowrap()
                        .max_w(220.)
                        .truncate(),
                )
                .child(icon(&icons::CLOSE, 11.).color(c.accent_ink).opacity(0.8))
                .on_press(move |ui: &mut Ui| {
                    ui.with::<LibraryScreen, _>(|s, ui| s.narrow(ui, |f| f.remove(i)));
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn genre(name: &str) -> Pick {
        pick_of(RuleField::Genre, name, None)
    }
    #[test]
    fn a_press_wants_a_second_excludes_a_third_forgets() {
        let mut f = Filters::default();
        f.cycle(genre("Horror"));
        assert_eq!(f.state(&genre("Horror")), Some(true));
        assert_eq!(
            f.rule(),
            Some(Rule::is(RuleField::Genre, RuleOp::Is, "Horror"))
        );
        f.cycle(genre("Horror"));
        assert_eq!(f.state(&genre("Horror")), Some(false));
        assert_eq!(
            f.rule(),
            Some(Rule::Not(Box::new(Rule::is(
                RuleField::Genre,
                RuleOp::Is,
                "Horror"
            ))))
        );
        f.cycle(genre("Horror"));
        assert!(f.is_empty() && f.rule().is_none());
    }
    #[test]
    fn values_of_one_field_widen_and_fields_narrow() {
        let mut f = Filters::default();
        f.cycle(genre("Horror"));
        f.cycle(genre("Drama"));
        f.cycle(pick_of(RuleField::State, "2", None));
        f.cycle(pick_of(RuleField::State, "0", None));
        let is = |g: &str| Rule::is(RuleField::Genre, RuleOp::Is, g);
        let state = Rule::Any(vec![
            Rule::is(RuleField::State, RuleOp::Is, 2i64),
            Rule::is(RuleField::State, RuleOp::Empty, true),
        ]);
        assert_eq!(
            f.rule(),
            Some(Rule::All(vec![
                Rule::Any(vec![is("Horror"), is("Drama")]),
                state.clone()
            ]))
        );
        f.every = true;
        assert_eq!(
            f.rule(),
            Some(Rule::All(vec![is("Horror"), is("Drama"), state]))
        );
    }
    #[test]
    fn bounds_replace_each_other() {
        let mut f = Filters::default();
        let from = |y: i32| Some(Pick::new(RuleField::Year, RuleOp::AtLeast, y, ""));
        f.bound(RuleField::Year, RuleOp::AtLeast, from(1999));
        f.bound(RuleField::Year, RuleOp::AtLeast, from(2004));
        f.bound(
            RuleField::Year,
            RuleOp::AtMost,
            Some(Pick::new(RuleField::Year, RuleOp::AtMost, 2010, "")),
        );
        assert_eq!(f.number(RuleField::Year, RuleOp::AtLeast), Some(2004.));
        assert_eq!(
            f.rule(),
            Some(Rule::All(vec![
                Rule::is(RuleField::Year, RuleOp::AtLeast, 2004),
                Rule::is(RuleField::Year, RuleOp::AtMost, 2010),
            ]))
        );
        f.bound(RuleField::Year, RuleOp::AtLeast, None);
        f.bound(RuleField::Year, RuleOp::AtMost, None);
        assert!(f.is_empty());
    }
    #[test]
    fn a_single_genre_can_filter_titles_without_genres() {
        let _turn = crate::speak("en");
        let mut panel = Panel::default();
        panel.fill(
            Facets {
                genres: vec![Facet {
                    value: "Drama".into(),
                    label: "Drama".into(),
                    count: 2,
                }],
                ..Facets::default()
            },
            &Shelves::default(),
        );
        let mut filters = Filters::default();
        assert!(panel.choices(Part::Genre, &filters, "", 3).is_some());
        assert!(panel.choices(Part::Genre, &filters, "", 2).is_none());
        filters.cycle(genre("Drama"));
        assert!(panel.choices(Part::Genre, &filters, "", 2).is_some());
    }

    #[test]
    fn a_quick_filter_match_is_not_an_empty_search() {
        let _turn = crate::speak("en");
        let dir = tempfile::tempdir().unwrap();
        let app = sumiya_services::App::open(sumiya_core::Paths::single(dir.path())).unwrap();
        app.change_settings(|s| {
            s.language = "en".into();
            s.appearance.motion = sumiya_core::Motion::Reduced;
        });
        let mut ui = Ui::new(app.clone(), crate::Route::Library, true);
        ui.with::<LibraryScreen, _>(|s, _| {
            s.panel.open = true;
            s.panel.search = TextEdit::new("unread");
        });
        let mut window = rune::Runtime::new(
            ui,
            crate::shell::view,
            (640., 480.),
            rune::Env::new(true, 1.),
        );
        window.frame(1. / 60.);
        let elements = window.elements();
        app.shutdown();
        let says = |key| {
            let text = t(key);
            elements
                .iter()
                .any(|e| e.text.as_deref() == Some(text.as_ref()))
        };
        assert!(says("filter-unread"));
        assert!(!says("empty-search"));
    }

    #[test]
    fn the_order_of_the_parts_is_their_index() {
        for (i, (part, _)) in PARTS.iter().enumerate() {
            assert_eq!(*part as usize, i);
        }
    }
}
