//! Lists of categories and of tags: new ones, new names, another order, colours.
use super::{CollectionsScreen, moved, screen};
use crate::{
    Ui,
    kit::*,
    overlay::Item,
    screens::library::{act, filters::pick_of, show},
};
use rune::{DragPayload, Key, KeyEvent, TextEdit};
use sumiya_core::{RuleField, Tag, TagId};
use sumiya_i18n::{number, t, t_args};

/// The entry whose name is being written.
pub struct Naming {
    pub key: String,
    pub edit: TextEdit,
}
struct MovedCategory(String);

const WIDTH: f32 = 760.;

impl CollectionsScreen {
    pub(super) fn categories(&self, g: f32) -> El {
        let c = p();
        let Some(shelves) = &self.shelves else {
            return col().w_full().px(g).child(skeleton());
        };
        let list = &shelves.categories;
        let count = list.len();
        let mut lines = col().w_full();
        for (i, category) in list.iter().enumerate() {
            let name = category.name.clone();
            let key = format!("category-{i}");
            let drag = name.clone();
            let mut entry = self.entry(&key, &name, category.count, RuleField::Category, None);
            if self.landing == Some(i) {
                entry = entry.child(
                    el().absolute(0., -1.5)
                        .size(WIDTH, 3.)
                        .fill(c.accent)
                        .inert(),
                );
            }
            let menu = name.clone();
            entry = entry
                .on_secondary_press(move |ui: &mut Ui, at, _| {
                    let items = category_menu(&menu, i, count);
                    ui.overlays().context_menu(at.x, at.y, items);
                })
                .draggable(move |_: &Ui| Some(DragPayload::new(MovedCategory(drag.clone()))))
                .drag_preview_label(name.clone())
                .accepts_payload(|_: &Ui, payload| payload.is::<MovedCategory>())
                .on_payload_hover(move |ui: &mut Ui, hover, _| {
                    screen(ui, |s, _| {
                        s.landing = (hover.phase() != rune::PayloadHoverPhase::Leave).then_some(i)
                    });
                })
                .on_payload_drop_as(move |ui: &mut Ui, moved: &MovedCategory, _, _| {
                    arrange(ui, &moved.0, i)
                });
            lines = lines.child(entry);
        }
        self.sheet_of(
            g,
            "category-new",
            t("category-name"),
            t("category-explain"),
            lines,
            count == 0,
        )
    }

    pub(super) fn tags(&self, ui: &Ui, g: f32) -> El {
        let Some(shelves) = &self.shelves else {
            return col().w_full().px(g).child(skeleton());
        };
        let mut lines = col().w_full();
        for tag in &shelves.tags {
            let key = format!("tag-{}", tag.id);
            let menu = tag.clone();
            lines = lines.child(
                self.entry(&key, &tag.name, tag.count, RuleField::Tag, Some(tag))
                    .on_secondary_press(move |ui: &mut Ui, at, _| {
                        let items = tag_menu(&menu);
                        ui.overlays().context_menu(at.x, at.y, items);
                    }),
            );
        }
        for tag in &shelves.tags {
            let anchor = format!("tag-{}-color", tag.id);
            if ui.window().overlays.is_open(&anchor) {
                float(colors(tag).anchored_fit(anchor, Side::Bottom, Align::Start, 6.));
            }
        }
        self.sheet_of(
            g,
            "tag-new",
            t("tag-name"),
            t("tag-explain"),
            lines,
            shelves.tags.is_empty(),
        )
    }

