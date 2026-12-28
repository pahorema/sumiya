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
    target: Target,
    edit: TextEdit,
}
#[derive(Clone, PartialEq, Eq)]
enum Target {
    Category(String),
    Tag(TagId),
}
impl Target {
    fn matches(&self, name: &str, tag: Option<&Tag>) -> bool {
        match (self, tag) {
            (Self::Category(old), None) => old.eq_ignore_ascii_case(name),
            (Self::Tag(id), Some(tag)) => *id == tag.id,
            _ => false,
        }
    }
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
            let mut entry = self.entry(&key, &name, category.count, RuleField::Category, None);
            if frame().mobile {
                if !self
                    .naming
                    .as_ref()
                    .is_some_and(|n| n.target.matches(&name, None))
                {
                    entry = entry.child(tool(
                        format!("{key}-more"),
                        &icons::MORE,
                        t("more"),
                        move |ui, _| {
                            ui.overlays()
                                .context_menu(0., 0., category_menu(&name, i, count));
                        },
                    ));
                }
                lines = lines.child(entry);
                continue;
            }
            let drag = name.clone();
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
            let entry = self.entry(&key, &tag.name, tag.count, RuleField::Tag, Some(tag));
            lines = lines.child(if frame().mobile {
                if self
                    .naming
                    .as_ref()
                    .is_some_and(|n| n.target.matches(&tag.name, Some(tag)))
                {
                    entry
                } else {
                    entry.child(tool(
                        format!("{key}-more"),
                        &icons::MORE,
                        t("more"),
                        move |ui, _| {
                            ui.overlays().context_menu(0., 0., tag_menu(&menu));
                        },
                    ))
                }
            } else {
                entry.on_secondary_press(move |ui: &mut Ui, at, _| {
                    let items = tag_menu(&menu);
                    ui.overlays().context_menu(at.x, at.y, items);
                })
            });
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
        let ready = !self.creating && !self.fresh.text.trim().is_empty();
        let mut content = col()
            .w_full()
            .max_w(WIDTH)
            .gap(14.)
            .child(
                label(
                    about,
                    body(13.5, 450.).lh((20. * frame().text).round()),
                    c.ink2,
                )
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
        if let Some(naming) = self.naming.as_ref().filter(|n| n.target.matches(name, tag)) {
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
            None if frame().mobile => icon(&icons::LIBRARY, 17.).color(c.ink3),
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
                    .size(touch(26., 48.), touch(26., 48.))
                    .press(c.press)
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
        if frame().mobile {
            return entry
                .child(
                    label(name.to_owned(), body(14.5, 580.), c.ink)
                        .grow(1.)
                        .shrink()
                        .wrap(),
                )
                .child(label(number(f64::from(count)), figures(14., 520.), c.ink3))
                .on_press(move |ui: &mut Ui, tx: &mut Tx| show(ui, tx, pick_of(of, &value, None)));
        }
        let edit = (tag.map(|t| t.id), name.to_owned());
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
                move |ui, tx| start(ui, tx, edit.0, &edit.1),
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
                Key::Function(2) => self.name(tx, None, &name),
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
                Key::Function(2) => self.name(tx, Some(id), &tag.name),
                Key::Delete => delete_tag(ui, &tag),
                _ => return false,
            }
            return true;
        }
        false
    }
    fn name(&mut self, tx: &mut Tx, tag: Option<TagId>, name: &str) {
        self.naming = Some(Naming {
            target: tag.map_or_else(|| Target::Category(name.to_owned()), Target::Tag),
            edit: TextEdit::new(name),
        });
        tx.focus_when_shown("group-name", true);
    }
}

