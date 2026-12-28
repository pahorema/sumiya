//! Making a collection, by hand or by rules, and changing it later.
use super::rules::{FIELDS, Input, Join, Node, NodeId, Tree, input, ops, takes_value};
use crate::{
    Route, Ui,
    kit::*,
    overlay::{Dialog, dialog, dialog_scroll},
    screens::library::tiles,
};
use rune::TextEdit;
use std::{collections::HashMap, sync::Arc};
use sumiya_core::{
    CancellationToken, Collection, CollectionId, Condition, ContentKind, LibraryQuery,
    MangaSummary, NoticeLevel, Publication, ReadingState, Rule, RuleField, RuleValue, SortKey,
};
use sumiya_i18n::{Named, language_name, t, t_args};
use sumiya_library::{Facet, Facets};
use sumiya_services::lists::Shelves;

/// Groups inside groups beyond this only confuse.
const DEEPEST: usize = 4;

pub struct Editor {
    /// Nothing for a new collection.
    id: Option<CollectionId>,
    name: TextEdit,
    description: TextEdit,
    /// Nothing for a collection filled by hand.
    rules: Option<Tree>,
    /// Text of the conditions that are typed.
    fields: HashMap<NodeId, TextEdit>,
    /// The collection had a rule when the window opened, or had none.
    was_smart: Option<bool>,
    changed: bool,
    instance: Arc<()>,
    saving: Option<Arc<()>>,
    names: Option<(Facets, Shelves)>,
    found: Option<(u32, Vec<MangaSummary>)>,
    asked: bool,
    search: CancellationToken,
}

/// Edit a collection, or make a new one; `rule` starts it as a smart one.
pub fn open(ui: &mut Ui, tx: &mut Tx, collection: Option<Collection>, rule: Option<Rule>) {
    let original = collection.as_ref().and_then(|c| c.rule.as_ref());
    let rules = original.or(rule.as_ref()).map(Tree::from_rule);
    // An empty Any can also stand for a rule this version cannot read.
    if let Some(c) = &collection
        && matches!(original, Some(Rule::Any(items)) if items.is_empty())
    {
        let id = c.id;
        let app = ui.app.clone();
        let scope = ui.page().scope.clone();
        let page = ui.page().key;
        ui.work(
            &scope,
            async move {
                app.query(move |library| {
                    library.count(&LibraryQuery {
                        collection: Some(id),
                        ..Default::default()
                    })
                })
                .await
            },
            move |ui, result, tx| {
                if ui.page().key != page {
                    return;
                }
                match result {
                    Ok(_) => show(ui, tx, collection, rules),
                    Err(e) if e.kind() == sumiya_core::ErrorKind::Corrupt => {
                        ui.report(&e.key("error-collection-rule"));
                    }
                    Err(e) => ui.report(&e),
                }
            },
        );
    } else {
        show(ui, tx, collection, rules);
    }
}
/// Make a collection that fills itself, starting from an empty condition.
pub fn open_smart(ui: &mut Ui, tx: &mut Tx) {
    show(ui, tx, None, Some(Tree::default()));
}
fn show(ui: &mut Ui, tx: &mut Tx, collection: Option<Collection>, rules: Option<Tree>) {
    let mut editor = Editor {
        id: collection.as_ref().map(|c| c.id),
        name: TextEdit::new(collection.as_ref().map_or("", |c| &c.name)),
        description: TextEdit::new(collection.as_ref().map_or("", |c| &c.description)),
        was_smart: collection.as_ref().map(|c| c.rule.is_some()),
        changed: false,
        instance: Arc::new(()),
        saving: None,
        fields: HashMap::new(),
        rules,
        names: None,
        found: None,
        asked: false,
        search: CancellationToken::new(),
    };
    editor.fill_fields();
    let instance = editor.instance.clone();
    ui.overlays().show(editor);
    if !is_mobile() {
        tx.focus_when_shown("collection-name", true);
    }
    let app = ui.app.clone();
    ui.act(async move { app.filters().await }, move |ui, names, _| {
        if let Some(d) = editor_for(ui, &instance) {
            d.names = Some(names);
        }
    });
    count(ui);
}
fn editor_for<'a>(ui: &'a mut Ui, instance: &Arc<()>) -> Option<&'a mut Editor> {
    ui.overlays()
        .find_dialog_mut::<Editor>(|d| Arc::ptr_eq(&d.instance, instance))
}
fn with(ui: &mut Ui, f: impl FnOnce(&mut Editor)) {
    if let Some(d) = ui.overlays().dialog_mut::<Editor>() {
        f(d);
    }
}
/// Change the rules and look at what they find now.
fn change(ui: &mut Ui, f: impl FnOnce(&mut Tree)) {
    with(ui, |d| {
        if let Some(rules) = &mut d.rules {
            d.changed = true;
            f(rules);
        }
        d.fill_fields();
    });
    count(ui);
}
fn count(ui: &mut Ui) {
    let Some(d) = ui.overlays().dialog_mut::<Editor>() else {
        return;
    };
    d.search.cancel();
    d.search = CancellationToken::new();
    let instance = d.instance.clone();
    let scope = d.search.clone();
    let Some(rule) = d.rules.as_ref().and_then(Tree::rule) else {
        d.found = None;
        d.asked = false;
        return;
    };
    d.asked = true;
    let app = ui.app.clone();
    let work = async move {
        app.query(move |library| {
            let query = LibraryQuery {
                rule: Some(rule),
                sort: SortKey::LastRead,
                descending: true,
                ..LibraryQuery::default()
            };
            Ok((library.count(&query)?, library.summaries_limit(&query, 12)?))
        })
        .await
    };
    let request = scope.clone();
    ui.work(&scope, work, move |ui, found: sumiya_core::Result<_>, _| {
        if !request.is_cancelled()
            && let Some(d) = editor_for(ui, &instance)
        {
            d.asked = false;
            match found {
                Ok(found) => d.found = Some(found),
                Err(e) => {
                    tracing::warn!("rule: {e:#}");
                    d.found = None;
                }
            }
        }
    });
}