    fn sheet_of(
        &self,
        g: f32,
        key: &'static str,
        hint: Cow<'static, str>,
        about: Cow<'static, str>,
        lines: El,
        none: bool,
    ) -> El {
        let c = p();
        let ready = !self.fresh.text.trim().is_empty();
        let mut content = col()
            .w_full()
            .max_w(WIDTH)
            .gap(14.)
            .child(
                label(about, body(13.5, 450.).lh(20.), c.ink2)
                    .w_full()
                    .wrap(),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.)
                    .center_y()
                    .child(field(
                        Field {
                            key,
                            glyph: Some(&icons::PLUS),
                            hint,
                            edit: &self.fresh,
                        },
                        |ui: &mut Ui| ui.edit::<Self>(|s| &mut s.fresh),
                        |_, _| {},
                        |ui, _| create(ui),
                    ))
                    .child(
                        button("group-create", t("create"))
                            .primary()
                            .disabled(!ready)
                            .on(|ui, _| create(ui)),
                    ),
            );
        if !none {
            content = content.child(lines);
        }
        scroller_at(
            "groups-scroll",
            &self.place,
            col().w_full().px(g).pt(2.).pb(40.).child(content),
        )
    }

    /// One line: its name, or the field to change it.
    fn entry(&self, key: &str, name: &str, count: u32, of: RuleField, tag: Option<&Tag>) -> El {
        let c = p();
        let mut entry = line(key.to_owned())
            .focusable(true)
            .role("listitem")
            .label(format!("{name}, {count}"));
        if let Some(naming) = self.naming.as_ref().filter(|n| n.key == key) {
            return entry
                .child(field(
                    Field {
                        key: "group-name",
                        glyph: None,
                        hint: t("name"),
                        edit: &naming.edit,
                    },
                    |ui: &mut Ui| ui.edit_opt::<Self>(|s| s.naming.as_mut().map(|n| &mut n.edit)),
                    |_, _| {},
                    |ui, _| rename(ui),
                ))
                .child(button("group-rename", t("save")).on(|ui, _| rename(ui)))
                .child(tool("group-cancel", &icons::CLOSE, t("cancel"), |ui, _| {
                    screen(ui, |s, _| s.naming = None)
                }));
        }
        entry = entry.child(match tag {
            None => icon(&icons::DRAG, 16.)
                .color(c.ink3)
                .cursor(Cursor::Grab)
                .help(t("drag-to-reorder")),
            Some(tag) => {
                let anchor = format!("{key}-color");
                let open = anchor.clone();
                row()
                    .key(anchor)
                    .role("button")
                    .label(t("tag-color"))
                    .help(t("tag-color"))
                    .focusable(true)
                    .size(26., 26.)
                    .center()
                    .radius(3.)
                    .hover(c.hover)
                    .cursor(Cursor::Pointer)
                    .child(
                        el().size(14., 14.)
                            .radius(3.)
                            .fill(tag.color.map_or(c.line_strong, Color::srgb)),
                    )
                    .on_press(move |ui: &mut Ui| ui.overlays().toggle(&open))
            }
        });
        let value = name.to_owned();
        let edit = (key.to_owned(), name.to_owned());
        let actions = vec![
            tool(
                format!("{key}-open"),
                &icons::LIBRARY,
                t("category-open"),
                move |ui, tx| show(ui, tx, pick_of(of, &value, None)),
            ),
            tool(
                format!("{key}-rename"),
                &icons::EDIT,
                t("rename"),
                move |ui, tx| start(ui, tx, &edit.0, &edit.1),
            ),
            match tag {
                None => {
                    let name = name.to_owned();
                    tool(
                        format!("{key}-delete"),
                        &icons::TRASH,
                        t("delete"),
                        move |ui, _| delete_category(ui, &name),
                    )
                }
                Some(tag) => {
                    let tag = tag.clone();
                    tool(
                        format!("{key}-delete"),
                        &icons::TRASH,
                        t("delete"),
                        move |ui, _| delete_tag(ui, &tag),
                    )
                }
            },
        ];
        entry
            .child(
                label(name.to_owned(), body(14., 580.), c.ink)
                    .grow(1.)
                    .shrink()
                    .truncate(),
            )
            .child(reveal(key.to_owned(), actions))
            .child(
                label(number(f64::from(count)), figures(14., 500.), c.ink3)
                    .w(56.)
                    .align(Align::End)
                    .pr(8.),
            )
    }

    pub(super) fn manage_keys(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(key) = tx
            .focused()
            .and_then(|k| k.rsplit('/').next())
            .map(str::to_owned)
        else {
            return false;
        };
        let Some(shelves) = &self.shelves else {
            return false;
        };
        if let Some(i) = key
            .strip_prefix("category-")
            .and_then(|i| i.parse::<usize>().ok())
        {
            let Some(name) = shelves.categories.get(i).map(|c| c.name.clone()) else {
                return false;
            };
            let last = shelves.categories.len() - 1;
            match e.key {
                Key::Up if e.mods.alt && i > 0 => {
                    arrange_in(self, ui, &name, i - 1);
                    tx.focus_when_shown(format!("category-{}", i - 1), true);
                }
                Key::Down if e.mods.alt => {
                    arrange_in(self, ui, &name, i + 2);
                    tx.focus_when_shown(format!("category-{}", (i + 1).min(last)), true);
                }
                Key::Function(2) => self.name(tx, &key, &name),
                Key::Delete => delete_category(ui, &name),
                _ => return false,
            }
            return true;
        }
        if let Some(id) = key
            .strip_prefix("tag-")
            .and_then(|i| i.parse::<i64>().ok())
            .map(TagId)
        {
            let Some(tag) = shelves.tags.iter().find(|t| t.id == id).cloned() else {
                return false;
            };
            match e.key {
                Key::Function(2) => self.name(tx, &key, &tag.name),
                Key::Delete => delete_tag(ui, &tag),
                _ => return false,
            }
            return true;
        }
        false
    }
    fn name(&mut self, tx: &mut Tx, key: &str, name: &str) {
        self.naming = Some(Naming {
            key: key.to_owned(),
            edit: TextEdit::new(name),
        });
        tx.focus_when_shown("group-name", true);
    }
}

