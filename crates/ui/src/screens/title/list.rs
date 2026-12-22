//! The chapters of a title: the controls above them, the lines, and what can be done to
//! one or to many.
use super::{
    SCROLL, TOOLS, TitleScreen,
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

const GAP: f32 = 30.;
const VOLUME: f32 = 40.;

pub fn row_height() -> f32 {
    (dense(64., 56., 42.) * frame().text).round()
}
fn chapter_key(id: ChapterId) -> String {
    format!("chapter-{id}")
}

impl TitleScreen {
    pub(super) fn tabs(&self) -> El {
        row().w_full().h(TOOLS).center_y().child(segmented(
            "title-tabs",
            &[t("chapters"), t("details")],
            Some(usize::from(self.details)),
            110.,
            |ui, i| screen(ui, |s, _| s.details = i == 1),
        ))
    }

    pub(super) fn list(&self, ui: &Ui, width: f32) -> El {
        let c = p();
        if self.page.is_none() {
            return col().w_full().pt(TOOLS).child(skeleton());
        }
        let narrow = room() < 1000.;
        let mut block = col().w_full();
        if narrow {
            block = block.child(self.tabs());
        }
        block = block.child(self.controls(ui, width));
        if self.rows.is_empty() {
            let bare = self.chapters().is_empty();
            let mut actions = Vec::new();
            if !bare {
                actions.push(button("chapters-clear", t("filter-clear")).on(|ui, _| {
                    rearrange(ui, |s| {
                        s.search = TextEdit::new("");
                        s.look.show = Show::All;
                        s.look.group = None;
                    });
                }));
            }
            let title = t(if bare {
                "empty-chapters"
            } else {
                "empty-chapters-filter"
            });
            return block.child(
                col()
                    .w_full()
                    .pt(56.)
                    .pb(80.)
                    .gap(16.)
                    .items_start()
                    .child(label(title, display(22., 620.), c.ink2))
                    .children(actions),
            );
        }
        let rows = self.rows.clone();
        let (keys, heights) = (rows.clone(), rows.clone());
        let heads: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r, Row::Volume { .. }))
            .map(|(i, _)| i)
            .collect();
        let line = row_height();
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
                            }) => volume(s.id, i, *number, *count, *unread),
                            Some(Row::Gap(n)) => gap(*n),
                            Some(Row::Chapter(n)) => {
                                // The list gives its own name to whatever it holds.
                                s.chapters()
                                    .get(*n)
                                    .map_or_else(el, |c| el().w_full().child(s.line(c)))
                            }
                            None => el(),
                        }
                    },
                )
                .virtual_rows_version(self.version)
                .virtual_row_heights(move |_: &Ui, i| match heights.get(i) {
                    Some(Row::Volume { .. }) => VOLUME,
                    Some(Row::Gap(_)) => GAP,
                    _ => line,
                })
                .virtual_row_heights_version((self.version, line.to_bits()))
                .virtual_sticky_headers(heads),
        )
    }

    /// Search, filters and order. They stay in view above the chapters.
    fn controls(&self, ui: &Ui, width: f32) -> El {
        let c = p();
        let narrow = width < 780.;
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
            .h(TOOLS)
            .gap(8.)
            .center_y()
            .sticky_top(0.)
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
        bar = bar.child(if narrow {
            select(
                ui,
                "chapter-show",
                t("filter"),
                names.to_vec(),
                current,
                128.,
                show,
            )
        } else {
            segmented("chapter-show", &names, current, 88., show)
        });
        // Without room for it here the choice of the group is in the menu.
        if self.groups.len() > 1 && width >= 860. {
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
                    number(self.listed().len() as f64),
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
        let all: Vec<ChapterId> = self
            .chapters()
            .iter()
            .filter(|c| !self.look.hides(c))
            .map(|c| c.id)
            .collect();
        let unread = all.clone();
        let mut items = vec![
            Item::new("chapters-select", t("select"), |ui, _| {
                screen(ui, |s, _| s.selection.mode = true)
            })
            .glyph(&icons::SELECT),
            Item::new("chapters-find", t("chapter-go-current"), |ui, tx| {
                screen(ui, |s, _| s.show_current(tx))
            })
            .glyph(&icons::PLAY),
            Item::rule(),
            Item::new("chapters-read", t("chapter-mark-all"), move |ui, _| {
                act::mark(ui, all.clone(), Mark::Read)
            })
            .glyph(&icons::CHECK_ALL),
            Item::new(
                "chapters-unread",
                t("chapter-mark-all-unread"),
                move |ui, _| act::mark(ui, unread.clone(), Mark::Unread),
            )
            .glyph(&icons::RESTORE),
        ];
        if self.groups.len() > 1 {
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
            list.extend(self.groups.iter().take(16).enumerate().map(|(i, name)| {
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
        if self.place_of(id).is_none() {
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

    fn line(&self, chapter: &Chapter) -> El {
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
        let slim = room() < 760.;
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
            .role("button")
            .label(spoken(chapter, &title))
            .focusable(true)
            .cursor(Cursor::Pointer)
            .w_full()
            .h(row_height())
            .pr(4.)
            .gap(14.)
            .center_y()
            .border_sides([0., 0., 1., 0.], c.line)
            .hover(c.hover)
            .hover_group();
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
        let side = if slim { 44. } else { 60. };
        line = line.child(
            row()
                .w(side * frame().text.max(1.))
                .h_full()
                .justify_end()
                .center_y()
                .child(
                    label(
                        digits,
                        figures(18., 600.),
                        if next {
                            c.accent_ink
                        } else if chapter.finished {
                            c.ink3
                        } else {
                            c.ink2
                        },
                    )
                    .nowrap(),
                )
                .group_opacity(
                    if active { 0. } else { 1. },
                    if frame().hover { 0. } else { 1. },
                ),
        );
        if active || frame().hover {
            line = line.child(
                tick(format!("{key}-tick"), t("select"), chosen, move |ui, _| {
                    screen(ui, |s, _| s.selection.toggle(id))
                })
                .absolute(side * frame().text.max(1.) - 20., (row_height() - 20.) / 2.)
                .focusable(false)
                .group_opacity(if active { 1. } else { 0. }, 1.),
            );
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
            words = words.child(label(detail.join("  ·  "), body(12., 450.), c.ink3).truncate());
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
            let mut block = col()
                .gap(5.)
                .items_end()
                .child(label(said, figures(13., 560.), c.accent_ink).nowrap());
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
        }
        line.on_press(move |ui: &mut Ui, tx: &mut Tx| {
            let mods = tx.mods();
            screen(ui, |s, ui| {
                if mods.shift {
                    let order = s.listed();
                    if let Some(at) = order.iter().position(|c| *c == id) {
                        s.selection.extend(&order, at, mods.cmd);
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
        let ids = if self.selection.has(id) {
            self.chosen()
        } else {
            vec![id]
        };
        let picked: Vec<&Chapter> = ids.iter().filter_map(|id| self.chapter(*id)).collect();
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
                .glyph(&icons::TAB_NEW),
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
            let missing: Vec<ChapterId> =
                picked.iter().filter(|c| !c.offline).map(|c| c.id).collect();
            let here: Vec<ChapterId> = picked.iter().filter(|c| c.offline).map(|c| c.id).collect();
            let waiting: Vec<ChapterId> = missing
                .iter()
                .copied()
                .filter(|id| self.jobs.contains_key(id))
                .collect();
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
            } else if !missing.is_empty() {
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
        let order = self.listed();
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
            (Key::Up, Some(0)) => {
                tx.scroll_to(SCROLL, 0., 0.);
                return true;
            }
            (Key::Up, Some(i)) => i - 1,
            (Key::Home, Some(_)) => 0,
            (Key::End, Some(_)) => last,
            (Key::PageDown, Some(i)) => (i + 10).min(last),
            (Key::PageUp, Some(i)) => i.saturating_sub(10),
            (Key::Text(s), Some(i)) if s == " " => {
                self.selection.toggle(order[i]);
                return true;
            }
            (Key::Delete, _) => {
                let ids = if self.selection.is_empty() {
                    here.map(|i| order[i]).into_iter().collect()
                } else {
                    self.chosen()
                };
                let saved: Vec<ChapterId> = ids
                    .into_iter()
                    .filter(|id| self.chapter(*id).is_some_and(|c| c.offline))
                    .collect();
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
            self.selection.extend(&order, to, false);
        }
        tx.scroll_into_view(format!("line-{}", order[to]));
        tx.focus_when_shown(chapter_key(order[to]), true);
        true
    }

    pub(super) fn bulk(&self) -> El {
        let c = p();
        let n = self.selection.len();
        let slim = room() < 760.;
        let local = self.seed.as_ref().is_some_and(|m| m.source.is_local());
        let entry = |key: &'static str,
                     glyph: &'static Icon,
                     name: Cow<'static, str>,
                     run: fn(&mut Ui, Vec<ChapterId>)| {
            let press = move |ui: &mut Ui, _: &mut Tx| {
                let ids = ui.screen::<Self>().map(Self::chosen).unwrap_or_default();
                run(ui, ids);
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
                |ui, ids| act::mark(ui, ids, Mark::Read),
            ))
            .child(entry(
                "chosen-unread",
                &icons::RESTORE,
                t("chapter-mark-unread"),
                |ui, ids| act::mark(ui, ids, Mark::Unread),
            ))
            .child(entry(
                "chosen-bookmark",
                &icons::BOOKMARK,
                t("chapter-bookmark"),
                |ui, ids| act::mark(ui, ids, Mark::Bookmark),
            ));
        if !local {
            bar = bar
                .child(entry(
                    "chosen-save",
                    &icons::DOWNLOAD,
                    t("chapter-download"),
                    |ui, ids| act::download(ui, vec![Pick::Chapters(ids)]),
                ))
                .child(entry(
                    "chosen-delete",
                    &icons::TRASH,
                    t("chapter-download-delete"),
                    |ui, ids| {
                        let saved = ui.screen::<Self>().map(|s| {
                            ids.iter()
                                .copied()
                                .filter(|id| s.chapter(*id).is_some_and(|c| c.offline))
                                .collect::<Vec<_>>()
                        });
                        ask_delete(ui, saved.unwrap_or_default());
                    },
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
                    .h(48.)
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
                        .pr(10.),
                    )
                    .child(bar),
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
fn gap(n: u32) -> El {
    let c = p();
    row()
        .w_full()
        .h(GAP)
        .pl(74.)
        .center_y()
        .border_sides([0., 0., 1., 0.], c.line)
        .child(label(
            t_args("chapter-missing", &[("count", &n.to_string())]),
            body(11.5, 480.),
            c.ink3,
        ))
}
fn volume(id: MangaId, i: usize, of: Option<f64>, count: usize, unread: usize) -> El {
    let c = p();
    let title = match of {
        Some(v) => t_args("chapter-volume", &[("volume", &number(v))]),
        None => t("chapter-no-volume").into_owned(),
    };
    let mut head = row()
        .key(format!("row-{i}"))
        .sticky_top(TOOLS)
        .w_full()
        .h(VOLUME)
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
        s.chapters()
            .iter()
            .filter(|c| c.volume == of)
            .map(|c| c.id)
            .collect()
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
    if let Some(volume) = of {
        actions.push(tool(
            format!("volume-save-{i}"),
            &icons::DOWNLOAD,
            t("chapter-download-volume"),
            move |ui, _| {
                act::download(ui, vec![Pick::Volume { manga: id, volume }]);
            },
        ));
    }
    head = head.child(reveal(format!("row-{i}"), actions));
    head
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
        let text = |n: Option<f64>| TextEdit::new(figure(n));
        let range = Self {
            id: s.id,
            from: text(numbers().reduce(f64::min)),
            to: text(numbers().reduce(f64::max)),
        };
        ui.overlays().show(range);
        tx.focus_when_shown("range-from", true);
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
