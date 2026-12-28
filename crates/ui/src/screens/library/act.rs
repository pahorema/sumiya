//! What can be done to titles, from any shelf: menus, bulk changes and their undo.
use super::assign::{Assign, Kind};
use crate::{
    Reading, Route, Ui,
    kit::*,
    overlay::{Dialog, Item, dialog},
    state::At,
};
use sumiya_core::{
    ChapterId, Ctl, MangaId, MangaSummary, NoticeLevel, Priority, ReadingState, SortKey,
};
use sumiya_downloads::{Pick, Place as QueuePlace};
use sumiya_i18n::{Named, bytes, message, number, t, t_args};
use sumiya_library::{Mark, UpdateScope};
use sumiya_services::{Change, Undo, lists::Selected};

fn count(n: usize) -> String {
    n.to_string()
}
/// Say what was done, with the way back.
pub fn done(ui: &mut Ui, text: impl Into<String>, undo: Undo) {
    ui.overlays()
        .toast_with(NoticeLevel::Success, text, t("undo"), move |ui, _| {
            let (app, undo) = (ui.app.clone(), undo.clone());
            ui.act(async move { app.undo(undo).await }, |_, (), _| {});
        });
}

/// How a change is told, for one title or for many.
fn told(what: &Change, n: usize) -> String {
    let set = |value: String| {
        t_args(
            "notice-titles-set",
            &[("count", &count(n)), ("value", &value)],
        )
    };
    let plain = |key: &str| t_args(key, &[("count", &count(n))]);
    match what {
        Change::State(state) => set(state.name().into_owned()),
        Change::Rating(Some(rating)) => set(t_args(
            "stars-count",
            &[("count", &number(f64::from(*rating) / 20.))],
        )),
        Change::Rating(None) => set(t("rating-none").into_owned()),
        Change::Pinned(true) => plain("notice-titles-pinned"),
        Change::Pinned(false) => plain("notice-titles-unpinned"),
        Change::Kept(true) => plain("notice-titles-added"),
        Change::Kept(false) => plain("notice-titles-removed"),
        Change::Category(..) | Change::Tag(..) | Change::Collection(..) => {
            plain("notice-titles-changed")
        }
        Change::Read(true) => plain("notice-titles-read"),
        Change::Read(false) => plain("notice-titles-unread"),
    }
}
/// Change some titles now and offer to take it back.
pub fn change(ui: &mut Ui, ids: Vec<MangaId>, what: Change) {
    if ids.is_empty() {
        return;
    }
    let text = told(&what, ids.len());
    let app = ui.app.clone();
    ui.act(
        async move { app.change_titles(ids, what).await },
        move |ui, undo, _| done(ui, text, undo),
    );
}
/// The same without a word, where the change is in plain sight.
pub fn change_quietly(ui: &mut Ui, ids: Vec<MangaId>, what: Change) {
    let app = ui.app.clone();
    ui.act(
        async move { app.change_titles(ids, what).await },
        |_, _, _| {},
    );
}
pub fn mark(ui: &mut Ui, chapters: Vec<ChapterId>, what: Mark) {
    if chapters.is_empty() {
        return;
    }
    let app = ui.app.clone();
    ui.act(
        async move { app.mark_chapters(chapters, what).await },
        move |ui, (changed, undo), _| {
            let key = match what {
                _ if changed == 0 => return,
                Mark::Read | Mark::Previous => "notice-marked-read",
                Mark::Unread => "notice-marked-unread",
                // The glyph on the line says it.
                Mark::Bookmark | Mark::Unbookmark => return,
            };
            done(ui, t_args(key, &[("count", &changed.to_string())]), undo);
        },
    );
}

/// Go on reading a title, or start it.
pub fn resume(ui: &mut Ui, id: MangaId) {
    let app = ui.app.clone();
    ui.act(
        async move {
            app.query(move |library| {
                // Everything read: from the beginning again.
                let first = |list: Vec<sumiya_core::Chapter>| list.last().map(|c| c.id);
                Ok(match library.resume(id)? {
                    Some(resume) => Some(resume.chapter),
                    None => first(library.chapters(id)?),
                })
            })
            .await
        },
        move |ui, chapter, _| match chapter {
            Some(chapter) => ui.go(Route::Read(Reading {
                chapter,
                at: At::Resume,
            })),
            None => ui.go(Route::Manga(id)),
        },
    );
}

