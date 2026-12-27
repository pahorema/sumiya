//! The controls around a shelf: what is above the titles, and the bars that come up
//! from below when titles are chosen or carried.
use super::{
    LibraryScreen, Order, act,
    assign::{Assign, Kind},
    duplicates,
    tiles::{self, Column, Titles},
};
use crate::{
    Ui,
    kit::*,
    overlay::{self, Item, Question},
    screens::collections::editor,
};
use rune::ScrollSpec;
use sumiya_core::{GroupBy, LibraryView, MangaId, SortKey};
use sumiya_i18n::{Named, number, t, t_args};
use sumiya_library::UpdateScope;
use sumiya_services::Change;

type Press = Box<dyn Fn(&mut Ui, &mut Tx)>;

fn screen(ui: &mut Ui, f: impl FnOnce(&mut LibraryScreen, &mut Ui)) {
    ui.with::<LibraryScreen, _>(f);
}

impl LibraryScreen {
    /// Beside the title of the page.
    pub(super) fn tools(&self, ui: &Ui) -> Vec<El> {
        let mut tools = Vec::new();
        let any = !self.found.is_empty();
        let compact = room() < 620. || frame().landscape();
        if any && !compact {
            tools.push(tool_state(
                "shelf-select",
                &icons::SELECT,
                t("select"),
                self.selection.is_active(),
                |ui, _| screen(ui, |s, _| s.toggle_selection()),
            ));
            tools.push(tool(
                "shelf-random",
                &icons::DICE,
                t("library-random"),
                |ui, _| screen(ui, |s, ui| s.random(ui)),
            ));
        }
        if self.collection.is_none() && !compact {
            tools.push(tool(
                "shelf-update",
                &icons::REFRESH,
                t("library-update"),
                |ui, _| act::update(ui, UpdateScope::Library),
            ));
        }
        let mut more = Vec::new();
        if any && compact {
            more.push(
                Item::new("menu-select", t("select"), |ui, _| {
                    screen(ui, |s, _| s.toggle_selection())
                })
                .glyph(&icons::SELECT),
            );
            more.push(
                Item::new("menu-random", t("library-random"), |ui, _| {
                    screen(ui, |s, ui| s.random(ui))
                })
                .glyph(&icons::DICE),
            );
        }
        if any {
            more.push(
                Item::new("menu-all", t("select-all"), |ui, _| {
                    screen(ui, |s, _| s.select_all());
                })
                .glyph(&icons::CHECK_ALL)
                .hint("Ctrl+A"),
            );
        }
        match &self.about {
            None if self.collection.is_none() => {
                if compact {
                    more.push(
                        Item::new("menu-update", t("library-update"), |ui, _| {
                            act::update(ui, UpdateScope::Library)
                        })
                        .glyph(&icons::REFRESH),
                    );
                }
                more.push(
                    Item::new("menu-duplicates", t("library-duplicates"), |ui, _| {
                        duplicates::open(ui)
                    })
                    .glyph(&icons::MERGE),
                );
                more.push(Item::rule());
                more.push(
                    Item::new("menu-file", t("open-file"), |ui, tx| {
                        crate::files::open(ui, tx, false)
                    })
                    .glyph(&icons::FILE),
                );
                more.push(
                    Item::new("menu-folder", t("library-folder-add"), crate::files::follow)
                        .glyph(&icons::FOLDER_PLUS),
                );
            }
            Some(c) => {
                let (edit, gone) = (c.clone(), c.clone());
                let title = if c.rule.is_some() {
                    "collection-edit-rules"
                } else {
                    "collection-edit"
                };
                more.push(
                    Item::new("menu-edit", t(title), move |ui, tx| {
                        editor::open(ui, tx, Some(edit.clone()), None)
                    })
                    .glyph(&icons::EDIT),
                );
                more.push(
                    Item::new("menu-delete", t("collection-delete"), move |ui, _| {
                        crate::screens::collections::delete(ui, &gone, true);
                    })
                    .glyph(&icons::TRASH)
                    .danger(),
                );
            }
            None => {}
        }
        overlay::menu(ui, "shelf-more", Align::End, more);
        tools.push(
            tool("shelf-more", &icons::MORE, t("more"), |ui, _| {
                ui.overlays().toggle("shelf-more")
            })
            .has_popup(rune::HasPopup::Menu),
        );
        tools
    }

