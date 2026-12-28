//! The chapters of a title: the controls above them, the lines, and what can be done to
//! one or to many.
use super::{
    TitleScreen,
    chapters::{Row, Show, figure},
    name_of, read, rearrange, screen, under,
};
use crate::{
    Reading, Route, Ui,
    kit::*,
    overlay::{Dialog, Item, Question, dialog},
    screens::library::act,
    state::At,
};
use rune::{Key, KeyEvent, TextEdit};
use sumiya_core::{Chapter, ChapterId, DownloadState, MangaId};
use sumiya_downloads::{Control, Pick, Target};
use sumiya_i18n::{Named, date_short, number, relative, t, t_args};
use sumiya_library::Mark;

fn tools_height() -> f32 {
    54_f32.max((touch(34., 44.) * frame().text).round() + 12.)
}
fn volume_height() -> f32 {
    touch(40., 48.).max((28. * frame().text).round() + 8.)
}
fn gap_height() -> f32 {
    30_f32.max((20. * frame().text).round() + 10.)
}
pub(super) fn bulk_height() -> f32 {
    48_f32.max((32. * frame().text).round() + 16.)
}
pub(super) fn scroll_margin() -> f32 {
    (tools_height() + volume_height()).max(96.)
}

fn row_height() -> f32 {
    (dense(64., 56., 42.) * frame().text)
        .round()
        .max(touch(0., 48.))
}
fn chapter_key(id: ChapterId) -> String {
    format!("chapter-{id}")
}
pub(super) fn focus(tx: &mut Tx, id: ChapterId) {
    tx.scroll_into_view(format!("line-{id}"));
    tx.focus_when_shown(chapter_key(id), true);
}

impl TitleScreen {
    pub(super) fn tabs(&self, width: f32) -> El {
        row().w_full().h(tools_height()).center_y().child(segmented(
            "title-tabs",
            &[t("chapters"), t("details")],
            Some(usize::from(self.details)),
            110_f32.min(((width - 4.) / 2.).floor() / frame().text),
            |ui, i| screen(ui, |s, _| s.details = i == 1),
        ))
    }

