//! The controls an extension describes: filters of a source in a panel, its settings in a
//! dialog. Values are kept apart from the description until they are applied.
use crate::{Ui, kit::*};
use rune::TextEdit;
use std::collections::{BTreeMap, HashMap, HashSet};
use sumiya_core::{Field as Described, FieldControl, FieldValue, text::fold};
use sumiya_i18n::{number, t, t_args};

/// Options of one group shown before "more".
const FEW: usize = 14;

/// Finds the form again inside the state, for handlers.
pub type At = fn(&mut Ui) -> Option<&mut Form>;

#[derive(Default)]
pub struct Form {
    fields: Vec<Described>,
    edits: BTreeMap<String, FieldValue>,
    texts: HashMap<String, TextEdit>,
    pub search: TextEdit,
    shut: HashSet<String>,
    whole: HashSet<String>,
}
/// Options that belong together, or a control on its own.
#[derive(Clone, Debug, PartialEq)]
enum Part {
    Rule,
    Words(String),
    Single(usize),
    Group(String, Vec<usize>),
}

impl Form {
    pub fn new(fields: Vec<Described>) -> Self {
        let texts = fields
            .iter()
            .filter_map(|f| match &f.control {
                FieldControl::Text { value, .. } => {
                    Some((f.key.clone(), TextEdit::new(value.as_str())))
                }
                _ => None,
            })
            .collect();
        Self {
            fields,
            texts,
            ..Self::default()
        }
    }
    pub fn fields(&self) -> &[Described] {
        &self.fields
    }
    /// There is something to set.
    pub fn is_useful(&self) -> bool {
        self.fields
            .iter()
            .any(|f| !matches!(f.control, FieldControl::Label))
    }
    /// What was changed, as a source wants it.
    pub fn changes(&self) -> Vec<(String, FieldValue)> {
        self.edits
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
    pub fn count(&self) -> usize {
        self.edits.len()
    }
    pub fn reset(&mut self) {
        self.apply(&[]);
    }
    /// Forget what was changed and take these values instead.
    pub fn apply(&mut self, values: &[(String, FieldValue)]) {
        let (search, shut, whole) = (
            std::mem::take(&mut self.search),
            std::mem::take(&mut self.shut),
            std::mem::take(&mut self.whole),
        );
        *self = Self {
            search,
            shut,
            whole,
            ..Self::new(std::mem::take(&mut self.fields))
        };
        for (key, value) in values {
            if let FieldValue::Text(text) = value {
                self.texts.insert(key.clone(), TextEdit::new(text.as_str()));
            }
            self.set(key, value.clone());
        }
    }
    /// A value that is the one described is not a change.
    pub fn set(&mut self, key: &str, value: FieldValue) {
        let Some(field) = self.fields.iter().find(|f| f.key == key) else {
            return;
        };
        let same = match (&field.control, &value) {
            (FieldControl::Toggle { value: now }, FieldValue::Toggle(new)) => now == new,
            (
                FieldControl::Tri { value: now } | FieldControl::Select { value: now, .. },
                FieldValue::Select(new),
            ) => now == new,
            // An emptied text that was saved but not shown is a change.
            (
                FieldControl::Text {
                    value: now, saved, ..
                },
                FieldValue::Text(new),
            ) => now == new && (!*saved || !now.is_empty()),
            _ => return,
        };
        if same {
            self.edits.remove(key);
        } else {
            self.edits.insert(key.to_owned(), value);
        }
    }
    fn typed(&mut self, key: &str) {
        let Some(text) = self.texts.get(key).map(|e| e.text.to_string()) else {
            return;
        };
        // Nothing typed over a hidden text leaves it as it is.
        let hidden = self.fields.iter().any(|f| {
            f.key == key && matches!(&f.control, FieldControl::Text { value, saved: true, .. } if value.is_empty())
        });
        if text.is_empty() && hidden {
            self.edits.remove(key);
        } else {
            self.set(key, FieldValue::Text(text));
        }
    }
    fn number(&self, field: &Described) -> i64 {
        match (self.edits.get(&field.key), &field.control) {
            (Some(FieldValue::Select(n)), _) => *n,
            (_, FieldControl::Tri { value } | FieldControl::Select { value, .. }) => *value,
            _ => 0,
        }
    }
    fn is_on(&self, field: &Described) -> bool {
        match (self.edits.get(&field.key), &field.control) {
            (Some(FieldValue::Toggle(on)), _) => *on,
            (_, FieldControl::Toggle { value }) => *value,
            _ => false,
        }
    }

    /// The controls in their order, options of one group together.
    fn parts(&self) -> Vec<Part> {
        let mut out: Vec<Part> = Vec::new();
        for (i, field) in self.fields.iter().enumerate() {
            if matches!(field.control, FieldControl::Label) {
                out.push(if field.title.trim().is_empty() {
                    Part::Rule
                } else {
                    Part::Words(field.title.clone())
                });
                continue;
            }
            let Some((head, _)) = field.title.split_once(" / ") else {
                out.push(Part::Single(i));
                continue;
            };
            match out.last_mut() {
                Some(Part::Group(name, members)) if name == head => members.push(i),
                _ => out.push(Part::Group(head.to_owned(), vec![i])),
            }
        }
        // A line with nothing on one of its sides separates nothing.
        while matches!(out.last(), Some(Part::Rule)) {
            out.pop();
        }
        let from = out.iter().take_while(|p| **p == Part::Rule).count();
        out.drain(..from);
        out.dedup_by(|a, b| *a == Part::Rule && *b == Part::Rule);
        out
    }

    // ── A panel of filters ───────────────────────────────────────────────────────────
    /// Every control in a narrow column. `submit` runs on Return in a text.
    pub fn panel(&self, ui: &Ui, name: &str, at: At, submit: fn(&mut Ui, &mut Tx)) -> El {
        let c = p();
        let needle = fold(self.search.text.trim());
        let fits = |i: &usize| needle.is_empty() || fold(&self.fields[*i].title).contains(&needle);
        let mut list = col().w_full().px(16.).pb(20.);
        let mut any = false;
        for part in self.parts() {
            match part {
                Part::Rule if needle.is_empty() => {
                    list = list.child(el().h(12.)).child(rule()).child(el().h(4.))
                }
                Part::Words(words) if needle.is_empty() => {
                    list = list.child(
                        label(
                            words,
                            body(12., 450.).lh((17. * frame().text).round()),
                            c.ink3,
                        )
                        .w_full()
                        .wrap()
                        .py(8.),
                    );
                }
                Part::Single(i) if fits(&i) => {
                    any = true;
                    list = list.child(self.control(ui, name, i, at, submit));
                }
                Part::Group(title, members) => {
                    let shown: Vec<usize> = members.into_iter().filter(fits).collect();
                    if shown.is_empty() {
                        continue;
                    }
                    any = true;
                    list = list.child(self.group(
                        ui,
                        name,
                        &title,
                        &shown,
                        !needle.is_empty(),
                        at,
                        submit,
                    ));
                }
                _ => {}
            }
        }
        if !any {
            list = list.child(label(t("empty-search"), body(13., 480.), c.ink3).py(16.));
        }
        list
    }
    fn group(
        &self,
        ui: &Ui,
        name: &str,
        title: &str,
        members: &[usize],
        narrowed: bool,
        at: At,
        submit: fn(&mut Ui, &mut Tx),
    ) -> El {
        let c = p();
        let shut = !narrowed && self.shut.contains(title);
        let on = members
            .iter()
            .filter(|i| self.edits.contains_key(&self.fields[**i].key))
            .count();
        let own = title.to_owned();
        let mut head = row()
            .key(format!("{name}-part-{title}"))
            .role("button")
            .label(title.to_owned())
            .expanded(!shut)
            .focusable(true)
            .w_full()
            .min_h(touch(36., 48.))
            .press(c.press)
            .mt(6.)
            .gap(8.)
            .center_y()
            .border_sides([1., 0., 0., 0.], c.line)
            .cursor(Cursor::Pointer)
            .child(
                label(title.to_owned(), display(15., 620.), c.ink)
                    .grow(1.)
                    .shrink()
                    .wrap(),
            );
        if on > 0 {
            head = head.child(label(number(on as f64), figures(12.5, 600.), c.accent_ink));
        }
        let turn = if shut {
            -std::f32::consts::FRAC_PI_2
        } else {
            0.
        };
        head = head
            .child(icon(&icons::DOWN, 14.).color(c.ink3).icon_rotation(turn))
            .on_press(move |ui: &mut Ui| {
                if let Some(form) = at(ui)
                    && !form.shut.remove(&own)
                {
                    form.shut.insert(own.clone());
                }
            });
        let mut list = col().w_full().child(head);
        if shut {
            return list;
        }
        let whole = narrowed || self.whole.contains(title);
        let mut hidden = 0;
        for (n, i) in members.iter().enumerate() {
            // What is in use is never hidden behind "more".
            if whole || n < FEW || self.edits.contains_key(&self.fields[*i].key) {
                list = list.child(self.control(ui, name, *i, at, submit));
            } else {
                hidden += 1;
            }
        }
        if hidden > 0 {
            let own = title.to_owned();
            list = list.child(
                row()
                    .key(format!("{name}-more-{title}"))
                    .role("button")
                    .label(t_args("filter-more", &[("count", &hidden.to_string())]))
                    .focusable(true)
                    .min_h(touch(28., 48.))
                    .press(c.press)
                    .px(6.)
                    .center_y()
                    .self_start()
                    .radius(3.)
                    .hover(c.hover)
                    .cursor(Cursor::Pointer)
                    .child(label(
                        t_args("filter-more", &[("count", &hidden.to_string())]),
                        body(12., 560.),
                        c.accent_ink,
                    ))
                    .on_press(move |ui: &mut Ui| {
                        if let Some(form) = at(ui) {
                            form.whole.insert(own.clone());
                        }
                    }),
            );
        }
        list
    }
    fn control(&self, ui: &Ui, name: &str, i: usize, at: At, submit: fn(&mut Ui, &mut Tx)) -> El {
        let c = p();
        let field = &self.fields[i];
        let title = short(&field.title).to_owned();
        let key = format!("{name}-{}", field.key);
        let own = field.key.clone();
        let changed = self.edits.contains_key(&field.key);
        let line = |state: Option<bool>, spoken: String| {
            row()
                .key(key.clone())
                .role("checkbox")
                .label(spoken)
                .checked(state == Some(true))
                .focusable(true)
                .w_full()
                .min_h((28. * frame().text).round().max(touch(0., 48.)))
                .press(c.press)
                .px(6.)
                .gap(9.)
                .center_y()
                .radius(3.)
                .hover(c.hover)
                .cursor(Cursor::Pointer)
                .child(tick_mark(state))
                .child(
                    label(
                        title.clone(),
                        body(12.5, if state.is_some() { 600. } else { 480. }),
                        if state.is_some() { c.ink } else { c.ink2 },
                    )
                    .grow(1.)
                    .shrink()
                    .wrap_anywhere(),
                )
        };
        let under = |control: El| {
            col()
                .role("group")
                .label(title.clone())
                .w_full()
                .gap(5.)
                .py(6.)
                .child(
                    label(
                        title.clone(),
                        body(12., 560.),
                        if changed { c.accent_ink } else { c.ink2 },
                    )
                    .w_full()
                    .wrap_anywhere(),
                )
                .child(control)
        };
        match &field.control {
            FieldControl::Toggle { .. } => {
                let on = self.is_on(field);
                line(Some(on).filter(|on| *on), title.clone()).on_press(move |ui: &mut Ui| {
                    if let Some(form) = at(ui) {
                        form.set(&own, FieldValue::Toggle(!on));
                    }
                })
            }
            FieldControl::Tri { .. } => {
                let now = self.number(field);
                let state = match now {
                    1 => Some(true),
                    2 => Some(false),
                    _ => None,
                };
                let spoken = if now == 2 {
                    t_args("filter-without", &[("name", &title)])
                } else {
                    title.clone()
                };
                line(state, spoken).on_press(move |ui: &mut Ui| {
                    if let Some(form) = at(ui) {
                        form.set(&own, FieldValue::Select((now + 1) % 3));
                    }
                })
            }
            FieldControl::Select { choices, .. } => {
                let options = choices.iter().map(|c| Cow::Owned(c.clone())).collect();
                let now = usize::try_from(self.number(field)).ok();
                let width = 268.;
                under(select(
                    ui,
                    &key,
                    title.clone(),
                    options,
                    now,
                    width,
                    move |ui, i| {
                        if let Some(form) = at(ui) {
                            form.set(&own, FieldValue::Select(i as i64));
                        }
                    },
                ))
            }
            FieldControl::Text { .. } => match self.texts.get(&field.key) {
                Some(edit) => under(
                    row()
                        .w_full()
                        .child(self::text(&key, &title, edit, false, own, at, submit)),
                ),
                None => el(),
            },
            FieldControl::Label => el(),
        }
    }

    // ── Settings of a source ─────────────────────────────────────────────────────────
    /// Every control with its explanation, one under the other.
    pub fn sheet(&self, ui: &Ui, name: &str, at: At, submit: fn(&mut Ui, &mut Tx)) -> El {
        let c = p();
        let mut list = col().w_full();
        for part in self.parts() {
            match part {
                Part::Rule => list = list.child(el().h(10.)).child(rule()),
                Part::Words(words) => {
                    list = list.child(
                        label(
                            words,
                            body(12.5, 460.).lh((18. * frame().text).round()),
                            c.ink2,
                        )
                        .w_full()
                        .wrap()
                        .py(10.),
                    );
                }
                Part::Single(i) => list = list.child(self.setting(ui, name, i, at, submit)),
                Part::Group(title, members) => {
                    list = list.child(group(title));
                    list = list.children(
                        members
                            .into_iter()
                            .map(|i| self.setting(ui, name, i, at, submit)),
                    );
                }
            }
        }
        list
    }
    fn setting(&self, ui: &Ui, name: &str, i: usize, at: At, submit: fn(&mut Ui, &mut Tx)) -> El {
        let field = &self.fields[i];
        let title = short(&field.title).to_owned();
        let note = field.summary.clone().unwrap_or_default();
        let key = format!("{name}-{}", field.key);
        let own = field.key.clone();
        let set = move |ui: &mut Ui, value: FieldValue| {
            if let Some(form) = at(ui) {
                form.set(&own, value);
            }
        };
        let control = match &field.control {
            FieldControl::Toggle { .. } => {
                switch(key, title.clone(), self.is_on(field), move |ui, on| {
                    set(ui, FieldValue::Toggle(on))
                })
            }
            FieldControl::Tri { .. } => {
                let names = [t("filter-ignore"), t("filter-include"), t("filter-exclude")];
                segmented(
                    &key,
                    &names,
                    usize::try_from(self.number(field)).ok(),
                    84.,
                    move |ui, i| set(ui, FieldValue::Select(i as i64)),
                )
            }
            FieldControl::Select { choices, .. } => {
                let options = choices.iter().map(|c| Cow::Owned(c.clone())).collect();
                select(
                    ui,
                    &key,
                    title.clone(),
                    options,
                    usize::try_from(self.number(field)).ok(),
                    220.,
                    move |ui, i| set(ui, FieldValue::Select(i as i64)),
                )
            }
            FieldControl::Text {
                value,
                secret,
                saved,
            } => {
                let hidden = *saved && value.is_empty();
                let hint = if hidden {
                    t("preference-saved")
                } else {
                    Cow::Borrowed(title.as_str())
                };
                let own = field.key.clone();
                let cleared =
                    matches!(self.edits.get(&own), Some(FieldValue::Text(s)) if s.is_empty());
                let Some(edit) = self.texts.get(&own) else {
                    return el();
                };
                let hint = if cleared {
                    t("preference-cleared")
                } else {
                    hint
                };
                let mut line = row()
                    .w(if frame().w < 620. { 240. } else { 280. })
                    .gap(4.)
                    .center_y()
                    .child(self::text(
                        &key,
                        &hint,
                        edit,
                        *secret,
                        own.clone(),
                        at,
                        submit,
                    ));
                if hidden && !cleared {
                    line = line.child(tool(
                        format!("{key}-forget"),
                        &icons::TRASH,
                        t("preference-forget"),
                        move |ui, _| {
                            if let Some(form) = at(ui) {
                                form.texts.insert(own.clone(), TextEdit::new(""));
                                form.edits
                                    .insert(own.clone(), FieldValue::Text(String::new()));
                            }
                        },
                    ));
                }
                line
            }
            FieldControl::Label => return el(),
        };
        option(title, note, control).border_sides([0., 0., 1., 0.], p().line)
    }
}
/// The name of an option without the group it is in.
fn short(title: &str) -> &str {
    title.split_once(" / ").map_or(title, |(_, name)| name)
}
fn finder(
    at: At,
    key: String,
) -> impl for<'s> Fn(&'s mut Ui) -> Option<&'s mut TextEdit> + Clone + 'static {
    move |ui| at(ui).and_then(|form| form.texts.get_mut(&key))
}
fn text(
    key: &str,
    hint: &str,
    edit: &TextEdit,
    secret: bool,
    own: String,
    at: At,
    submit: fn(&mut Ui, &mut Tx),
) -> El {
    let f = Field {
        key,
        glyph: None,
        hint: Cow::Owned(hint.to_owned()),
        edit,
    };
    let pick = finder(at, own.clone());
    let change = move |ui: &mut Ui, _: &mut Tx| {
        if let Some(form) = at(ui) {
            form.typed(&own);
        }
    };
    if secret {
        secret_field(f, pick, change, submit)
    } else {
        field(f, pick, change, submit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(key: &str, title: &str, control: FieldControl) -> Described {
        Described {
            key: key.into(),
            title: title.into(),
            summary: None,
            control,
        }
    }
    fn sample() -> Form {
        let tri = FieldControl::Tri { value: 0 };
        Form::new(vec![
            d("a", "", FieldControl::Label),
            d("b", "Read this", FieldControl::Label),
            d(
                "order",
                "Order",
                FieldControl::Select {
                    value: 1,
                    choices: vec!["x".into(), "y".into()],
                },
            ),
            d("g1", "Genre / Action / Adventure", tri.clone()),
            d("g2", "Genre / Drama", tri),
            d("c", "", FieldControl::Label),
            d("e", "", FieldControl::Label),
            d(
                "on",
                "Status / Ongoing",
                FieldControl::Toggle { value: true },
            ),
            d(
                "name",
                "Name",
                FieldControl::Text {
                    value: "Anna".into(),
                    secret: false,
                    saved: true,
                },
            ),
            d(
                "word",
                "Password",
                FieldControl::Text {
                    value: String::new(),
                    secret: true,
                    saved: true,
                },
            ),
            d("f", "", FieldControl::Label),
        ])
    }

    #[test]
    fn options_come_in_groups_and_lines_only_between_them() {
        let parts = sample().parts();
        assert_eq!(
            parts,
            [
                Part::Words("Read this".into()),
                Part::Single(2),
                Part::Group("Genre".into(), vec![3, 4]),
                Part::Rule,
                Part::Group("Status".into(), vec![7]),
                Part::Single(8),
                Part::Single(9),
            ]
        );
        assert_eq!(short("Genre / Action / Adventure"), "Action / Adventure");
    }
    #[test]
    fn only_differences_are_sent() {
        let mut f = sample();
        f.set("order", FieldValue::Select(1));
        f.set("on", FieldValue::Toggle(true));
        f.set("g1", FieldValue::Toggle(true));
        f.set("nothing", FieldValue::Select(1));
        assert_eq!(
            f.count(),
            0,
            "nothing is different, or it does not fit the control"
        );
        f.set("g1", FieldValue::Select(2));
        f.set("on", FieldValue::Toggle(false));
        assert_eq!(
            f.changes(),
            [
                ("g1".to_owned(), FieldValue::Select(2)),
                ("on".to_owned(), FieldValue::Toggle(false))
            ]
        );
        f.set("on", FieldValue::Toggle(true));
        assert_eq!(f.count(), 1);
        f.reset();
        assert!(f.changes().is_empty() && f.fields().len() == 11);
    }
    #[test]
    fn a_hidden_text_changes_only_when_something_is_typed() {
        let mut f = sample();
        f.typed("word");
        assert_eq!(f.count(), 0);
        f.texts.insert("word".into(), TextEdit::new("abc"));
        f.typed("word");
        assert_eq!(
            f.changes(),
            [("word".to_owned(), FieldValue::Text("abc".into()))]
        );
        f.texts.insert("word".into(), TextEdit::new(""));
        f.typed("word");
        assert_eq!(f.count(), 0, "back to what is saved");
        f.texts.insert("name".into(), TextEdit::new(""));
        f.typed("name");
        assert_eq!(
            f.changes(),
            [("name".to_owned(), FieldValue::Text(String::new()))]
        );
    }
    #[test]
    fn kept_values_replace_what_was_changed() {
        let mut f = sample();
        f.set("g2", FieldValue::Select(1));
        f.apply(&[
            ("name".into(), FieldValue::Text("Bo".into())),
            ("order".into(), FieldValue::Select(0)),
        ]);
        assert_eq!(f.count(), 2);
        assert_eq!(f.texts["name"].text.to_string(), "Bo");
        assert!(!f.edits.contains_key("g2"));
    }
}