/// Ask for chapters to be saved and say how many were added to the queue.
pub fn download(ui: &mut Ui, picks: Vec<Pick>) {
    let app = ui.app.clone();
    let upscale = ui.settings().upscaling.downloads;
    ui.act(
        async move {
            let mut added = 0;
            for pick in picks {
                added += app
                    .downloads()
                    .enqueue(pick, QueuePlace::Bottom, upscale)
                    .await?;
            }
            Ok(added)
        },
        |ui, added, _| {
            let text = t_args("downloads-queued", &[("count", &added.to_string())]);
            if added == 0 {
                ui.overlays().toast(NoticeLevel::Info, text);
            } else {
                ui.overlays().toast_with(
                    NoticeLevel::Success,
                    text,
                    t("nav-downloads"),
                    |ui, _| ui.go(Route::Downloads),
                );
            }
        },
    );
}
/// Look for new chapters of these titles, or of the whole library.
pub fn update(ui: &mut Ui, scope: UpdateScope) {
    let app = ui.app.clone();
    ui.act(
        async move {
            app.update_library(scope, &Ctl::new(Priority::Adjacent))
                .await
        },
        |ui, report, _| {
            if report.cancelled {
                return;
            }
            let found = report.found();
            let text = t_args("library-updated", &[("count", &found.to_string())]);
            if found > 0 {
                ui.overlays()
                    .toast_with(NoticeLevel::Success, text, t("nav-updates"), |ui, _| {
                        ui.go(Route::Updates)
                    });
            } else {
                ui.overlays().toast(NoticeLevel::Info, text);
            }
            let failed = report.failed.len() + report.skipped.len();
            if failed > 0 {
                ui.overlays().toast(
                    NoticeLevel::Warning,
                    t_args("library-update-failed", &[("count", &failed.to_string())]),
                );
            }
        },
    );
}

/// Take titles out of the library. When chapters of theirs are saved, ask about the
/// files first; otherwise the way back is enough.
pub fn remove(ui: &mut Ui, ids: Vec<MangaId>) {
    if ids.is_empty() {
        return;
    }
    let app = ui.app.clone();
    let list = ids.clone();
    ui.act(
        async move {
            app.query(move |library| {
                let titles = library.summaries_of(&list)?;
                let mut saved = Vec::new();
                for m in titles
                    .iter()
                    .filter(|m| m.counts.saved > 0 && !m.source.is_local())
                {
                    saved.extend(
                        library
                            .chapters(m.id)?
                            .into_iter()
                            .filter(|c| c.offline)
                            .map(|c| (c.id, c.bytes)),
                    );
                }
                let name = if titles.len() == 1 {
                    titles.into_iter().next().map(|m| m.title)
                } else {
                    None
                };
                Ok((name, saved))
            })
            .await
        },
        move |ui, (name, saved), _| {
            if saved.is_empty() {
                change(ui, ids, Change::Kept(false));
            } else {
                ui.overlays().show(Remove {
                    ids,
                    name,
                    saved,
                    files: false,
                });
            }
        },
    );
}
struct Remove {
    ids: Vec<MangaId>,
    name: Option<String>,
    saved: Vec<(ChapterId, u64)>,
    files: bool,
}
impl Dialog for Remove {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let title = match &self.name {
            Some(name) => t_args("dialog-remove-title", &[("title", name)]),
            None => t_args("dialog-remove-titles", &[("count", &count(self.ids.len()))]),
        };
        let size: u64 = self.saved.iter().map(|(_, b)| b).sum();
        let note = t_args(
            "dialog-remove-files-size",
            &[("count", &count(self.saved.len())), ("size", &bytes(size))],
        );
        dialog(
            "remove-titles",
            title,
            460.,
            option(
                t("dialog-remove-files"),
                note,
                switch(
                    "remove-files",
                    t("dialog-remove-files"),
                    self.files,
                    |ui, on| {
                        if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                            d.files = on;
                        }
                    },
                ),
            ),
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                button("confirm", t("remove"))
                    .tone(if self.files {
                        Tone::Danger
                    } else {
                        Tone::Primary
                    })
                    .on(|ui, _| {
                        let Some(d) = ui.overlays().dialog_mut::<Self>() else {
                            return;
                        };
                        let ids = std::mem::take(&mut d.ids);
                        let files: Vec<ChapterId> = if d.files {
                            d.saved.iter().map(|(id, _)| *id).collect()
                        } else {
                            Vec::new()
                        };
                        ui.overlays().close_dialog();
                        change(ui, ids, Change::Kept(false));
                        if !files.is_empty() {
                            delete_files(ui, files);
                        }
                    }),
            ],
        )
    }
}
/// Remove the files of saved chapters. This cannot be taken back: ask before.
pub fn delete_files(ui: &mut Ui, chapters: Vec<ChapterId>) {
    let app = ui.app.clone();
    ui.act(
        async move { app.downloads().delete_available(chapters).await },
        |ui, (freed, deleted, away), _| {
            if deleted > 0 {
                let text = t_args(
                    "notice-deleted-chapters",
                    &[("count", &deleted.to_string()), ("size", &bytes(freed))],
                );
                ui.overlays().toast(NoticeLevel::Success, text);
            }
            if !away.is_empty() {
                ui.confirm(
                    crate::overlay::Question::new(
                        t_args("dialog-forget-downloads", &[("count", &count(away.len()))]),
                        t("dialog-forget-downloads-body"),
                        t("dialog-forget-downloads-yes"),
                        move |ui, _| {
                            let app = ui.app.clone();
                            ui.act(
                                async move { app.downloads().forget_unavailable(away).await },
                                |ui, forgotten, _| {
                                    ui.overlays().toast(
                                        NoticeLevel::Info,
                                        t_args(
                                            "notice-forgot-downloads",
                                            &[("count", &forgotten.to_string())],
                                        ),
                                    )
                                },
                            );
                        },
                    )
                    .danger(),
                );
            }
        },
    );
}
fn show_folder(ui: &mut Ui, tx: &mut Tx, m: &MangaSummary) {
    if let Some(path) = &m.path
        && let Err(e) = tx.reveal_path(path)
    {
        tracing::warn!("showing {}: {e:?}", path.display());
        let text = message(
            "error-file-missing",
            &[("path", path.display().to_string())],
        );
        ui.overlays().toast(NoticeLevel::Error, text);
    }
}