    pub(super) fn list(&self, ui: &Ui, width: f32, tabs: bool) -> El {
        let c = p();
        if self.page.is_none() {
            return col().w_full().pt(tools_height()).child(skeleton());
        }
        let pins = Pins::new(true);
        let mut block = pins.group(col().w_full());
        if tabs {
            block = block.child(pins.row(self.tabs(width)));
        }
        block = block.child(pins.pin(self.controls(ui, width), 0.));
        if self.listing.rows.is_empty() {
            let bare = self.chapters().is_empty();
            let mut actions = Vec::new();
            if !bare
                && (self.look.show != Show::All
                    || self.look.group.is_some()
                    || !self.search.text.trim().is_empty())
            {
                actions.push(button("chapters-clear", t("filter-clear")).on(|ui, _| {
                    rearrange(ui, |s| {
                        s.search = TextEdit::new("");
                        s.look.show = Show::All;
                        s.look.group = None;
                    });
                }));
            } else if !bare {
                // All releases are hidden by group, not by the temporary filters.
                // Let the reader inspect one without changing the saved exclusions.
                actions.push(
                    col()
                        .gap(6.)
                        .child(label(t("chapter-group"), body(12.5, 560.), c.ink2))
                        .child(select(
                            ui,
                            "chapters-hidden",
                            t("chapter-group"),
                            self.groups.iter().cloned().map(Cow::Owned).collect(),
                            None,
                            width.min(260.),
                            |ui, i| rearrange(ui, move |s| s.look.group = s.groups.get(i).cloned()),
                        )),
                );
            }
            let title = t(if bare {
                "empty-chapters"
            } else {
                "empty-chapters-filter"
            });
            return block.child(
                pins.row(
                    col()
                        .w_full()
                        .pt(56.)
                        .pb(80.)
                        .gap(16.)
                        .items_start()
                        .child(label(title, display(22., 620.), c.ink2))
                        .children(actions),
                ),
            );
        }
        let rows = self.listing.rows.clone();
        let (keys, heights) = (rows.clone(), rows.clone());
        let (line, header, space) = (row_height(), volume_height(), gap_height());
        block.child(
            col()
                .key("chapters")
                .role("list")
                .w_full()
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    rows.len(),
                    line,
                    move |ui: &Ui, i| {
                        Cow::Owned(match keys[i] {
                            Row::Chapter(n) => ui
                                .screen::<Self>()
                                .and_then(|s| s.chapters().get(n))
                                .map_or_else(|| format!("row-{i}"), |c| format!("line-{}", c.id)),
                            _ => format!("row-{i}"),
                        })
                    },
                    move |ui: &Ui, i| {
                        let Some(s) = ui.screen::<Self>() else {
                            return el();
                        };
                        match rows.get(i) {
                            Some(Row::Volume {
                                number,
                                count,
                                unread,
                            }) => pins.pin(s.volume(i, *number, *count, *unread), tools_height()),
                            Some(Row::Gap(n)) => pins.row(gap(*n, width)),
                            Some(Row::Chapter(n)) => {
                                // The list gives its own name to whatever it holds.
                                s.chapters().get(*n).map_or_else(el, |c| {
                                    pins.row(el().w_full().child(s.line(c, width)))
                                })
                            }
                            None => el(),
                        }
                    },
                )
                .virtual_rows_version(self.version)
                .virtual_row_heights(move |_: &Ui, i| match heights.get(i) {
                    Some(Row::Volume { .. }) => header,
                    Some(Row::Gap(_)) => space,
                    _ => line,
                })
                .virtual_row_heights_version((
                    self.version,
                    line.to_bits(),
                    header.to_bits(),
                    space.to_bits(),
                ))
                .virtual_sticky_headers(self.listing.heads.clone()),
        )
    }

    /// Search, filters and order. They stay in view above the chapters.
    fn controls(&self, ui: &Ui, width: f32) -> El {
        let c = p();
        let scale = frame().text.max(1.);
        let narrow = width < 780. * scale;
        let names = [
            "filter-all",
            "filter-unread",
            "filter-saved",
            "filter-bookmarked-short",
        ]
        .map(t);
        let show = |ui: &mut Ui, i: usize| {
            rearrange(ui, move |s| s.look.show = Show::ALL[i]);
        };
        let current = Show::ALL.iter().position(|s| *s == self.look.show);
        let mut bar = row()
            .key("chapter-tools")
            .w_full()
            .h(tools_height())
            .gap(8.)
            .center_y()
            .fill(c.bg)
            .border_sides([0., 0., 1., 0.], c.line)
            .child(
                field(
                    Field {
                        key: "chapter-search",
                        glyph: Some(&icons::SEARCH),
                        hint: t("chapter-search"),
                        edit: &self.search,
                    },
                    |ui: &mut Ui| ui.edit::<Self>(|s| &mut s.search),
                    |ui, _| rearrange(ui, |_| {}),
                    |_, _| {},
                )
                .max_w(if narrow { 4000. } else { 260. })
                .min_w(110.),
            );
        if frame().mobile {
            let filtered = self.look.show != Show::All || self.look.group.is_some();
            return bar
                .child(tool_state(
                    "chapter-filter",
                    &icons::FILTER,
                    t("filters"),
                    filtered,
                    move |ui, _| {
                        let Some(s) = ui.screen::<Self>() else { return };
                        let mut items: Vec<_> = Show::ALL
                            .iter()
                            .enumerate()
                            .map(|(i, value)| {
                                let name = names[i].clone();
                                Item::new(format!("chapter-show-{i}"), name, move |ui, _| {
                                    show(ui, i)
                                })
                                .checked(*value == s.look.show)
                            })
                            .collect();
                        items.push(Item::rule());
                        for (oldest, key) in [
                            (true, "chapter-oldest-first"),
                            (false, "chapter-newest-first"),
                        ] {
                            items.push(
                                Item::new(key, t(key), move |ui, _| {
                                    rearrange(ui, move |s| s.look.oldest_first = oldest);
                                })
                                .checked(oldest == s.look.oldest_first),
                            );
                        }
                        ui.overlays().context_menu(0., 0., items);
                    },
                ))
                .child(tool("chapter-more", &icons::MORE, t("more"), |ui, _| {
                    let items = ui.screen::<Self>().map(Self::list_menu).unwrap_or_default();
                    ui.overlays().context_menu(0., 0., items);
                }));
        }
        bar = bar.child(if narrow {
            select(
                ui,
                "chapter-show",
                t("filter"),
                names.into(),
                current,
                (128. * scale).min(width * 0.34),
                show,
            )
        } else {
            segmented("chapter-show", &names, current, 88., show)
        });
        // Without room for it here the choice of the group is in the menu.
        if self.groups.len() > 1 && width >= 860. * scale {
            let groups = self.groups.clone();
            let mut options = vec![t("chapter-all-groups")];
            options.extend(groups.iter().cloned().map(Cow::Owned));
            let current = self
                .look
                .group
                .as_ref()
                .and_then(|g| groups.iter().position(|n| n == g))
                .map_or(0, |i| i + 1);
            bar = bar.child(select(
                ui,
                "chapter-group",
                t("chapter-group"),
                options,
                Some(current),
                176.,
                move |ui, i| {
                    let group = i.checked_sub(1).map(|i| groups[i].clone());
                    rearrange(ui, |s| s.look.group = group);
                },
            ));
        }
        let oldest = self.look.oldest_first;
        bar.child(el().grow(1.).min_w(0.))
            .child(
                label(
                    number(self.listing.order.len() as f64),
                    figures(14., 500.),
                    c.ink3,
                )
                .nowrap(),
            )
            .child(tool(
                "chapter-order",
                if oldest { &icons::UP } else { &icons::DOWN },
                t(if oldest {
                    "chapter-oldest-first"
                } else {
                    "chapter-newest-first"
                }),
                |ui, _| {
                    rearrange(ui, |s| s.look.oldest_first = !s.look.oldest_first);
                },
            ))
            .child(tool("chapter-more", &icons::MORE, t("more"), |ui, tx| {
                let items = ui.screen::<Self>().map(Self::list_menu).unwrap_or_default();
                under(tx, "chapter-more", items);
            }))
    }
    fn list_menu(&self) -> Vec<Item> {
        let any = !self.listing.order.is_empty();
        let mark = |what| {
            move |ui: &mut Ui, _: &mut Tx| {
                screen(ui, |s, ui| act::mark(ui, s.listing.order.clone(), what))
            }
        };
        let mut items = vec![
            Item::new("chapters-select", t("select"), |ui, _| {
                screen(ui, |s, _| s.selection.mode = true)
            })
            .glyph(&icons::SELECT)
            .enabled(any),
            Item::new("chapters-find", t("chapter-go-current"), |ui, tx| {
                screen(ui, |s, _| s.show_current(tx))
            })
            .glyph(&icons::PLAY)
            .enabled(self.page.as_ref().is_some_and(|p| p.resume.is_some())),
            Item::rule(),
            Item::new("chapters-read", t("chapter-mark-all"), mark(Mark::Read))
                .glyph(&icons::CHECK_ALL)
                .enabled(any),
            Item::new(
                "chapters-unread",
                t("chapter-mark-all-unread"),
                mark(Mark::Unread),
            )
            .glyph(&icons::RESTORE)
            .enabled(any),
        ];
        if self.groups.len() > 1 || self.groups.iter().any(|g| self.look.hidden.contains(g)) {
            let set = |group: Option<String>| {
                move |ui: &mut Ui, _: &mut Tx| {
                    let group = group.clone();
                    rearrange(ui, |s| s.look.group = group);
                }
            };
            let mut list = vec![
                Item::new("group-any", t("chapter-all-groups"), set(None))
                    .checked(self.look.group.is_none()),
            ];
            let limit = if frame().mobile {
                self.groups.len()
            } else {
                16
            };
            list.extend(self.groups.iter().take(limit).enumerate().map(|(i, name)| {
                Item::new(format!("group-{i}"), name.clone(), set(Some(name.clone())))
                    .checked(self.look.group.as_ref() == Some(name))
            }));
            items.push(Item::sub("chapters-group", t("chapter-group"), list).glyph(&icons::USER));
            let manga = self.id;
            let list = self.groups.iter().take(48).enumerate().map(|(i, name)| {
                let hidden = self.look.hidden.contains(name);
                let group = name.clone();
                Item::new(
                    format!("hide-{i}"),
                    name.clone(),
                    move |ui: &mut Ui, _: &mut Tx| {
                        let (app, group) = (ui.app.clone(), group.clone());
                        ui.act(
                            async move {
                                app.query(move |library| library.hide_group(manga, &group, !hidden))
                                    .await
                            },
                            |_, (), _| {},
                        );
                    },
                )
                .checked(hidden)
            });
            items.push(
                Item::sub("chapters-hide", t("chapter-hide-groups"), list.collect())
                    .glyph(&icons::EYE),
            );
        }
        if self.seed.as_ref().is_some_and(|m| !m.source.is_local()) {
            items.push(
                Item::sub(
                    "chapters-download",
                    t("chapter-download"),
                    self.download_items(),
                )
                .glyph(&icons::DOWNLOAD),
            );
        }
        items
    }
    /// Scroll to the chapter one would go on with.
    fn show_current(&mut self, tx: &mut Tx) {
        let Some(id) = self.page.as_ref().and_then(|p| p.resume).map(|r| r.chapter) else {
            return;
        };
        if !self.listing.order.contains(&id) {
            self.look = super::Look {
                oldest_first: self.look.oldest_first,
                hidden: std::mem::take(&mut self.look.hidden),
                ..super::Look::default()
            };
            self.search = TextEdit::new("");
            self.arrange();
        }
        tx.scroll_center(format!("line-{id}"));
        tx.focus_when_shown(chapter_key(id), true);
    }

    fn line(&self, chapter: &Chapter, width: f32) -> El {
        let c = p();
        let id = chapter.id;
        let key = chapter_key(id);
        let next = self
            .page
            .as_ref()
            .and_then(|p| p.resume)
            .is_some_and(|r| r.chapter == id);
        let active = self.selection.is_active();
        let chosen = self.selection.has(id);
        let local = self.seed.as_ref().is_some_and(|m| m.source.is_local());
        let ink = if chapter.finished { c.ink3 } else { c.ink };
        let slim = slim_line(width);
        let title = name_of(chapter);
        let mut detail: Vec<String> = Vec::new();
        detail.extend(chapter.uploaded.or(chapter.fetched).map(date_short));
        detail.extend(chapter.scanlator.clone());
        detail.extend(
            chapter
                .pages
                .map(|n| t_args("pages-count", &[("count", &n.to_string())])),
        );
        let mut line = row()
            .key(key.clone())
            .role(if active { "checkbox" } else { "button" })
            .label(spoken(chapter, &title))
            .focusable(true)
            .cursor(Cursor::Pointer)
            .w_full()
            .h(row_height())
            .pr(4.)
            .gap(if slim { 8. } else { 14. })
            .center_y()
            .border_sides([0., 0., 1., 0.], c.line)
            .hover(c.hover)
            .hover_group();
        if active {
            line = line.checked(chosen);
        }
        if chosen {
            line = line.fill(c.accent_soft);
        }
        if next && !active {
            line = line.child(
                el().absolute(0., (row_height() - 24.) / 2.)
                    .size(3., 24.)
                    .fill(c.accent)
                    .a11y_hidden(),
            );
        }
        let digits = figure(chapter.number);
        let side = number_width();
        line = line.child(
            row()
                .w(side)
                .h_full()
                .justify_end()
                .center_y()
                .child(
                    label(
                        digits.clone(),
                        figures(18., 600.),
                        if next {
                            c.accent_ink
                        } else if chapter.finished {
                            c.ink3
                        } else {
                            c.ink2
                        },
                    )
                    .max_w(side - 4.)
                    .truncate()
                    .help_when_truncated(digits),
                )
                .group_opacity(
                    if active { 0. } else { 1. },
                    if frame().hover { 0. } else { 1. },
                ),
        );
        if active && frame().mobile {
            line = line.child(
                tick_mark(chosen.then_some(true))
                    .absolute(side - 16., (row_height() - 16.) / 2.)
                    .inert(),
            );
        } else if active || frame().hover {
            let check = tick(format!("{key}-tick"), t("select"), chosen, move |ui, _| {
                screen(ui, |s, _| s.selection.toggle(id))
            })
            .absolute(side - 20., (row_height() - 20.) / 2.)
            .focusable(false)
            .group_opacity(if active { 1. } else { 0. }, 1.);
            line = line.child(if active { check.a11y_hidden() } else { check });
        }
        let mut words = col().grow(1.).shrink().min_w(0.).gap(3.).child(
            label(
                title.clone(),
                body(14., if chapter.finished { 480. } else { 600. }),
                ink,
            )
            .truncate()
            .help_when_truncated(title),
        );
        if !detail.is_empty() {
            let detail = detail.join("  ·  ");
            words = words.child(
                label(detail.clone(), body(12., 450.), c.ink3)
                    .truncate()
                    .help_when_truncated(detail),
            );
        }
        line = line.child(words);
        if chapter.progress > 0 && !chapter.finished {
            let said = match chapter.pages {
                Some(pages) => t_args(
                    "chapter-page-of",
                    &[
                        ("page", &chapter.progress.to_string()),
                        ("pages", &pages.to_string()),
                    ],
                ),
                None => format!("{} {}", t("page"), chapter.progress),
            };
            let mut block = col().gap(5.).items_end().child(
                label(said.clone(), figures(13., 560.), c.accent_ink)
                    .max_w(width * 0.27)
                    .truncate()
                    .help_when_truncated(said),
            );
            if let Some(pages) = chapter.pages.filter(|_| !slim) {
                block = block.child(
                    el().w(96.)
                        .child(meter(chapter.progress as f32 / pages.max(1) as f32)),
                );
            }
            line = line.child(block);
        }
        if chapter.bookmark {
            line = line.child(
                icon(&icons::BOOKMARK_ON, 16.)
                    .color(c.accent_ink)
                    .role("img")
                    .label(t("mark-bookmark")),
            );
        }
        line = line.children(self.saved(chapter, local));
        if frame().hover && !slim && !active {
            let (finished, bookmark, offline) =
                (chapter.finished, chapter.bookmark, chapter.offline);
            let mut actions = vec![
                tool(
                    format!("{key}-bookmark"),
                    if bookmark {
                        &icons::BOOKMARK_ON
                    } else {
                        &icons::BOOKMARK
                    },
                    t(if bookmark {
                        "chapter-unbookmark"
                    } else {
                        "chapter-bookmark"
                    }),
                    move |ui, _| {
                        act::mark(
                            ui,
                            vec![id],
                            if bookmark {
                                Mark::Unbookmark
                            } else {
                                Mark::Bookmark
                            },
                        )
                    },
                ),
                tool(
                    format!("{key}-read"),
                    &icons::CHECK,
                    t(if finished {
                        "chapter-mark-unread"
                    } else {
                        "chapter-mark-read"
                    }),
                    move |ui, _| {
                        act::mark(
                            ui,
                            vec![id],
                            if finished { Mark::Unread } else { Mark::Read },
                        );
                    },
                ),
            ];
            if !local {
                actions.push(if offline {
                    tool(
                        format!("{key}-delete"),
                        &icons::TRASH,
                        t("chapter-download-delete"),
                        move |ui, _| ask_delete(ui, vec![id]),
                    )
                } else {
                    tool(
                        format!("{key}-save"),
                        &icons::DOWNLOAD,
                        t("chapter-download"),
                        move |ui, _| {
                            act::download(ui, vec![Pick::Chapters(vec![id])]);
                        },
                    )
                });
            }
            line = line.child(reveal(
                key.clone(),
                actions.into_iter().map(|a| a.focusable(false)),
            ));
        } else if !active {
            let more = format!("{key}-more");
            line = line.child(tool(
                more.clone(),
                &icons::MORE,
                t("more"),
                move |ui, tx| {
                    screen(ui, |s, ui| under(tx, &more, s.chapter_menu(ui, id)));
                },
            ));
        }
        line.on_press(move |ui: &mut Ui, tx: &mut Tx| {
            let mods = tx.mods();
            screen(ui, |s, ui| {
                if mods.shift {
                    let order = &s.listing.order;
                    if let Some(at) = order.iter().position(|c| *c == id) {
                        s.selection.extend(order, at, mods.cmd);
                    }
                } else if mods.cmd || s.selection.is_active() {
                    s.selection.toggle(id);
                } else {
                    read(ui, id, At::Resume);
                }
            });
        })
        .on_middle_press(move |ui: &mut Ui| {
            ui.open_tab(
                Route::Read(Reading {
                    chapter: id,
                    at: At::Resume,
                }),
                false,
            )
        })
        .on_secondary_press(move |ui: &mut Ui, at, _| {
            screen(ui, |s, ui| {
                let items = s.chapter_menu(ui, id);
                ui.overlays().context_menu(at.x, at.y, items);
            });
        })
    }

    /// Whether a chapter is here, coming, or in trouble.
    fn saved(&self, chapter: &Chapter, local: bool) -> Option<El> {
        let c = p();
        if chapter.offline {
            return (!local).then(|| {
                icon(&icons::DOWNLOAD, 15.)
                    .color(c.ink3)
                    .role("img")
                    .label(t("chapter-saved"))
                    .help(t("chapter-saved"))
            });
        }
        let job = self.jobs.get(&chapter.id)?;
        let glyph = |glyph: &'static Icon, color: Color| {
            let name = job.state.name();
            icon(glyph, 15.)
                .color(color)
                .role("img")
                .label(name.clone())
                .help(name)
        };
        Some(match job.state {
            DownloadState::Queued => glyph(&icons::CLOCK, c.ink3),
            DownloadState::Paused => glyph(&icons::PAUSE, c.ink3),
            DownloadState::Failed => glyph(&icons::WARNING, c.danger),
            DownloadState::Done => glyph(&icons::DOWNLOAD, c.ink3),
            DownloadState::Active => match job.pages {
                Some(pages) => col()
                    .w(64.)
                    .gap(5.)
                    .items_end()
                    .role("progressbar")
                    .label(job.state.name())
                    .range_value(f64::from(job.completed), 0., f64::from(pages))
                    .child(
                        label(
                            format!("{}/{pages}", job.completed),
                            figures(12.5, 560.),
                            c.ink2,
                        )
                        .nowrap(),
                    )
                    .child(meter(job.completed as f32 / pages.max(1) as f32)),
                None => spinner(15., c.ink2),
            },
        })
    }

    fn chapter_menu(&self, ui: &Ui, id: ChapterId) -> Vec<Item> {
        let picked: Vec<&Chapter> = if self.selection.has(id) {
            self.selected().collect()
        } else {
            self.chapter(id).into_iter().collect()
        };
        let ids: Vec<_> = picked.iter().map(|c| c.id).collect();
        let local = self.seed.as_ref().is_some_and(|m| m.source.is_local());
        let all = |of: fn(&Chapter) -> bool| picked.iter().all(|c| of(c));
        let act_on = |what: Mark| {
            let ids = ids.clone();
            move |ui: &mut Ui, _: &mut Tx| act::mark(ui, ids.clone(), what)
        };
        let mut items = Vec::new();
        if ids.len() == 1 {
            items.push(
                Item::new("chapter-open", t("open"), move |ui, _| {
                    read(ui, id, At::Resume)
                })
                .glyph(&icons::OPEN),
            );
            items.push(
                Item::new("chapter-start", t("chapter-from-start"), move |ui, _| {
                    read(ui, id, At::Page(0))
                })
                .glyph(&icons::PREV),
            );
            items.push(
                Item::new("chapter-tab", t("open-in-new-tab"), move |ui, _| {
                    ui.open_tab(
                        Route::Read(Reading {
                            chapter: id,
                            at: At::Resume,
                        }),
                        false,
                    );
                })
                .in_tab(),
            );
            items.push(Item::rule());
        }
        if !all(|c| c.finished) {
            items.push(
                Item::new("chapter-read", t("chapter-mark-read"), act_on(Mark::Read))
                    .glyph(&icons::CHECK),
            );
        }
        if !all(|c| !c.finished && c.progress == 0) {
            items.push(
                Item::new(
                    "chapter-unread",
                    t("chapter-mark-unread"),
                    act_on(Mark::Unread),
                )
                .glyph(&icons::RESTORE),
            );
        }
        if ids.len() == 1 {
            items.push(
                Item::new(
                    "chapter-earlier",
                    t("chapter-mark-earlier"),
                    act_on(Mark::Previous),
                )
                .glyph(&icons::CHECK_ALL),
            );
        }
        let marked = all(|c| c.bookmark);
        items.push(
            Item::new(
                "chapter-bookmark",
                t(if marked {
                    "chapter-unbookmark"
                } else {
                    "chapter-bookmark"
                }),
                act_on(if marked {
                    Mark::Unbookmark
                } else {
                    Mark::Bookmark
                }),
            )
            .glyph(&icons::BOOKMARK),
        );
        if !local {
            items.push(Item::rule());
            let (waiting, missing): (Vec<_>, Vec<_>) = picked
                .iter()
                .filter(|c| !c.offline)
                .map(|c| c.id)
                .partition(|id| self.jobs.contains_key(id));
            let here: Vec<ChapterId> = picked.iter().filter(|c| c.offline).map(|c| c.id).collect();
            if !waiting.is_empty() {
                items.push(
                    Item::new("chapter-cancel", t("downloads-cancel"), move |ui, _| {
                        let (app, ids) = (ui.app.clone(), waiting.clone());
                        ui.act(
                            async move {
                                app.downloads()
                                    .control(Target::Chapters(ids), Control::Cancel)
                                    .await
                            },
                            |_, _, _| {},
                        );
                    })
                    .glyph(&icons::CLOSE),
                );
            }
            if !missing.is_empty() {
                items.push(
                    Item::new("chapter-save", t("chapter-download"), move |ui, _| {
                        act::download(ui, vec![Pick::Chapters(missing.clone())]);
                    })
                    .glyph(&icons::DOWNLOAD),
                );
            }
            if !here.is_empty() {
                items.push(
                    Item::new(
                        "chapter-delete",
                        t("chapter-download-delete"),
                        move |ui, _| ask_delete(ui, here.clone()),
                    )
                    .glyph(&icons::TRASH)
                    .danger(),
                );
            }
        }
        let ready: Vec<ChapterId> = picked.iter().filter(|c| c.offline).map(|c| c.id).collect();
        if ui.app.can_enhance() && !ready.is_empty() {
            items.push(
                Item::new(
                    "chapter-prepare",
                    t("upscaling-prepare-here"),
                    move |ui, _| {
                        crate::screens::downloads::space::prepare(ui, ready.clone());
                    },
                )
                .glyph(&icons::SPARK),
            );
        }
        items.push(Item::rule());
        items.push(
            Item::new("chapter-select", t("select"), move |ui, _| {
                screen(ui, |s, _| s.selection.toggle(id))
            })
            .glyph(&icons::SELECT),
        );
        items
    }

    pub(super) fn list_keys(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let order = &self.listing.order;
        if order.is_empty() || e.mods.alt {
            return false;
        }
        let here = tx
            .focused()
            .and_then(|k| {
                k.rsplit('/')
                    .next()?
                    .strip_prefix("chapter-")?
                    .parse::<i64>()
                    .ok()
            })
            .and_then(|id| order.iter().position(|c| c.0 == id));
        let last = order.len() - 1;
        let to = match (&e.key, here) {
            (Key::Down, Some(i)) => (i + 1).min(last),
            (Key::Up, Some(0)) if !e.mods.shift => {
                tx.focus_when_shown("chapter-search", true);
                return true;
            }
            (Key::Up, Some(i)) => i.saturating_sub(1),
            (Key::Home, Some(_)) => 0,
            (Key::End, Some(_)) => last,
            (Key::PageDown, Some(i)) => (i + 10).min(last),
            (Key::PageUp, Some(i)) => i.saturating_sub(10),
            (Key::Text(s), Some(i)) if s == " " => {
                self.selection.toggle(order[i]);
                return true;
            }
            (Key::Delete, _) => {
                let saved = if self.selection.is_empty() {
                    here.map(|i| order[i])
                        .filter(|id| self.chapter(*id).is_some_and(|c| c.offline))
                        .into_iter()
                        .collect()
                } else {
                    self.chosen_saved()
                };
                if !saved.is_empty() && self.seed.as_ref().is_some_and(|m| !m.source.is_local()) {
                    ask_delete(ui, saved);
                }
                return true;
            }
            // From anywhere else, down goes to the chapter one is at.
            (Key::Down, None) if tx.focused().is_none() => {
                let current = self.page.as_ref().and_then(|p| p.resume).map(|r| r.chapter);
                current
                    .and_then(|id| order.iter().position(|c| *c == id))
                    .unwrap_or(0)
            }
            _ => return false,
        };
        if e.mods.shift {
            if self.selection.is_empty()
                && let Some(i) = here
            {
                self.selection.toggle(order[i]);
            }
            self.selection.extend(order, to, e.mods.cmd);
        }
        focus(tx, order[to]);
        true
    }

    pub(super) fn bulk(&self) -> El {
        let c = p();
        let n = self.selection.len();
        let local = self.seed.as_ref().is_some_and(|m| m.source.is_local());
        if frame().mobile {
            return selection_bar(
                n,
                |ui| screen(ui, |s, _| s.selection.clear()),
                |ui| screen(ui, |s, _| s.selection.all(s.listing.order.iter().copied())),
                |ui, _| {
                    screen(ui, |s, ui| {
                        if let Some(&first) =
                            s.listing.order.iter().find(|id| s.selection.has(**id))
                        {
                            let items = s.chapter_menu(ui, first);
                            ui.overlays().context_menu(0., 0., items);
                        }
                    });
                },
            );
        }
        let slim = room() < (if local { 760. } else { 1000. }) * frame().text.max(1.);
        let entry = |key: &'static str,
                     glyph: &'static Icon,
                     name: Cow<'static, str>,
                     run: fn(&mut Ui, &Self)| {
            let press = move |ui: &mut Ui, _: &mut Tx| {
                screen(ui, |s, ui| run(ui, s));
            };
            let face = if slim {
                tool(key, glyph, name, press)
            } else {
                button(key, name).quiet().glyph(glyph).on(press)
            };
            if n == 0 {
                face.disabled(true).opacity(0.4)
            } else {
                face
            }
        };
        let mut bar = row()
            .gap(2.)
            .center_y()
            .child(entry(
                "chosen-read",
                &icons::CHECK,
                t("chapter-mark-read"),
                |ui, s| act::mark(ui, s.chosen(), Mark::Read),
            ))
            .child(entry(
                "chosen-unread",
                &icons::RESTORE,
                t("chapter-mark-unread"),
                |ui, s| act::mark(ui, s.chosen(), Mark::Unread),
            ))
            .child(entry(
                "chosen-bookmark",
                &icons::BOOKMARK,
                t("chapter-bookmark"),
                |ui, s| act::mark(ui, s.chosen(), Mark::Bookmark),
            ));
        if !local {
            bar = bar
                .child(entry(
                    "chosen-save",
                    &icons::DOWNLOAD,
                    t("chapter-download"),
                    |ui, s| act::download(ui, vec![Pick::Chapters(s.chosen())]),
                ))
                .child(entry(
                    "chosen-delete",
                    &icons::TRASH,
                    t("chapter-download-delete"),
                    |ui, s| ask_delete(ui, s.chosen_saved()),
                ));
        }
        row()
            .key("bulk-place")
            .pin(Some(0.), None, Some(0.), Some(20.))
            .justify_center()
            .transition(rise())
            .child(
                row()
                    .key("bulk")
                    .role("toolbar")
                    .label(t_args("selected-count", &[("count", &n.to_string())]))
                    .max_w(room() - 24.)
                    .h(bulk_height())
                    .px(8.)
                    .gap(4.)
                    .center_y()
                    .radius(6.)
                    .fill(c.surface)
                    .border(1., c.line_strong)
                    .shadow(2., 6., c.shadow)
                    .shadow(16., 40., c.shadow)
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
                    )
                    .child(
                        row()
                            .shrink()
                            .min_w(0.)
                            .scroll_x()
                            .scroll_x_wheel(true)
                            .child(bar),
                    ),
            )
    }
}