fn save(ui: &mut Ui) {
    let Some(d) = ui.overlays().dialog_mut::<Editor>() else {
        return;
    };
    if !d.ready() {
        return;
    }
    let save = Arc::new(());
    d.saving = Some(save.clone());
    let (id, name, description) = (
        d.id,
        d.name.text.trim().to_owned(),
        d.description.text.trim().to_owned(),
    );
    let rule = d.rules.as_ref().and_then(Tree::rule);
    let app = ui.app.clone();
    // The window stays until the name has been accepted.
    ui.work(
        &CancellationToken::new(),
        async move {
            app.query(move |library| match id {
                Some(id) => library
                    .edit_collection(id, &name, &description, rule)
                    .map(|()| None),
                None => library
                    .create_collection(&name, &description, rule)
                    .map(Some),
            })
            .await
        },
        move |ui, result, _| {
            let Some(d) = ui
                .overlays()
                .dialog_mut::<Editor>()
                .filter(|d| d.saving.as_ref().is_some_and(|s| Arc::ptr_eq(s, &save)))
            else {
                if let Err(e) = result {
                    ui.report(&e);
                }
                return;
            };
            d.saving = None;
            let new = match result {
                Ok(new) => new,
                Err(e) => {
                    ui.report(&e);
                    return;
                }
            };
            ui.overlays().close_dialog();
            match new {
                Some(id) => ui.overlays().toast_with(
                    NoticeLevel::Success,
                    t("notice-collection-created"),
                    t("open"),
                    move |ui, _| {
                        ui.go(Route::Collection(id));
                    },
                ),
                None => ui
                    .overlays()
                    .toast(NoticeLevel::Success, t("notice-collection-saved")),
            }
        },
    );
}