    fn toggle_selection(&mut self) {
        self.preview.close();
        if self.selection.is_active() {
            self.selection.clear();
        } else {
            self.selection.mode = true;
        }
    }

    fn toggle_filters(ui: &mut Ui, tx: &mut Tx) {
        if frame().mobile {
            ui.overlays().show(ShelfOptions { tab: 0 });
            return;
        }
        screen(ui, |s, _| {
            s.preview.close();
            s.panel.open = !s.panel.open;
            if s.panel.open && !crate::theme::is_mobile() {
                tx.focus_when_shown("filter-search", true);
            }
        });
    }

    /// Under the title: search, filters, order, view.
    pub(super) fn controls(&self, ui: &Ui) -> Vec<El> {
        let narrow = room() < 760. || frame().mobile;
        let on = self.filters.picks.len();
        let mut filter = if narrow {
            row().child(tool_state(
                "filters-toggle",
                &icons::FILTER,
                t(if frame().mobile {
                    "library-options"
                } else {
                    "filters"
                }),
                self.panel.open || on > 0,
                Self::toggle_filters,
            ))
        } else {
            let title = if on > 0 {
                format!("{} {}", t("filters"), number(on as f64)).into()
            } else {
                t("filters")
            };
            button("filters-toggle", title)
                .glyph(&icons::FILTER)
                .on(Self::toggle_filters)
        };
        if !narrow && (self.panel.open || on > 0) {
            filter = filter.fill(p().accent_soft);
        }
        let search = self
            .search_field()
            .max_w(if narrow { 4000. } else { 340. })
            .min_w(180.);
        if frame().mobile {
            return vec![search, filter];
        }
        let (order, turn, groups) = self.order_controls(ui, 172., 188.);
        let view = ui.settings().library.view;
        let views = segmented_icons(
            "shelf-view",
            &[
                ("grid", &icons::GRID, t("view-grid")),
                ("compact", &icons::GRID_SMALL, t("view-compact")),
                ("list", &icons::LIST, t("view-list")),
                ("detailed", &icons::ROW_TALL, t("view-detailed")),
            ],
            LibraryView::CHOICES.iter().position(|v| *v == view),
            |ui, i| ui.change(|s| s.library.view = LibraryView::CHOICES[i]),
        );
        let look = tool_state(
            "shelf-look",
            &icons::ADJUST,
            t("library-look"),
            ui.window().overlays.is_open("shelf-look"),
            |ui, _| ui.overlays().toggle("shelf-look"),
        )
        .has_popup(rune::HasPopup::Dialog);
        if ui.window().overlays.is_open("shelf-look") {
            float(look_panel(ui).anchored_fit(
                "shelf-look".to_owned(),
                Side::Bottom,
                Align::End,
                4.,
            ));
        }
        vec![
            search,
            filter,
            row().gap(2.).center_y().child(order).child(turn),
            groups,
            el().grow(1.).min_w(0.),
            views,
            look,
        ]
    }

