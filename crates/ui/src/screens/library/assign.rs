//! Putting titles into categories, tags and collections: a list with ticks, where typing
//! narrows and typing something new creates it.
use super::act;
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, dialog, dialog_scroll},
};
use rune::TextEdit;
use sumiya_core::{CollectionId, MangaId, TagId, text::fold};
use sumiya_i18n::{number, t, t_args};
use sumiya_services::{Change, lists::Selected};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Category,
    Tag,
    Collection,
}
#[derive(Clone, Debug, PartialEq)]
enum Target {
    Category(String),
    Tag(TagId),
    Collection(CollectionId),
}
/// A group and how many of the titles are in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub key: String,
    pub name: String,
    pub color: Option<u32>,
    pub inside: usize,
    /// Titles in the whole library.
    pub count: u32,
    target: Target,
}
impl Choice {
    pub fn change(&self, member: bool) -> Change {
        match &self.target {
            Target::Category(name) => Change::Category(name.clone(), member),
            Target::Tag(id) => Change::Tag(*id, member),
            Target::Collection(id) => Change::Collection(*id, member),
        }
    }
}
impl Kind {
    /// Key, name and glyph of the entry in a menu.
    pub fn names(self) -> (&'static str, Cow<'static, str>, &'static Icon) {
        match self {
            Self::Category => ("title-category", t("group-category"), &icons::LIBRARY),
            Self::Tag => ("title-tag", t("group-tag"), &icons::TAG),
            Self::Collection => (
                "title-collection",
                t("rule-field-collection"),
                &icons::SHELVES,
            ),
        }
    }
    pub fn options(self, facts: &Selected) -> Vec<Choice> {
        let having = |has: &dyn Fn(&sumiya_core::MangaSummary) -> bool| {
            facts.titles.iter().filter(|m| has(m)).count()
        };
        match self {
            Self::Category => facts
                .shelves
                .categories
                .iter()
                .map(|c| Choice {
                    key: c.name.clone(),
                    name: c.name.clone(),
                    color: None,
                    inside: having(&|m| m.categories.contains(&c.name)),
                    count: c.count,
                    target: Target::Category(c.name.clone()),
                })
                .collect(),
            Self::Tag => facts
                .shelves
                .tags
                .iter()
                .map(|g| Choice {
                    key: g.id.to_string(),
                    name: g.name.clone(),
                    color: g.color,
                    inside: having(&|m| m.tags.contains(&g.name)),
                    count: g.count,
                    target: Target::Tag(g.id),
                })
                .collect(),
            Self::Collection => facts
                .shelves
                .collections
                .iter()
                .filter(|c| c.rule.is_none())
                .map(|c| Choice {
                    key: c.id.to_string(),
                    name: c.name.clone(),
                    color: None,
                    inside: facts.collected.get(&c.id).map_or(0, |n| *n as usize),
                    count: c.count,
                    target: Target::Collection(c.id),
                })
                .collect(),
        }
    }
}

pub struct Assign {
    ids: Vec<MangaId>,
    kind: Kind,
    field: TextEdit,
    facts: Option<Selected>,
    creating: bool,
}
impl Assign {
    pub fn open(ui: &mut Ui, tx: &mut Tx, ids: Vec<MangaId>, kind: Kind) {
        ui.overlays().show(Self {
            ids: ids.clone(),
            kind,
            field: TextEdit::new(""),
            facts: None,
            creating: false,
        });
        tx.focus_when_shown("assign-field", false);
        refresh(ui, ids);
    }
    fn choices(&self) -> Vec<Choice> {
        let needle = fold(self.field.text.trim());
        self.facts
            .as_ref()
            .map(|facts| self.kind.options(facts))
            .unwrap_or_default()
            .into_iter()
            .filter(|c| needle.is_empty() || fold(&c.name).contains(&needle))
            .collect()
    }
    /// What was typed, when nothing is called like that yet.
    fn fresh(&self) -> Option<String> {
        let name = self.field.text.trim();
        let taken = |c: &Choice| fold(&c.name) == fold(name);
        (!name.is_empty() && self.facts.is_some() && !self.choices().iter().any(taken))
            .then(|| name.to_owned())
    }
}
fn refresh(ui: &mut Ui, ids: Vec<MangaId>) {
    let app = ui.app.clone();
    let targets = ids.clone();
    ui.act(
        async move { app.selected(ids).await },
        move |ui, facts, _| {
            if let Some(d) = ui.overlays().dialog_mut::<Assign>()
                && d.ids == targets
            {
                d.facts = Some(facts);
            }
        },
    );
}
fn apply(ui: &mut Ui, what: Change) {
    let Some(d) = ui.overlays().dialog_mut::<Assign>() else {
        return;
    };
    let ids = d.ids.clone();
    let app = ui.app.clone();
    ui.act(
        async move {
            app.change_titles(ids.clone(), what).await?;
            Ok(ids)
        },
        |ui, ids, _| refresh(ui, ids),
    );
}
fn create(ui: &mut Ui) {
    let Some(d) = ui.overlays().dialog_mut::<Assign>() else {
        return;
    };
    if d.creating {
        return;
    }
    let Some(name) = d.fresh() else {
        // Return on a name that exists puts the titles there.
        if let [one] = d.choices().as_slice() {
            let what = one.change(one.inside < d.ids.len());
            d.field = TextEdit::new("");
            apply(ui, what);
        }
        return;
    };
    let (ids, kind) = (d.ids.clone(), d.kind);
    d.creating = true;
    let targets = ids.clone();
    let created = name.clone();
    let color = act::TAG_COLORS
        [d.facts.as_ref().map_or(0, |f| f.shelves.tags.len()) % act::TAG_COLORS.len()];
    let app = ui.app.clone();
    ui.work(
        &sumiya_core::CancellationToken::new(),
        async move {
            let what = app
                .query(move |library| {
                    Ok(match kind {
                        Kind::Category => Change::Category(library.create_category(&name)?, true),
                        Kind::Tag => Change::Tag(library.create_tag(&name, Some(color))?, true),
                        Kind::Collection => {
                            Change::Collection(library.create_collection(&name, "", None)?, true)
                        }
                    })
                })
                .await?;
            app.change_titles(ids, what).await
        },
        move |ui, result, _| {
            if let Some(d) = ui.overlays().dialog_mut::<Assign>()
                && d.ids == targets
                && d.kind == kind
            {
                d.creating = false;
                if result.is_ok() && d.field.text.trim() == created {
                    d.field = TextEdit::new("");
                }
                refresh(ui, targets);
            }
            if let Err(e) = result {
                ui.report(&e);
            }
        },
    );
}