/// Where a menu was opened: some shelves have something of their own to offer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum From {
    #[default]
    Anywhere,
    /// A collection filled by hand.
    Collection(sumiya_core::CollectionId),
    /// The page of the title itself.
    Page,
}
/// A menu over one title or over a selection. What it says depends on what the titles
/// are in, so it opens as soon as the library has answered.
pub fn menu(ui: &mut Ui, ids: Vec<MangaId>, (x, y): (f32, f32), from: From) {
    let app = ui.app.clone();
    let page = ui.page().key;
    ui.act(
        async move { app.selected(ids).await },
        move |ui, facts, _| {
            if ui.page().key != page || facts.titles.is_empty() {
                return;
            }
            let items = items(&facts, from);
            ui.overlays().context_menu(x, y, items);
        },
    );
}

/// Submenus longer than this become a window with a search field.
const SHORT: usize = 12;

pub fn states(ids: &[MangaId], now: Option<ReadingState>) -> Vec<Item> {
    ReadingState::CHOICES
        .iter()
        .map(|&state| {
            let ids = ids.to_vec();
            Item::new(
                format!("state-{}", state.code()),
                state.name(),
                move |ui, _| {
                    change(ui, ids.clone(), Change::State(state));
                },
            )
            .checked(now == Some(state))
        })
        .collect()
}
pub fn ratings(ids: &[MangaId], now: Option<Option<u8>>) -> Vec<Item> {
    [Some(100u8), Some(80), Some(60), Some(40), Some(20), None]
        .into_iter()
        .map(|rating| {
            let ids = ids.to_vec();
            let title = match rating {
                Some(r) => t_args("stars-count", &[("count", &number(f64::from(r) / 20.))]).into(),
                None => t("rating-none"),
            };
            Item::new(
                format!("rating-{}", rating.unwrap_or(0)),
                title,
                move |ui, _| {
                    change(ui, ids.clone(), Change::Rating(rating));
                },
            )
            .checked(now == Some(rating))
        })
        .collect()
}
pub fn downloads(ids: &[MangaId]) -> Vec<Item> {
    let item = |key: &'static str, title: String, pick: fn(MangaId) -> Pick| {
        let ids = ids.to_vec();
        Item::new(key, title, move |ui, _| {
            download(ui, ids.iter().map(|id| pick(*id)).collect())
        })
    };
    vec![
        item(
            "download-1",
            t_args("chapter-download-next", &[("count", "1")]),
            |manga| Pick::NextUnread { manga, count: 1 },
        ),
        item(
            "download-5",
            t_args("chapter-download-next", &[("count", "5")]),
            |manga| Pick::NextUnread { manga, count: 5 },
        ),
        item(
            "download-10",
            t_args("chapter-download-next", &[("count", "10")]),
            |manga| Pick::NextUnread { manga, count: 10 },
        ),
        item(
            "download-unread",
            t("chapter-download-unread").into_owned(),
            Pick::Unread,
        ),
        item(
            "download-all",
            t("chapter-download-missing").into_owned(),
            Pick::Missing,
        ),
    ]
}
fn groups(facts: &Selected, kind: Kind) -> Item {
    let ids: Vec<MangaId> = facts.titles.iter().map(|m| m.id).collect();
    let (key, title, glyph) = kind.names();
    let options = kind.options(facts);
    let open = {
        let ids = ids.clone();
        move |ui: &mut Ui, tx: &mut Tx| Assign::open(ui, tx, ids.clone(), kind)
    };
    if options.is_empty() || options.len() > SHORT {
        return Item::new(key, title, open).glyph(glyph);
    }
    let mut list: Vec<Item> = options
        .into_iter()
        .map(|o| {
            let (ids, what) = (ids.clone(), o.change(o.inside < ids.len()));
            Item::new(format!("{key}-{}", o.key), o.name, move |ui, _| {
                change(ui, ids.clone(), what.clone())
            })
            .checked(o.inside == facts.titles.len())
        })
        .collect();
    list.push(Item::rule());
    list.push(Item::new(format!("{key}-more"), t("assign-more"), open).glyph(&icons::PLUS));
    Item::sub(key, title, list).glyph(glyph)
}
fn same<T: PartialEq>(facts: &Selected, of: impl Fn(&MangaSummary) -> T) -> Option<T> {
    let first = of(facts.titles.first()?);
    facts.titles.iter().all(|m| of(m) == first).then_some(first)
}