fn start(ui: &mut Ui, tx: &mut Tx, tag: Option<TagId>, name: &str) {
    ui.with::<CollectionsScreen, _>(|s, _| s.name(tx, tag, name));
}
fn create(ui: &mut Ui) {
    screen(ui, |s, ui| {
        let name = s.fresh.text.trim().to_owned();
        if name.is_empty() || s.creating {
            return;
        }
        s.creating = true;
        let (page, tab) = (s.ctx.page, s.tab);
        let tags = s.tab == super::Tab::Tags;
        let n = s.shelves.as_ref().map_or(0, |s| s.tags.len());
        let color = act::TAG_COLORS[n % act::TAG_COLORS.len()];
        let app = ui.app.clone();
        let created = name.clone();
        ui.work(
            &sumiya_core::CancellationToken::new(),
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
            move |ui, result, _| {
                ui.with_page::<CollectionsScreen, _>(page, |s, _| {
                    s.creating = false;
                    if result.is_ok() && s.tab == tab && s.fresh.text.trim() == created {
                        s.fresh = TextEdit::new("");
                    }
                });
                if let Err(e) = result {
                    ui.report(&e);
                }
            },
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
        let target = naming.target.clone();
        let page = s.ctx.page;
        let color = match &target {
            Target::Category(_) => None,
            Target::Tag(id) => {
                let Some(tag) = shelves.tags.iter().find(|t| t.id == *id) else {
                    return;
                };
                tag.color
            }
        };
        ui.act(
            async move {
                app.query(move |library| {
                    match &target {
                        Target::Category(old) => library.rename_category(old, &name)?,
                        Target::Tag(id) => library.edit_tag(*id, &name, color)?,
                    }
                    Ok(target)
                })
                .await
            },
            move |ui, target, _| {
                ui.with_page::<CollectionsScreen, _>(page, |s, _| {
                    s.naming.take_if(|n| n.target == target);
                });
            },
        );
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
            with(|ui, tx, name, _| start(ui, tx, None, name)),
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
            with(|ui, tx, tag| start(ui, tx, Some(tag.id), &tag.name)),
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
    popover("tag-colors").padding(10.).child(
        row()
            .w(5. * touch(32., 52.))
            .gaps(4., 4.)
            .flex_wrap()
            .children(act::TAG_COLORS.into_iter().map(|color| {
                let on = tag.color == Some(color);
                let name = name.clone();
                row()
                    .key(format!("color-{color:06x}"))
                    .role("radio")
                    .label(format!("{} #{color:06x}", t("tag-color")))
                    .checked(on)
                    .focusable(true)
                    .size(touch(28., 48.), touch(28., 48.))
                    .press(c.press)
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
            })),
    )
}

#[test]
fn the_name_being_edited_follows_the_category_when_the_list_is_reordered() {
    use crate::{Route, screens::testing::until};

    crate::test_window(Route::Library, |window| {
        let app = window.state.app.clone();
        let library = app.library();
        library.create_category("Spring").unwrap();
        library.create_category("Autumn").unwrap();
        window.state.replace(Route::Collections);
        until(window, "categories", |w| {
            w.state
                .screen::<CollectionsScreen>()
                .unwrap()
                .shelves
                .is_some()
        });
        window.click("collections-tab-1");
        window.click("category-0-rename");
        window.update(|ui, _| {
            let screen = ui.screen_mut::<CollectionsScreen>().unwrap();
            screen.naming.as_mut().unwrap().edit = TextEdit::new("Summer");
        });
        library
            .reorder_categories(&["Autumn".into(), "Spring".into()])
            .unwrap();
        until(window, "reordered categories", |w| {
            let screen = w.state.screen::<CollectionsScreen>().unwrap();
            screen.shelves.as_ref().unwrap().categories[0].name == "Autumn"
        });
        window.click("group-rename");
        until(window, "renamed", |w| {
            w.state
                .screen::<CollectionsScreen>()
                .unwrap()
                .naming
                .is_none()
        });
        let list = library.categories().unwrap();
        assert_eq!(list[0].name, "Autumn");
        assert_eq!(list[1].name, "Summer");
    });
}