fn spoken(chapter: &Chapter, title: &str) -> String {
    let mut words = vec![title.to_owned()];
    words.push(
        t(if chapter.finished {
            "chapter-read"
        } else {
            "chapter-unread"
        })
        .into_owned(),
    );
    if let Some(at) = chapter.uploaded {
        words.push(relative(at));
    }
    words.join(", ")
}
fn slim_line(width: f32) -> bool {
    width < 760. * frame().text.max(1.)
}
fn number_width() -> f32 {
    60. * frame().text.max(1.)
}
fn gap(n: u32, width: f32) -> El {
    let c = p();
    row()
        .w_full()
        .h(gap_height())
        .pl(number_width() + if slim_line(width) { 8. } else { 14. })
        .center_y()
        .border_sides([0., 0., 1., 0.], c.line)
        .child(label(
            t_args("chapter-missing", &[("count", &n.to_string())]),
            body(11.5, 480.),
            c.ink3,
        ))
}
impl TitleScreen {
    fn volume(&self, i: usize, of: Option<f64>, count: usize, unread: usize) -> El {
        let c = p();
        let title = match of {
            Some(v) => t_args("chapter-volume", &[("volume", &number(v))]),
            None => t("chapter-no-volume").into_owned(),
        };
        let mut head = row()
            .key(format!("row-{i}"))
            .w_full()
            .h(volume_height())
            .gap(10.)
            .center_y()
            .fill(c.bg)
            .border_sides([0., 0., 1., 0.], c.line_strong)
            .hover_group()
            .child(
                label(title, display(16., 620.), c.ink)
                    .role("heading")
                    .level(3)
                    .nowrap(),
            )
            .child(label(number(count as f64), figures(13., 500.), c.ink3))
            .child(el().grow(1.));
        let ids = move |ui: &Ui| -> Vec<ChapterId> {
            let Some(s) = ui.screen::<TitleScreen>() else {
                return Vec::new();
            };
            s.listing.volume_ids(s.chapters(), of, s.look.oldest_first)
        };
        let mut actions = Vec::new();
        if unread > 0 {
            actions.push(tool(
                format!("volume-read-{i}"),
                &icons::CHECK_ALL,
                t("chapter-mark-volume"),
                move |ui, _| {
                    let list = ids(ui);
                    act::mark(ui, list, Mark::Read);
                },
            ));
        }
        if of.is_some() && self.seed.as_ref().is_some_and(|m| !m.source.is_local()) {
            actions.push(tool(
                format!("volume-save-{i}"),
                &icons::DOWNLOAD,
                t("chapter-download-volume"),
                move |ui, _| {
                    let chapters = ids(ui);
                    act::download(ui, vec![Pick::Chapters(chapters)]);
                },
            ));
        }
        head = head.child(reveal(format!("row-{i}"), actions));
        head
    }
}