    fn order_controls(&self, ui: &Ui, order_width: f32, group_width: f32) -> (El, El, El) {
        let Order {
            sort,
            descending,
            group,
        } = self.order(ui);
        let by_hand = self.about.as_ref().is_some_and(|c| c.rule.is_none());
        let sorts = act::sorts(by_hand);
        let names = sorts.iter().map(|s| s.name()).collect();
        let current = sorts.iter().position(|s| *s == sort);
        let order = select(
            ui,
            "shelf-sort",
            t("sort"),
            names,
            current,
            order_width,
            move |ui, i| {
                let key = sorts[i];
                screen(ui, |s, ui| {
                    if key == SortKey::Random {
                        ui.app.library().shuffle();
                    }
                    s.set_order(ui, |o| {
                        // Dates and amounts are wanted from the largest, names from the first.
                        if o.sort != key {
                            o.descending = matches!(
                                key,
                                SortKey::LastRead
                                    | SortKey::Unread
                                    | SortKey::Chapters
                                    | SortKey::Added
                                    | SortKey::Updated
                                    | SortKey::Rating
                                    | SortKey::Year
                                    | SortKey::Progress
                            );
                        }
                        o.sort = key;
                    });
                });
            },
        );
        let turn = if sort == SortKey::Random {
            tool(
                "shelf-shuffle",
                &icons::DICE,
                t("library-shuffle"),
                |ui, _| {
                    ui.app.library().shuffle();
                    screen(ui, |s, ui| s.set_order(ui, |_| {}));
                },
            )
        } else {
            tool(
                "shelf-direction",
                if descending { &icons::DOWN } else { &icons::UP },
                t(if descending {
                    "descending"
                } else {
                    "ascending"
                }),
                |ui, _| {
                    screen(ui, |s, ui| {
                        s.set_order(ui, |o| o.descending = !o.descending)
                    });
                },
            )
            .disabled(sort == SortKey::Manual)
            .opacity(if sort == SortKey::Manual { 0.35 } else { 1. })
        };
        let groups = select(
            ui,
            "shelf-group",
            t("group"),
            GroupBy::CHOICES
                .iter()
                .map(|g| {
                    if *g == GroupBy::None {
                        t("group-none")
                    } else {
                        t_args("group-by", &[("name", &g.name().to_lowercase())]).into()
                    }
                })
                .collect(),
            GroupBy::CHOICES.iter().position(|g| *g == group),
            group_width,
            |ui, i| {
                ui.desk().put(move |ui, tx| {
                    screen(ui, |s, ui| {
                        s.folded.clear();
                        s.set_order(ui, |o| o.group = GroupBy::CHOICES[i]);
                        s.rewind = true;
                        s.rewind(tx);
                    });
                });
            },
        );
        (order, turn, groups)
    }

    fn search_field(&self) -> El {
        field(
            Field {
                key: "shelf-search",
                glyph: Some(&icons::SEARCH),
                hint: t(if self.collection.is_some() {
                    "search"
                } else {
                    "library-search"
                }),
                edit: &self.search,
            },
            |ui: &mut Ui| ui.edit::<Self>(|s| &mut s.search),
            |ui, tx| {
                screen(ui, |s, _| {
                    s.refilter();
                    s.rewind = true;
                    s.rewind(tx);
                });
            },
            |ui, tx| {
                // Return goes on to the first title found.
                screen(ui, |s, _| {
                    if s.drawn().count() > 0 {
                        s.go_to(tx, 0);
                    }
                });
            },
        )
    }

    /// The conditions in force, under the controls.
    pub(super) fn active(&self, chips: Vec<El>, g: f32) -> El {
        let mut line = row()
            .key("active-filters")
            .w_full()
            .px(g)
            .pb(12.)
            .gaps(6., 6.)
            .center_y()
            .flex_wrap()
            .children(chips);
        line = line.child(quiet_link("filters-clear", t("filter-clear"), |ui, _| {
            screen(ui, |s, ui| s.narrow(ui, super::Filters::clear));
        }));
        if self.collection.is_none() {
            line = line.child(quiet_link(
                "filters-save",
                t("filter-save-as-collection"),
                |ui, tx| {
                    let rule = ui.screen::<Self>().and_then(|s| s.filters.rule());
                    editor::open(ui, tx, None, rule);
                },
            ));
        }
        // Long sets of chips must leave room for the titles, even in a short window.
        let rows = (frame().h / frame().text / 220.).floor().clamp(1., 3.);
        scrolling(
            col()
                .key("filter-chips")
                .w_full()
                .max_h(rows * ((26. * frame().text).round() + 6.) + 6.)
                .scroll(ScrollSpec::default())
                .child(line),
        )
        .w_full()
    }