fn items(facts: &Selected, from: From) -> Vec<Item> {
    let ids: Vec<MangaId> = facts.titles.iter().map(|m| m.id).collect();
    let one = if let [m] = facts.titles.as_slice() {
        Some(m.clone())
    } else {
        None
    };
    let all = |of: fn(&MangaSummary) -> bool| facts.titles.iter().all(of);
    let online = facts.titles.iter().any(|m| !m.source.is_local());
    let page_actions = frame().mobile && from == From::Page;
    let mut menu = Vec::new();
    let with = |run: fn(&mut Ui, Vec<MangaId>)| {
        let ids = ids.clone();
        move |ui: &mut Ui, _: &mut Tx| run(ui, ids.clone())
    };
    let set = |what: Change| {
        let ids = ids.clone();
        move |ui: &mut Ui, _: &mut Tx| change(ui, ids.clone(), what.clone())
    };
    if let Some(m) = &one {
        let id = m.id;
        if !page_actions && m.counts.total > 0 {
            let title = if m.counts.unread == 0 {
                "title-read-again"
            } else if m.counts.visited.is_some() {
                "title-resume"
            } else {
                "title-read"
            };
            menu.push(
                Item::new("title-resume", t(title), move |ui, _| resume(ui, id))
                    .glyph(&icons::PLAY),
            );
        }
        if from != From::Page {
            let page = m.clone();
            menu.push(
                Item::new("title-open", t("open"), move |ui, _| {
                    super::tiles::open(ui, &page)
                })
                .glyph(&icons::OPEN),
            );
            menu.push(
                Item::new("title-tab", t("open-in-new-tab"), move |ui, _| {
                    ui.open_tab(Route::Manga(id), false)
                })
                .in_tab(),
            );
        }
        menu.push(
            Item::new("title-window", t("open-in-new-window"), move |ui, tx| {
                crate::shell::open_window(ui, tx, Route::Manga(id));
            })
            .glyph(&icons::WINDOW)
            .when(crate::system::HAS_WINDOWS && !frame().mobile),
        );
        menu.push(Item::rule());
    }
    let pinned = all(|m| m.pinned);
    menu.push(
        Item::new(
            "title-pin",
            t(if pinned { "title-unpin" } else { "title-pin" }),
            set(Change::Pinned(!pinned)),
        )
        .glyph(&icons::PIN),
    );
    menu.push(
        Item::sub(
            "title-state",
            t("title-state"),
            states(&ids, same(facts, |m| m.state)),
        )
        .glyph(&icons::EYE),
    );
    menu.push(
        Item::sub(
            "title-rating",
            t("rating"),
            ratings(&ids, same(facts, |m| m.rating)),
        )
        .glyph(&icons::STAR),
    );
    menu.push(groups(facts, Kind::Category));
    menu.push(groups(facts, Kind::Tag));
    menu.push(groups(facts, Kind::Collection));
    if let From::Collection(id) = from {
        menu.push(
            Item::new(
                "title-uncollect",
                t("collection-remove-from"),
                set(Change::Collection(id, false)),
            )
            .glyph(&icons::MINUS),
        );
    }
    menu.push(Item::rule());
    if !all(|m| m.counts.unread == 0) {
        menu.push(
            Item::new(
                "title-all-read",
                t("chapter-mark-all"),
                set(Change::Read(true)),
            )
            .glyph(&icons::CHECK_ALL),
        );
    }
    if !all(|m| m.counts.read() == 0 && m.counts.visited.is_none()) {
        menu.push(
            Item::new(
                "title-all-unread",
                t("chapter-mark-all-unread"),
                set(Change::Read(false)),
            )
            .glyph(&icons::RESTORE),
        );
    }
    if online && !page_actions {
        let far: Vec<MangaId> = facts
            .titles
            .iter()
            .filter(|m| !m.source.is_local())
            .map(|m| m.id)
            .collect();
        menu.push(
            Item::sub("title-download", t("chapter-download"), downloads(&far))
                .glyph(&icons::DOWNLOAD),
        );
        menu.push(
            Item::new("title-update", t("library-update"), move |ui, _| {
                update(ui, UpdateScope::Titles(far.clone()))
            })
            .glyph(&icons::REFRESH),
        );
    }
    menu.push(Item::rule());
    menu.push(
        Item::new(
            "title-edit",
            t("title-edit"),
            with(crate::screens::title::edit::open),
        )
        .glyph(&icons::EDIT),
    );
    if let Some(id) = one.as_ref().filter(|m| m.favorite).map(|m| m.id) {
        menu.push(
            Item::new("title-migrate", t("title-migrate"), move |ui, _| {
                crate::screens::title::migrate::open(ui, id)
            })
            .glyph(&icons::MIGRATE),
        );
    }
    if let Some(m) = one.filter(|m| m.path.is_some()) {
        menu.push(
            Item::new("title-folder", t("show-in-folder"), move |ui, tx| {
                show_folder(ui, tx, &m)
            })
            .glyph(&icons::FOLDER)
            .when(crate::system::SHOWS_FOLDERS),
        );
    }
    if page_actions {
        return menu;
    }
    if all(|m| m.favorite) {
        menu.push(
            Item::new("title-remove", t("library-remove"), with(remove))
                .glyph(&icons::TRASH)
                .danger(),
        );
    } else {
        menu.push(
            Item::new("title-add", t("library-add"), set(Change::Kept(true))).glyph(&icons::PLUS),
        );
    }
    menu
}

/// Manual order only makes sense in a collection filled by hand.
pub fn sorts(manual: bool) -> Vec<SortKey> {
    SortKey::CHOICES
        .iter()
        .copied()
        .filter(|s| manual || *s != SortKey::Manual)
        .collect()
}
/// Colours offered for tags: apart from each other, and readable on every theme.
pub const TAG_COLORS: [u32; 10] = [
    0xf3c332, 0xf08a3c, 0xe8503a, 0xe0608f, 0xb274e0, 0x7a86f0, 0x4aa8e8, 0x35b8ad, 0x5cb865,
    0x9aa0ac,
];