fn start(ui: &mut Ui, tx: &mut Tx, key: &str, name: &str) {
    ui.with::<CollectionsScreen, _>(|s, _| s.name(tx, key, name));
}
fn create(ui: &mut Ui) {
    screen(ui, |s, ui| {
        let name = s.fresh.text.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let tags = s.tab == super::Tab::Tags;
        let n = s.shelves.as_ref().map_or(0, |s| s.tags.len());
        let color = act::TAG_COLORS[n % act::TAG_COLORS.len()];
        let app = ui.app.clone();
        ui.act(
            async move {
                app.query(move |library| {
                    if tags {
                        library.create_tag(&name, Some(color)).map(|_| ())
                    } else {
                        library.create_category(&name).map(|_| ())
                    }
                })
                .await
            },
            |ui, (), _| screen(ui, |s, _| s.fresh = TextEdit::new("")),
        );
    });
}
fn rename(ui: &mut Ui) {
    screen(ui, |s, ui| {
        let Some(naming) = &s.naming else { return };
        let name = naming.edit.text.trim().to_owned();
        let Some(shelves) = &s.shelves else { return };
        if name.is_empty() {
            return;
        }
        let app = ui.app.clone();
        let done = |ui: &mut Ui, (): (), _: &mut Tx| screen(ui, |s, _| s.naming = None);
        if let Some(category) = naming
            .key
            .strip_prefix("category-")
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| shelves.categories.get(i))
        {
            let old = category.name.clone();
            ui.act(
                async move {
                    app.query(move |library| library.rename_category(&old, &name))
                        .await
                },
                done,
            );
        } else if let Some(tag) = shelves
            .tags
            .iter()
            .find(|t| naming.key == format!("tag-{}", t.id))
        {
            let (id, color) = (tag.id, tag.color);
            ui.act(
                async move {
                    app.query(move |library| library.edit_tag(id, &name, color))
                        .await
                },
                done,
            );
        }
    });
}
fn arrange(ui: &mut Ui, name: &str, to: usize) {
    screen(ui, |s, ui| arrange_in(s, ui, name, to));
}
fn arrange_in(s: &mut CollectionsScreen, ui: &mut Ui, name: &str, to: usize) {
    s.landing = None;
    let Some(shelves) = &s.shelves else { return };
    let before: Vec<&str> = shelves.categories.iter().map(|c| c.name.as_str()).collect();
    let order: Vec<String> = moved(&before, name, to)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let app = ui.app.clone();
    ui.act(
        async move {
            app.query(move |library| library.reorder_categories(&order))
                .await
        },
        |_, (), _| {},
    );
}
fn delete_category(ui: &mut Ui, name: &str) {
    let (app, name) = (ui.app.clone(), name.to_owned());
    let text = t_args("notice-deleted", &[("name", &name)]);
    ui.act(
        async move { app.delete_category(name).await },
        move |ui, undo, _| act::done(ui, text, undo),
    );
}
fn delete_tag(ui: &mut Ui, tag: &Tag) {
    let (app, id) = (ui.app.clone(), tag.id);
    let text = t_args("notice-deleted", &[("name", &tag.name)]);
    ui.act(
        async move { app.delete_tag(id).await },
        move |ui, undo, _| act::done(ui, text, undo),
    );
}