    /// Names of the columns of the list; most of them sort it.
    pub(super) fn columns_head(&self, ui: &Ui, columns: &[Column], g: f32) -> El {
        let c = p();
        let order = self.order(ui);
        let cell = |key: &str, name: Cow<'static, str>, sort: SortKey| {
            let on = order.sort == sort;
            let mut head = row()
                .key(format!("column-{key}"))
                .role("button")
                .label(name.clone())
                .focusable(true)
                .h(30.)
                .gap(4.)
                .center_y()
                .cursor(Cursor::Pointer)
                .child(
                    label(
                        name,
                        body(12., if on { 620. } else { 520. }),
                        if on { c.ink } else { c.ink3 },
                    )
                    .truncate(),
                )
                .on_press(move |ui: &mut Ui| {
                    screen(ui, |s, ui| {
                        s.set_order(ui, |o| {
                            if o.sort == sort {
                                o.descending = !o.descending;
                            } else {
                                o.sort = sort;
                                o.descending = !matches!(sort, SortKey::Title | SortKey::Source);
                            }
                        });
                    });
                });
            if on {
                head = head.child(
                    icon(
                        if order.descending {
                            &icons::DOWN
                        } else {
                            &icons::UP
                        },
                        12.,
                    )
                    .color(c.accent_ink),
                );
            }
            head
        };
        row().key("columns").w_full().px(g).child(
            row()
                .w_full()
                .pl(8.)
                .pr(6.)
                .gap(14.)
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line_strong)
                .child(
                    cell("title", t("title"), SortKey::Title)
                        .grow(1.)
                        .shrink()
                        .min_w(0.),
                )
                .children(columns.iter().map(|column| {
                    let (key, name, sort) = match column {
                        Column::Progress => ("progress", t("sort-progress"), SortKey::Progress),
                        // Nothing sorts by it.
                        Column::State => {
                            let head = label(t("group-state"), body(12., 520.), c.ink3);
                            return row()
                                .h(30.)
                                .center_y()
                                .child(head)
                                .w(tiles::column_width(*column));
                        }
                        Column::Read => ("read", t("sort-last-read"), SortKey::LastRead),
                        Column::Latest => ("latest", t("sort-updated"), SortKey::Updated),
                        Column::Rating => ("rating", t("rating"), SortKey::Rating),
                        Column::Source => ("source", t("source"), SortKey::Source),
                    };
                    cell(key, name, sort).w(tiles::column_width(*column))
                })),
        )
    }

    /// What can be done to the chosen titles.
    pub(super) fn bulk(&self, ui: &Ui, width: f32) -> El {
        let c = p();
        let n = self.selection.len();
        if frame().mobile {
            return selection_bar(
                n,
                |ui| screen(ui, |s, _| s.selection.clear()),
                |ui| screen(ui, |s, _| s.select_all()),
                |ui, _| {
                    screen(ui, |s, ui| {
                        let from = s
                            .collection
                            .filter(|_| s.about.as_ref().is_some_and(|c| c.rule.is_none()))
                            .map_or(act::From::Anywhere, act::From::Collection);
                        act::menu(ui, s.chosen(), (0., 0.), from);
                    });
                },
            );
        }
        let slim = width < 900. * frame().text.max(1.);
        let act_on = |run: fn(&mut Ui, &mut Tx, Vec<MangaId>)| {
            move |ui: &mut Ui, tx: &mut Tx| {
                let ids = ui.screen::<Self>().map(Self::chosen).unwrap_or_default();
                run(ui, tx, ids);
            }
        };
        let mut bar = row().gap(2.).center_y();
        let entry =
            |key: &'static str, glyph: &'static Icon, name: Cow<'static, str>, run: Press| {
                let face = if slim {
                    tool(key, glyph, name, move |ui, tx| run(ui, tx))
                } else {
                    button(key, name)
                        .quiet()
                        .glyph(glyph)
                        .on(move |ui, tx| run(ui, tx))
                };
                if n == 0 {
                    face.disabled(true).opacity(0.4)
                } else {
                    face
                }
            };
        let toggle =
            |key: &'static str| Box::new(move |ui: &mut Ui, _: &mut Tx| ui.overlays().toggle(key));
        // Each menu item owns its targets. Only materialize the one open menu.
        let overlays = &ui.window().overlays;
        if overlays.is_open("bulk-state") {
            overlay::menu(
                ui,
                "bulk-state",
                Align::Start,
                act::states(&self.chosen(), None),
            );
        } else if overlays.is_open("bulk-rating") {
            overlay::menu(
                ui,
                "bulk-rating",
                Align::Start,
                act::ratings(&self.chosen(), None),
            );
        } else if overlays.is_open("bulk-download") {
            overlay::menu(
                ui,
                "bulk-download",
                Align::Start,
                act::downloads(&self.chosen()),
            );
        }
        bar = bar
            .child(entry(
                "bulk-state",
                &icons::EYE,
                t("title-state"),
                toggle("bulk-state"),
            ))
            .child(entry(
                "bulk-rating",
                &icons::STAR,
                t("rating"),
                toggle("bulk-rating"),
            ))
            .child(entry(
                "bulk-category",
                &icons::LIBRARY,
                t("group-category"),
                Box::new(act_on(|ui, tx, ids| {
                    Assign::open(ui, tx, ids, Kind::Category)
                })),
            ))
            .child(entry(
                "bulk-tag",
                &icons::TAG,
                t("group-tag"),
                Box::new(act_on(|ui, tx, ids| Assign::open(ui, tx, ids, Kind::Tag))),
            ))
            .child(entry(
                "bulk-collection",
                &icons::SHELVES,
                t("rule-field-collection"),
                Box::new(act_on(|ui, tx, ids| {
                    Assign::open(ui, tx, ids, Kind::Collection)
                })),
            ));
        if overlays.is_open("bulk-more") {
            let one = |key: &'static str,
                       title: Cow<'static, str>,
                       glyph: &'static Icon,
                       run: fn(&mut Ui, &mut Tx, Vec<MangaId>)| {
                Item::new(key, title, act_on(run)).glyph(glyph)
            };
            let mut more = vec![
                one(
                    "bulk-read",
                    t("chapter-mark-read"),
                    &icons::CHECK_ALL,
                    |ui, _, ids| act::change(ui, ids, Change::Read(true)),
                ),
                one(
                    "bulk-unread",
                    t("chapter-mark-unread"),
                    &icons::RESTORE,
                    |ui, _, ids| act::change(ui, ids, Change::Read(false)),
                ),
                one("bulk-pin", t("title-pin"), &icons::PIN, |ui, _, ids| {
                    act::change(ui, ids, Change::Pinned(true))
                }),
                one(
                    "bulk-update",
                    t("library-update"),
                    &icons::REFRESH,
                    |ui, _, ids| act::update(ui, UpdateScope::Titles(ids)),
                ),
                one("bulk-edit", t("title-edit"), &icons::EDIT, |ui, _, ids| {
                    crate::screens::title::edit::open(ui, ids)
                }),
                Item::rule(),
            ];
            if let Some((id, _)) = self
                .collection
                .zip(self.about.as_ref().filter(|c| c.rule.is_none()))
            {
                more.push(
                    Item::new(
                        "bulk-uncollect",
                        t("collection-remove-from"),
                        move |ui, _| {
                            let ids = ui.screen::<Self>().map(Self::chosen).unwrap_or_default();
                            act::change(ui, ids, Change::Collection(id, false));
                        },
                    )
                    .glyph(&icons::MINUS),
                );
            }
            more.push(
                one(
                    "bulk-remove",
                    t("library-remove"),
                    &icons::TRASH,
                    |ui, _, ids| remove_many(ui, ids),
                )
                .danger(),
            );
            overlay::menu(ui, "bulk-more", Align::End, more);
        }
        bar = bar
            .child(entry(
                "bulk-download",
                &icons::DOWNLOAD,
                t("chapter-download"),
                toggle("bulk-download"),
            ))
            .child(entry(
                "bulk-more",
                &icons::MORE,
                t("more"),
                toggle("bulk-more"),
            ));
        let head = row()
            .gap(4.)
            .center_y()
            .child(tool(
                "bulk-close",
                &icons::CLOSE,
                t("select-none"),
                |ui, _| screen(ui, |s, _| s.selection.clear()),
            ))
            .child(
                label(
                    t_args("selected-count", &[("count", &n.to_string())]),
                    body(13., 620.),
                    c.ink,
                )
                .nowrap()
                .pr(10.)
                .live_region(rune::LiveRegion::Polite),
            );
        let slab = row()
            .key("bulk")
            .role("toolbar")
            .label(t_args("selected-count", &[("count", &n.to_string())]))
            .max_w(width - 24.)
            .min_h(48.)
            .px(8.)
            .center_y()
            .radius(6.)
            .fill(c.surface)
            .border(1., c.line_strong)
            .shadow(2., 6., c.shadow)
            .shadow(16., 40., c.shadow)
            .child(head)
            .child(
                row()
                    .shrink()
                    .min_w(0.)
                    .scroll_x()
                    .scroll_x_wheel(true)
                    .child(bar),
            );
        row()
            .key("bulk-place")
            .pin(Some(0.), None, Some(0.), Some(20.))
            .justify_center()
            .transition(rise())
            .child(slab)
    }

    /// Where carried titles can be left: every category and every collection filled by
    /// hand.
    pub(super) fn shore(&self, width: f32) -> El {
        let c = p();
        let target = |key: String, name: String, glyph: &'static Icon, what: Change| {
            row()
                .key(key)
                .h(44.)
                .px(14.)
                .gap(9.)
                .center_y()
                .radius(4.)
                .fill(c.raised)
                .border(1., c.line)
                .hover(c.accent_soft)
                .child(icon(glyph, 16.).color(c.ink2))
                .child(
                    label(name, body(13., 560.), c.ink)
                        .nowrap()
                        .max_w(200.)
                        .truncate(),
                )
                .accepts_payload(|_: &Ui, payload| payload.is::<Titles>())
                .on_payload_drop_as(move |ui: &mut Ui, titles: &Titles, _, _| {
                    act::change(ui, titles.0.clone(), what.clone())
                })
        };
        let mut list = row().gaps(8., 8.).flex_wrap();
        for (i, category) in self.shelves.categories.iter().enumerate() {
            let what = Change::Category(category.name.clone(), true);
            list = list.child(target(
                format!("drop-category-{i}"),
                category.name.clone(),
                &icons::LIBRARY,
                what,
            ));
        }
        for collection in self
            .shelves
            .collections
            .iter()
            .filter(|c| c.rule.is_none() && Some(c.id) != self.collection)
        {
            let what = Change::Collection(collection.id, true);
            list = list.child(target(
                format!("drop-collection-{}", collection.id),
                collection.name.clone(),
                &icons::SHELVES,
                what,
            ));
        }
        list = list.child(
            row()
                .key("drop-new")
                .h(44.)
                .px(14.)
                .gap(9.)
                .center_y()
                .radius(4.)
                .border(1., c.line_strong)
                .border_dash(5., 4.)
                .hover(c.accent_soft)
                .child(icon(&icons::PLUS, 16.).color(c.accent_ink))
                .child(label(t("collection-new"), body(13., 560.), c.ink).nowrap())
                .accepts_payload(|_: &Ui, payload| payload.is::<Titles>())
                .on_payload_drop_as(|ui: &mut Ui, titles: &Titles, _, tx| {
                    Assign::open(ui, tx, titles.0.clone(), Kind::Collection);
                }),
        );
        col()
            .key("shore")
            .pin(Some(12.), None, Some(12.), Some(12.))
            .max_h((frame().h * 0.4).min(260.))
            .padding(14.)
            .gap(12.)
            .radius(6.)
            .fill(c.surface)
            .border(1., c.accent)
            .shadow(16., 40., c.shadow)
            .transition(rise())
            .child(label(t("library-drop-here"), display(16., 620.), c.ink))
            .child(
                scrolling(
                    col()
                        .key("shore-list")
                        .w(width - 54.)
                        .shrink()
                        .min_h(0.)
                        .scroll(ScrollSpec::default())
                        .child(list),
                )
                .shrink()
                .min_h(0.),
            )
    }
}