impl Editor {
    fn ready(&self) -> bool {
        self.saving.is_none()
            && !self.name.text.trim().is_empty()
            && self
                .rules
                .as_ref()
                .is_none_or(|r| r.rule().is_some() && !r.is_unfinished())
    }
    /// A text field for every condition whose value is typed.
    fn fill_fields(&mut self) {
        fn walk(node: &Node, out: &mut Vec<(NodeId, String)>) {
            match node {
                Node::Group { items, .. } => items.iter().for_each(|n| walk(n, out)),
                Node::Leaf { id, condition } => out.push((
                    *id,
                    match &condition.value {
                        RuleValue::Text(s) => s.clone(),
                        RuleValue::Number(n) => n.to_string(),
                        RuleValue::Flag(_) => String::new(),
                    },
                )),
            }
        }
        let mut wanted = Vec::new();
        if let Some(rules) = &self.rules {
            walk(rules.root(), &mut wanted);
        }
        self.fields
            .retain(|id, _| wanted.iter().any(|(w, _)| w == id));
        for (id, text) in wanted {
            // Numbers are read back from what is typed: `2.` must not become `2`.
            let same = self.fields.get(&id).is_some_and(|f| {
                f.text == text
                    || f.text.trim().replace(',', ".").parse::<f64>().ok()
                        == text.parse::<f64>().ok()
                        && text.parse::<f64>().is_ok()
            });
            if !same {
                self.fields.insert(id, TextEdit::new(&text));
            }
        }
    }