fn category_menu(name: &str, i: usize, count: usize) -> Vec<Item> {
    let with = |run: fn(&mut Ui, &mut Tx, &str, usize)| {
        let name = name.to_owned();
        move |ui: &mut Ui, tx: &mut Tx| run(ui, tx, &name, i)
    };
    vec![
        Item::new(
            "group-open",
            t("category-open"),
            with(|ui, tx, name, _| show(ui, tx, pick_of(RuleField::Category, name, None))),
        )
        .glyph(&icons::LIBRARY),
        Item::new(
            "group-edit",
            t("rename"),
            with(|ui, tx, name, i| start(ui, tx, &format!("category-{i}"), name)),
        )
        .glyph(&icons::EDIT)
        .hint("F2"),
        Item::new(
            "group-up",
            t("move-up"),
            with(|ui, _, name, i| arrange(ui, name, i.saturating_sub(1))),
        )
        .glyph(&icons::UP)
        .enabled(i > 0),
        Item::new(
            "group-down",
            t("move-down"),
            with(|ui, _, name, i| arrange(ui, name, i + 2)),
        )
        .glyph(&icons::DOWN)
        .enabled(i + 1 < count),
        Item::rule(),
        Item::new(
            "group-delete",
            t("delete"),
            with(|ui, _, name, _| delete_category(ui, name)),
        )
        .glyph(&icons::TRASH)
        .danger(),
    ]
}
fn tag_menu(tag: &Tag) -> Vec<Item> {
    let with = |run: fn(&mut Ui, &mut Tx, &Tag)| {
        let tag = tag.clone();
        move |ui: &mut Ui, tx: &mut Tx| run(ui, tx, &tag)
    };
    vec![
        Item::new(
            "group-open",
            t("category-open"),
            with(|ui, tx, tag| show(ui, tx, pick_of(RuleField::Tag, &tag.name, None))),
        )
        .glyph(&icons::LIBRARY),
        Item::new(
            "group-edit",
            t("rename"),
            with(|ui, tx, tag| start(ui, tx, &format!("tag-{}", tag.id), &tag.name)),
        )
        .glyph(&icons::EDIT)
        .hint("F2"),
        Item::new(
            "group-color",
            t("tag-color"),
            with(|ui, _, tag| ui.overlays().toggle(&format!("tag-{}-color", tag.id))),
        )
        .glyph(&icons::PALETTE),
        Item::rule(),
        Item::new(
            "group-delete",
            t("delete"),
            with(|ui, _, tag| delete_tag(ui, tag)),
        )
        .glyph(&icons::TRASH)
        .danger(),
    ]
}
fn colors(tag: &Tag) -> El {
    let c = p();
    let (id, name) = (tag.id, tag.name.clone());
    popover("tag-colors")
        .padding(10.)
        .child(row().w(5. * 32.).gaps(4., 4.).flex_wrap().children(
            act::TAG_COLORS.into_iter().map(|color| {
                let on = tag.color == Some(color);
                let name = name.clone();
                row()
                    .key(format!("color-{color:06x}"))
                    .role("radio")
                    .label(format!("{} #{color:06x}", t("tag-color")))
                    .checked(on)
                    .focusable(true)
                    .size(28., 28.)
                    .center()
                    .radius(4.)
                    .border(2., if on { c.ink } else { Color::TRANSPARENT })
                    .cursor(Cursor::Pointer)
                    .child(el().size(18., 18.).radius(3.).fill(Color::srgb(color)))
                    .on_press(move |ui: &mut Ui| {
                        ui.overlays().close();
                        let (app, name) = (ui.app.clone(), name.clone());
                        ui.act(
                            async move {
                                app.query(move |library| library.edit_tag(id, &name, Some(color)))
                                    .await
                            },
                            |_, (), _| {},
                        );
                    })
            }),
        ))
}