/// Many titles at once deserve a question, even with a way back.
fn remove_many(ui: &mut Ui, ids: Vec<MangaId>) {
    if ids.len() < 20 {
        act::remove(ui, ids);
        return;
    }
    let title = t_args("dialog-remove-titles", &[("count", &ids.len().to_string())]);
    ui.confirm(
        Question::new(
            title,
            t("dialog-remove-title-body"),
            t("remove"),
            move |ui, _| act::remove(ui, ids),
        )
        .danger(),
    );
}

fn quiet_link(
    key: &str,
    title: Cow<'static, str>,
    press: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    let c = p();
    row()
        .key(key.to_owned())
        .role("button")
        .label(title.clone())
        .focusable(true)
        .h((26. * frame().text).round())
        .px(7.)
        .center_y()
        .radius(3.)
        .hover(c.hover)
        .cursor(Cursor::Pointer)
        .child(label(title, body(12., 560.), c.ink2).nowrap())
        .on_press(press)
}

/// Size of the covers, density, and what is written on them.
struct ShelfOptions {
    tab: usize,
}

impl overlay::Dialog for ShelfOptions {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let Some(s) = ui.screen::<LibraryScreen>() else {
            return el();
        };
        let f = frame();
        let width = if f.landscape() {
            f.side_width()
        } else {
            f.w.min(540.)
        };
        let inner = width - 32.;
        let tabs = segmented(
            "shelf-options-tab",
            &[t("filters"), t("sort"), t("library-view")],
            Some(self.tab),
            (inner - 4.) / 3. / frame().text,
            |ui, tab| {
                if let Some(dialog) = ui.overlays().dialog_mut::<Self>() {
                    dialog.tab = tab;
                }
            },
        );
        let body = match self.tab {
            0 => s.panel.view(&s.filters, width, s.kept),
            1 => {
                let (order, turn, group) = s.order_controls(ui, inner - 52., inner);
                col()
                    .w_full()
                    .px(16.)
                    .gap(10.)
                    .child(label(t("sort"), body(14., 600.), p().ink))
                    .child(row().w_full().gap(8.).center_y().child(order).child(turn))
                    .child(label(t("group"), body(14., 600.), p().ink).mt(6.))
                    .child(group)
            }
            _ => col()
                .w_full()
                .px(16.)
                .gap(16.)
                .child(segmented(
                    "shelf-view",
                    &[
                        t("view-grid"),
                        t("view-compact"),
                        t("view-list"),
                        t("view-detailed"),
                    ],
                    LibraryView::CHOICES
                        .iter()
                        .position(|v| *v == ui.settings().library.view),
                    (inner - 4.) / 4. / frame().text,
                    |ui, i| ui.change(|s| s.library.view = LibraryView::CHOICES[i]),
                ))
                .child(look_panel(ui)),
        };
        let mut content = col()
            .w(width)
            .gap(12.)
            .child(row().w_full().px(16.).center_y().child(tabs));
        if self.tab == 0 {
            content = content
                .h(if f.landscape() {
                    (f.h - 22.).max(150.)
                } else {
                    (f.h - 56.).clamp(128., 648.)
                })
                .child(body.shrink().min_h(0.));
        } else {
            content = content.child(body);
        }
        let mut foot = row().w_full().px(16.).center_y().gap(8.);
        if self.tab == 0 && !s.filters.is_empty() {
            foot = foot.child(
                button("filters-reset", t("filter-clear"))
                    .quiet()
                    .on(|ui, _| {
                        screen(ui, |s, ui| s.narrow(ui, super::Filters::clear));
                    }),
            );
        }
        if !f.landscape() {
            content = content.child(
                foot.child(
                    button("shelf-options-done", t("done"))
                        .primary()
                        .on(|ui, _| ui.overlays().close_dialog())
                        .grow(1.),
                ),
            );
        } else if self.tab == 0 && !s.filters.is_empty() {
            content = content.child(foot);
        }
        overlay::from_below(
            "shelf-options",
            t("library-options"),
            col().w_full().center().child(content),
        )
    }
}