    /// Values in use for a field, with what each is called.
    fn values(&self, field: RuleField) -> Vec<(String, String)> {
        let Some((facets, shelves)) = &self.names else {
            return Vec::new();
        };
        let own = |list: &[Facet]| -> Vec<(String, String)> {
            list.iter()
                .map(|f| (f.value.clone(), f.label.clone()))
                .collect()
        };
        match field {
            RuleField::Genre => {
                let mut list = own(&facets.genres);
                list.sort_by_key(|(name, _)| sumiya_core::text::fold(name));
                list
            }
            RuleField::Author => own(&facets.authors),
            RuleField::Artist => own(&facets.artists),
            RuleField::Scanlator => own(&facets.scanlators),
            RuleField::Language => facets
                .languages
                .iter()
                .map(|f| (f.value.clone(), language_name(&f.value)))
                .collect(),
            RuleField::Source => facets
                .sources
                .iter()
                .map(|f| {
                    (
                        f.value.clone(),
                        if f.value == "0" {
                            t("sources-local").into_owned()
                        } else {
                            f.label.clone()
                        },
                    )
                })
                .collect(),
            RuleField::Category => shelves
                .categories
                .iter()
                .map(|c| (c.name.clone(), c.name.clone()))
                .collect(),
            RuleField::Tag => shelves
                .tags
                .iter()
                .map(|g| (g.name.clone(), g.name.clone()))
                .collect(),
            RuleField::Collection => shelves
                .collections
                .iter()
                // One that contains itself would find nothing.
                .filter(|c| Some(c.id) != self.id)
                .map(|c| (c.id.to_string(), c.name.clone()))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn node(&self, ui: &Ui, node: &Node, depth: usize, width: f32) -> El {
        match node {
            Node::Group { id, join, items } => self.group(ui, *id, *join, items, depth, width),
            Node::Leaf { id, condition } => self.leaf(ui, *id, condition, width),
        }
    }
    fn group(
        &self,
        ui: &Ui,
        id: NodeId,
        join: Join,
        items: &[Node],
        depth: usize,
        width: f32,
    ) -> El {
        let c = p();
        let names = [
            t("rules-all-short"),
            t("rules-any-short"),
            t("rules-none-short"),
        ];
        let mut head = row()
            .w_full()
            .gaps(8., 8.)
            .center_y()
            .flex_wrap()
            .child(segmented(
                &format!("join-{id}"),
                &names,
                Join::ALL.iter().position(|j| *j == join),
                if width < 380. { 74. } else { 92. },
                move |ui, i| change(ui, |r| r.set_join(id, Join::ALL[i])),
            ));
        head = head.child(el().grow(1.).min_w(0.));
        head = head.child(
            button(format!("add-{id}"), t("rules-add"))
                .quiet()
                .glyph(&icons::PLUS)
                .on(move |ui, _| {
                    change(ui, |r| {
                        r.add(id);
                    });
                }),
        );
        if depth < DEEPEST {
            head = head.child(tool(
                format!("add-group-{id}"),
                &icons::FOLDER_PLUS,
                t("rules-add-group"),
                move |ui, _| {
                    change(ui, |r| {
                        r.add_group(id);
                    });
                },
            ));
        }
        if depth > 1 {
            head = head.child(tool(
                format!("remove-{id}"),
                &icons::CLOSE,
                t("rules-remove"),
                move |ui, _| {
                    change(ui, |r| r.remove(id));
                },
            ));
        }
        let inner = width - if depth > 1 { 16. } else { 0. };
        let mut block = col()
            .key(format!("group-{id}"))
            .w_full()
            .gap(8.)
            .child(head);
        if items.is_empty() {
            block = block.child(label(t("rules-empty"), body(12.5, 450.), c.ink3).py(6.));
        }
        block = block.children(items.iter().map(|n| self.node(ui, n, depth + 1, inner)));
        if depth > 1 {
            // One line down the side says how far the group goes.
            block = block.pl(14.).py(4.).border_sides(
                [0., 0., 0., 2.],
                if join == Join::None {
                    c.danger.alpha(0.6)
                } else {
                    c.line_strong
                },
            );
        }
        block
    }
    fn leaf(&self, ui: &Ui, id: NodeId, c: &Condition, width: f32) -> El {
        let narrow = width < touch(560., 600. * frame().text);
        let mut fields: Vec<RuleField> = FIELDS.to_vec();
        if !fields.contains(&c.field) {
            fields.push(c.field);
        }
        let mut choices = ops(c.field).to_vec();
        if !choices.contains(&c.op) {
            choices.push(c.op);
        }
        let current = fields.iter().position(|f| *f == c.field);
        let op = choices.iter().position(|o| *o == c.op);
        let field_w = if narrow {
            (width - touch(40., 56.)).max(120.)
        } else {
            196.
        };
        let what = select(
            ui,
            &format!("field-{id}"),
            t("rules-field"),
            fields.iter().map(|f| f.name()).collect(),
            current,
            field_w,
            {
                let fields = fields.clone();
                move |ui, i| change(ui, |r| r.set_field(id, fields[i]))
            },
        );
        let op_w = if narrow {
            (width * 0.42).max(touch(120., 120. * frame().text))
        } else {
            142.
        };
        let how = select(
            ui,
            &format!("op-{id}"),
            t("rules-op"),
            choices.iter().map(|o| o.name()).collect(),
            op,
            op_w,
            {
                let choices = choices.clone();
                move |ui, i| change(ui, |r| r.set_op(id, choices[i]))
            },
        );
        let left = if narrow {
            width - op_w - 8.
        } else {
            width - 196. - 142. - 32. - 24.
        };
        let stacked = frame().mobile && (left < 150. || input(c.field) == Input::Stars);
        let value = self.value(ui, id, c, if stacked { width } else { left.max(110.) });
        let gone = tool(
            format!("remove-{id}"),
            &icons::CLOSE,
            t("rules-remove"),
            move |ui, _| change(ui, |r| r.remove(id)),
        );
        if narrow {
            return col()
                .key(format!("leaf-{id}"))
                .w_full()
                .gap(6.)
                .child(row().w_full().gap(8.).center_y().child(what).child(gone))
                .child(
                    (if stacked { col() } else { row().center_y() })
                        .w_full()
                        .gap(8.)
                        .children((input(c.field) != Input::Flag).then_some(how))
                        .child(value),
                );
        }
        let mut line = row()
            .key(format!("leaf-{id}"))
            .w_full()
            .gap(8.)
            .center_y()
            .child(what);
        if input(c.field) != Input::Flag {
            line = line.child(how);
        }
        line.child(value).child(el().grow(1.).min_w(0.)).child(gone)
    }
    fn value(&self, ui: &Ui, id: NodeId, c: &Condition, width: f32) -> El {
        if !takes_value(c.op) {
            return el();
        }
        let typed = |hint: Cow<'static, str>, w: f32, read: fn(&str) -> Option<RuleValue>| {
            let Some(edit) = self.fields.get(&id) else {
                return el();
            };
            let key = format!("value-{id}");
            row().w(w).child(field(
                Field {
                    key: &key,
                    glyph: None,
                    hint,
                    edit,
                }
                .keyboard(
                    if input(c.field) == Input::Number {
                        rune::InputMode::Decimal
                    } else {
                        rune::InputMode::Text
                    },
                    rune::EnterKeyHint::Done,
                ),
                move |ui: &mut Ui| {
                    ui.overlays()
                        .dialog_mut::<Self>()
                        .and_then(|d| d.fields.get_mut(&id))
                },
                move |ui, _| {
                    let text = ui
                        .overlays()
                        .dialog_mut::<Self>()
                        .and_then(|d| d.fields.get(&id))
                        .map(|f| f.text.clone())
                        .unwrap_or_default();
                    change(ui, |r| {
                        r.set_value(id, read(&text).unwrap_or(RuleValue::Text(String::new())))
                    });
                },
                |_, _| {},
            ))
        };
        let text = |s: &str| Some(RuleValue::Text(s.trim().to_owned()));
        match input(c.field) {
            Input::Text => typed(t("rules-value"), width, text),
            Input::Name if c.op == sumiya_core::RuleOp::Contains => {
                typed(t("rules-value"), width, text)
            }
            Input::Name => {
                let mut list = self.values(c.field);
                let now = match &c.value {
                    RuleValue::Text(s) => s.clone(),
                    RuleValue::Number(n) => n.to_string(),
                    RuleValue::Flag(_) => String::new(),
                };
                // A value nobody uses any more is still what the rule says.
                if !now.is_empty()
                    && self.names.is_some()
                    && !list.iter().any(|(v, _)| v.eq_ignore_ascii_case(&now))
                {
                    list.insert(0, (now.clone(), now.clone()));
                }
                let current = list.iter().position(|(v, _)| v.eq_ignore_ascii_case(&now));
                let names = list
                    .iter()
                    .map(|(_, name)| Cow::Owned(name.clone()))
                    .collect();
                select(
                    ui,
                    &format!("value-{id}"),
                    t("rules-value"),
                    names,
                    current,
                    width.min(280.),
                    move |ui, i| {
                        let value = list[i].0.clone();
                        change(ui, |r| r.set_value(id, value.into()));
                    },
                )
            }
            Input::Code => {
                let list: Vec<(i64, Cow<'static, str>)> = match c.field {
                    RuleField::State => ReadingState::CHOICES
                        .iter()
                        .map(|v| (v.code(), v.name()))
                        .collect(),
                    RuleField::Publication => Publication::CHOICES
                        .iter()
                        .map(|v| (v.code(), v.name()))
                        .collect(),
                    _ => ContentKind::CHOICES
                        .iter()
                        .map(|v| (v.code(), v.name()))
                        .collect(),
                };
                let now = match c.value {
                    RuleValue::Number(n) => n as i64,
                    _ => -1,
                };
                let current = list.iter().position(|(code, _)| *code == now);
                let names = list.iter().map(|(_, name)| name.clone()).collect();
                select(
                    ui,
                    &format!("value-{id}"),
                    t("rules-value"),
                    names,
                    current,
                    width.min(220.),
                    move |ui, i| {
                        let code = list[i].0;
                        change(ui, |r| r.set_value(id, code.into()));
                    },
                )
            }
            Input::Stars => {
                let now = match c.value {
                    RuleValue::Number(n) => Some(n.clamp(0., 100.) as u8),
                    _ => None,
                };
                stars(&format!("value-{id}"), now, move |ui, value| {
                    change(ui, |r| {
                        r.set_value(id, i64::from(value.unwrap_or(0)).into())
                    });
                })
            }
            Input::Number => {
                let read = |s: &str| {
                    s.trim()
                        .replace(',', ".")
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .map(RuleValue::Number)
                };
                let unit = match c.field {
                    RuleField::Progress => Some("%".into()),
                    RuleField::AddedDays | RuleField::ReadDays | RuleField::UpdatedDays => {
                        Some(t("rules-days"))
                    }
                    _ => None,
                };
                row()
                    .gap(8.)
                    .center_y()
                    .child(typed("0".into(), touch(92., 120.), read))
                    .children(unit.map(|u: Cow<'static, str>| label(u, body(12.5, 480.), p().ink3)))
            }
            Input::Flag => {
                let on = c.value == RuleValue::Flag(true);
                segmented(
                    &format!("value-{id}"),
                    &[t("yes"), t("no")],
                    Some(usize::from(!on)),
                    64.,
                    move |ui, i| {
                        change(ui, |r| r.set_value(id, (i == 0).into()));
                    },
                )
            }
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        self.search.cancel();
    }
}

impl Dialog for Editor {
    fn dismiss(&mut self, ui: &mut Ui) -> bool {
        self.saving.is_none() && ui.discard_changes(self.changed)
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let outer = if self.rules.is_some() { 780. } else { 460. };
        let width = if frame().mobile {
            frame().w - 32.
        } else {
            (frame().w - 32.).min(outer) - 44.
        };
        let mut form = col()
            .w_full()
            .gap(12.)
            .child(
                row().w_full().child(field(
                    Field {
                        key: "collection-name",
                        glyph: None,
                        hint: t("collection-name"),
                        edit: &self.name,
                    }
                    .keyboard(rune::InputMode::Text, rune::EnterKeyHint::Next),
                    |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(|d| &mut d.name),
                    |ui, _| with(ui, |d| d.changed = true),
                    |ui, tx| {
                        if frame().mobile {
                            tx.focus_when_shown_and_reveal("collection-description", false);
                        } else {
                            save(ui);
                        }
                    },
                )),
            )
            .child(row().w_full().child(field(
                Field {
                    key: "collection-description",
                    glyph: None,
                    hint: t("description"),
                    edit: &self.description,
                },
                |ui: &mut Ui| {
                    ui.overlays()
                        .dialog_mut::<Self>()
                        .map(|d| &mut d.description)
                },
                |ui, _| with(ui, |d| d.changed = true),
                |ui, _| save(ui),
            )));
        // Turning one kind into the other would throw away its titles or its rules.
        if self.was_smart.is_none() {
            let smart = self.rules.is_some();
            form = form.child(option(
                t("collection-smart"),
                t("collection-smart-hint"),
                switch(
                    "collection-smart",
                    t("collection-smart"),
                    smart,
                    |ui, on| {
                        with(ui, |d| {
                            d.changed = true;
                            d.rules = on.then(Tree::default);
                            d.fill_fields();
                        });
                        count(ui);
                    },
                ),
            ));
        }
        let mut content = col().w_full().shrink().min_h(0.).gap(14.);
        if let Some(rules) = &self.rules {
            form = form
                .child(rule())
                .child(self.node(ui, rules.root(), 1, width - 14.));
            content = content.child(if frame().mobile {
                form
            } else {
                dialog_scroll("rules", form.pr(14.)).max_h((frame().h - 360.).max(180.))
            });
            let told = match (&self.found, rules.rule()) {
                (_, None) => t("rules-start").into_owned(),
                (Some((n, _)), _) => t_args("collection-matches", &[("count", &n.to_string())]),
                (None, _) => String::new(),
            };
            let mut below = col().w_full().gap(10.).child(rule()).child(
                row()
                    .w_full()
                    .min_h(24.)
                    .gap(10.)
                    .center_y()
                    .child(
                        label(told, body(13., 600.), c.ink)
                            .shrink()
                            .wrap()
                            .live_region(rune::LiveRegion::Polite),
                    )
                    .children(self.asked.then(|| spinner(14., c.ink3))),
            );
            let fit = ((width + 8.) / 60.).floor().max(1.) as usize;
            let covers = self
                .found
                .iter()
                .flat_map(|(_, list)| list)
                .take(fit.min(12))
                .map(|m| tiles::art(ui, m, 52., 78.).help(m.title.clone()));
            below = below.child(row().w_full().h(78.).gap(8.).children(covers));
            content = content.child(below);
        } else {
            content = content.child(form);
        }
        let title = match (self.id.is_some(), self.rules.is_some()) {
            (true, _) => t("collection-edit"),
            (false, true) => t("collection-new-smart"),
            (false, false) => t("collection-new"),
        };
        let submit = button(
            "confirm",
            t(if self.id.is_some() { "save" } else { "create" }),
        )
        .primary()
        .disabled(!self.ready())
        .on(|ui, _| save(ui));
        let content = if self.saving.is_some() {
            content.inert()
        } else {
            content
        };
        if frame().mobile {
            return crate::overlay::form("collection-editor", title, content, Some(submit));
        }
        dialog(
            "collection-editor",
            title,
            outer,
            content,
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                submit,
            ],
        )
    }
}

#[test]
fn the_matching_titles_arrive_while_the_editor_asks_whether_to_discard() {
    use crate::screens::testing::{book, until};

    crate::test_window(Route::Collections, |window| {
        let id = book(&window.state.app, "Winter");
        book(&window.state.app, "Summer");
        let rule = Rule::is(RuleField::Title, sumiya_core::RuleOp::Contains, "winter");
        let ui = &mut window.state;
        open(ui, &mut Tx::default(), None, Some(rule));
        let editor = ui.overlays().dialog_mut::<Editor>().unwrap();
        editor.changed = true;
        let instance = editor.instance.clone();
        assert!(ui.dismiss());
        until(window, "count under the question", |w| {
            editor_for(&mut w.state, &instance).is_some_and(|d| !d.asked && d.names.is_some())
        });
        assert!(window.state.dismiss());
        let d = window.state.overlays().dialog::<Editor>().unwrap();
        let (count, titles) = d.found.as_ref().unwrap();
        assert_eq!((*count, titles[0].id), (1, id));
    });
}

#[test]
fn an_unreadable_rule_is_not_offered_as_an_empty_group_to_edit() {
    use crate::screens::testing::until;

    crate::test_window(Route::Library, |window| {
        let app = window.state.app.clone();
        let library = app.library();
        let id = library.create_collection("Seasons", "", None).unwrap();
        app.database()
            .write(|tx| {
                tx.execute(
                    "UPDATE collection SET rule=? WHERE id=?",
                    (r#"{"FutureRule":[]}"#, id.0),
                )?;
                Ok(())
            })
            .unwrap();
        let unknown = library.collections().unwrap().remove(0);
        window.update(move |ui, tx| open(ui, tx, Some(unknown), None));
        until(window, "rule error", |w| w.find("toast-1-close").is_some());
        assert!(!window.state.window().overlays.has_dialog());

        library
            .edit_collection(id, "Seasons", "", Some(Rule::Any(Vec::new())))
            .unwrap();
        let empty = library.collections().unwrap().remove(0);
        window.update(move |ui, tx| open(ui, tx, Some(empty), None));
        until(window, "empty group", |w| {
            w.find("collection-editor").is_some()
        });
    });
}