/// Deleting files cannot be undone by us: ask.
pub fn ask_delete(ui: &mut Ui, chapters: Vec<ChapterId>) {
    if chapters.is_empty() {
        return;
    }
    let title = t_args(
        "dialog-delete-chapters",
        &[("count", &chapters.len().to_string())],
    );
    ui.confirm(
        Question::new(
            title,
            t("dialog-delete-chapters-body"),
            t("delete"),
            move |ui, _| act::delete_files(ui, chapters),
        )
        .danger(),
    );
}

/// From which chapter to which one.
pub struct Range {
    id: MangaId,
    from: TextEdit,
    to: TextEdit,
}
impl Range {
    pub fn open(ui: &mut Ui, tx: &mut Tx) {
        let Some(s) = ui.screen::<TitleScreen>() else {
            return;
        };
        let numbers = || s.chapters().iter().filter_map(|c| c.number);
        let range = Self {
            id: s.id,
            from: Self::endpoint(numbers().reduce(f64::min)),
            to: Self::endpoint(numbers().reduce(f64::max)),
        };
        ui.overlays().show(range);
        tx.focus_when_shown("range-from", true);
    }
    /// Editable values need all their digits and no grouping separators: `1,000`
    /// would be read back as one by a field accepting either decimal mark.
    fn endpoint(n: Option<f64>) -> TextEdit {
        let mut text = n.map(|v| v.to_string()).unwrap_or_default();
        if text.contains('.') && t("format-decimal") == "," {
            text = text.replace('.', ",");
        }
        TextEdit::new(text)
    }
    fn ends(&self) -> Option<(f64, f64)> {
        let read = |e: &TextEdit| {
            e.text
                .trim()
                .replace(',', ".")
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
        };
        let (a, b) = (read(&self.from)?, read(&self.to)?);
        Some((a.min(b), a.max(b)))
    }
}
impl Dialog for Range {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let one = |key: &'static str,
                   name: &'static str,
                   edit: &TextEdit,
                   pick: fn(&mut Self) -> &mut TextEdit| {
            col()
                .grow(1.)
                .shrink()
                .gap(6.)
                .child(label(t(name), body(12.5, 560.), c.ink2))
                .child(row().w_full().child(field(
                    Field {
                        key,
                        glyph: None,
                        hint: t(name),
                        edit,
                    },
                    move |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(pick),
                    |_, _| {},
                    |ui, _| go(ui),
                )))
        };
        fn go(ui: &mut Ui) {
            let Some((id, Some((from, to)))) = ui
                .overlays()
                .dialog_mut::<Range>()
                .map(|d| (d.id, d.ends()))
            else {
                return;
            };
            ui.overlays().close_dialog();
            act::download(
                ui,
                vec![Pick::Range {
                    manga: id,
                    from,
                    to,
                }],
            );
        }
        let ready = self.ends().is_some();
        dialog(
            "download-range",
            t("chapter-download-range"),
            400.,
            row()
                .w_full()
                .gap(12.)
                .child(one("range-from", "range-from", &self.from, |d| &mut d.from))
                .child(one("range-to", "range-to", &self.to, |d| &mut d.to)),
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                button("confirm", t("chapter-download"))
                    .primary()
                    .disabled(!ready)
                    .on(|ui, _| go(ui)),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_the_download_range_preserves_the_actual_endpoints() {
        let mut range = Range {
            id: MangaId(1),
            from: Range::endpoint(Some(1000.)),
            to: Range::endpoint(Some(1234.567)),
        };
        assert_eq!(range.ends(), Some((1000., 1234.567)));
        range.to = TextEdit::new("2,5");
        assert_eq!(range.ends(), Some((2.5, 1000.)));
    }
}