fn look_panel(ui: &Ui) -> El {
    let c = p();
    let look = &ui.settings().appearance;
    let line = |title: Cow<'static, str>, control: El| {
        row()
            .w_full()
            .min_h(36.)
            .gap(14.)
            .center_y()
            .child(
                label(title, body(13., 520.), c.ink)
                    .grow(1.)
                    .shrink()
                    .wrap(),
            )
            .child(control)
    };
    let grid = matches!(
        ui.settings().library.view,
        LibraryView::Grid | LibraryView::Compact
    );
    let width = if frame().mobile {
        frame().w.min(540.) - 32.
    } else {
        (frame().w - 24.).min(372.)
    };
    let mut panel = col().w_full().gap(2.);
    if grid {
        let size = f32::from(look.cover_width);
        panel = panel.child(line(
            t("set-appearance-cover-width"),
            slider(
                "cover-size",
                t("set-appearance-cover-width"),
                size,
                Range {
                    min: 96.,
                    max: 320.,
                    step: 4.,
                    neutral: 168.,
                },
                150.,
                |ui, v| {
                    ui.desk().put(move |ui, tx| {
                        tx.instant();
                        ui.change(|s| s.appearance.cover_width = v as u16);
                    });
                },
            ),
        ));
    }
    let density = segmented(
        "shelf-density",
        &[t("density-airy"), t("density-normal"), t("density-tight")],
        Some(usize::from(look.density)),
        ((width - 36.) / (3. * frame().text)).min(78.),
        |ui, i| ui.change(|s| s.appearance.density = i as u8),
    );
    let title = t("set-appearance-density");
    panel = panel
        .child(if frame().mobile || frame().text > 1.1 {
            col()
                .w_full()
                .gap(6.)
                .py(6.)
                .child(label(title, body(13., 520.), c.ink))
                .child(density)
        } else {
            line(title, density)
        })
        .child(rule().my(8.))
        .child(label(t("library-on-covers"), body(12., 620.), c.ink3).pb(4.));
    type Set = fn(&mut sumiya_core::Appearance, bool);
    let badges: [(&'static str, bool, Set); 6] = [
        ("unread", look.show_unread, |a, on| a.show_unread = on),
        ("saved", look.show_saved, |a, on| a.show_saved = on),
        ("progress", look.show_progress, |a, on| a.show_progress = on),
        ("language", look.show_language, |a, on| a.show_language = on),
        ("source", look.show_source, |a, on| a.show_source = on),
        ("preview", look.hover_preview, |a, on| a.hover_preview = on),
    ];
    for (key, on, set) in badges {
        if frame().mobile && key == "preview" {
            continue;
        }
        let title = if key == "preview" {
            t("set-appearance-hover-preview")
        } else {
            t(&format!("set-appearance-show-{key}"))
        };
        panel = panel.child(line(
            title.clone(),
            switch(format!("look-{key}"), title, on, move |ui, on| {
                ui.change(|s| set(&mut s.appearance, on))
            }),
        ));
    }
    if frame().mobile {
        return panel;
    }
    popover("shelf-look-menu").w(width).padding(14.).child(
        scrolling(
            col()
                .key("shelf-look-scroll")
                .w_full()
                .shrink()
                .min_h(0.)
                .scroll(ScrollSpec::default())
                .child(panel),
        )
        .w_full()
        .shrink()
        .min_h(0.),
    )
}