impl Dialog for Assign {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let (title, hint) = match self.kind {
            Kind::Category => (t("category-assign"), t("category-name")),
            Kind::Tag => (t("tag-assign"), t("tag-name")),
            Kind::Collection => (t("collection-add-to"), t("collection-name")),
        };
        let mut list = col().w_full();
        for choice in self.choices() {
            let every = choice.inside == self.ids.len();
            let some = choice.inside > 0 && !every;
            let what = choice.change(!every);
            let mut line = row()
                .key(format!("assign-{}", choice.key))
                .role("checkbox")
                .label(choice.name.clone())
                .checked(every)
                .focusable(true)
                .w_full()
                .h((38. * frame().text).round())
                .px(8.)
                .gap(11.)
                .center_y()
                .radius(3.)
                .hover(c.hover)
                .cursor(Cursor::Pointer)
                .child(
                    row()
                        .size(18., 18.)
                        .center()
                        .radius(3.)
                        .fill(if every { c.accent } else { Color::TRANSPARENT })
                        .border(
                            1.5,
                            if every || some {
                                c.accent
                            } else {
                                c.line_strong
                            },
                        )
                        .child(match (every, some) {
                            (true, _) => icon(&icons::CHECK, 13.).color(c.on_accent),
                            (_, true) => icon(&icons::MINUS, 13.).color(c.accent_ink),
                            _ => el(),
                        }),
                );
            if let Some(color) = choice.color {
                line = line.child(el().size(9., 9.).radius(2.).fill(Color::srgb(color)));
            }
            list = list.child(
                line.child(
                    label(choice.name, body(13.5, 540.), c.ink)
                        .grow(1.)
                        .shrink()
                        .truncate(),
                )
                .child(label(
                    number(f64::from(choice.count)),
                    figures(13., 500.),
                    c.ink3,
                ))
                .on_press(move |ui: &mut Ui| apply(ui, what.clone())),
            );
        }
        if let Some(name) = self.fresh() {
            list = list.child(
                row()
                    .key("assign-new")
                    .role("button")
                    .label(t_args("assign-create", &[("name", &name)]))
                    .focusable(true)
                    .w_full()
                    .h((38. * frame().text).round())
                    .px(8.)
                    .gap(11.)
                    .center_y()
                    .radius(3.)
                    .hover(c.hover)
                    .cursor(Cursor::Pointer)
                    .child(
                        row()
                            .size(18., 18.)
                            .center()
                            .child(icon(&icons::PLUS, 15.).color(c.accent_ink)),
                    )
                    .child(
                        label(
                            t_args("assign-create", &[("name", &name)]),
                            body(13.5, 580.),
                            c.accent_ink,
                        )
                        .grow(1.)
                        .shrink()
                        .truncate(),
                    )
                    .on_press(create),
            );
        } else if self.field.text.trim().is_empty()
            && self.facts.is_some()
            && self.choices().is_empty()
        {
            list = list.child(
                label(
                    t("assign-none"),
                    body(13., 450.).lh((19. * frame().text).round()),
                    c.ink3,
                )
                .w_full()
                .wrap()
                .padding(8.),
            );
        }
        dialog(
            "assign",
            title,
            420.,
            col()
                .w_full()
                .gap(10.)
                .child(row().w_full().child(field(
                    Field {
                        key: "assign-field",
                        glyph: Some(&icons::SEARCH),
                        hint,
                        edit: &self.field,
                    },
                    |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(|d| &mut d.field),
                    |_, _| {},
                    |ui, _| create(ui),
                )))
                .child(dialog_scroll("assign-list", list).min_h(120.)),
            vec![button("dismiss", t("done")).primary().on(|ui, _| {
                ui.dismiss();
            })],
        )
    }
}
