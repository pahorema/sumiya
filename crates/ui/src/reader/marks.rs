//! What can be done with the page under the pointer: mark it, note something about it,
//! copy it, keep it.
use super::{Panel, Reader, act, compare, showing};
use crate::{
    At, Reading, Route, Ui,
    kit::*,
    overlay::{Dialog, Item, dialog},
    shell,
};
use rune::{TextEdit, text_input};
use sumiya_core::{
    Ctl, Error, MangaId, MarkKind, NoticeLevel, PageId, PageMark, Picture, Priority,
};
use sumiya_i18n::{t, t_args};
use sumiya_library::MarkKey;
use sumiya_services::reading::Enhanced;

impl Reader {
    /// The page the hand is on, or the first one on screen.
    pub(super) fn page_at_hand(&self) -> Option<PageId> {
        let stage = self.stage.borrow();
        self.hand
            .pointer
            .and_then(|at| stage.page_under(at).map(|(p, _)| p.page))
            .or_else(|| {
                self.pages_on_screen()
                    .map(|(first, _)| PageId::new(self.chapter, first))
            })
    }
    pub(super) fn marks_of(&self, page: PageId) -> impl Iterator<Item = &PageMark> {
        self.books
            .get(&page.chapter)
            .into_iter()
            .flat_map(|b| &b.open.marks)
            .filter(move |m| m.page == page.index)
    }
    pub(super) fn is_marked(&self, page: PageId, kind: MarkKind) -> bool {
        self.marks_of(page).any(|m| m.kind == kind)
    }
    /// Whether any page on screen has a mark of this kind.
    pub(super) fn marked_here(&self, kind: MarkKind) -> bool {
        self.pages_on_screen().is_some_and(|(a, b)| {
            (a..=b).any(|i| self.is_marked(PageId::new(self.chapter, i), kind))
        })
    }
    pub(super) fn toggle_mark(&mut self, ui: &mut Ui, kind: MarkKind) {
        // With the bar's button any mark on screen can be taken away.
        let shown = self.pages_on_screen().and_then(|(a, b)| {
            (a..=b)
                .map(|i| PageId::new(self.chapter, i))
                .find(|p| self.is_marked(*p, kind))
        });
        let hand = self.page_at_hand().filter(|p| self.is_marked(*p, kind));
        if let Some(page) = hand.or(shown) {
            let Some(key) = self
                .marks_of(page)
                .find(|m| m.kind == kind)
                .map(MarkKey::from)
            else {
                return;
            };
            self.remove_mark(ui, key);
            return;
        }
        let Some(page) = self.page_at_hand() else {
            return;
        };
        self.add_mark(ui, page, kind, String::new());
    }
    fn add_mark(&mut self, ui: &mut Ui, page: PageId, kind: MarkKind, note: String) {
        let app = self.app.clone();
        ui.act(
            async move {
                app.query(move |library| {
                    library.add_page_mark(page.chapter, page.index, kind, &note)
                })
                .await
            },
            move |ui, _, _| {
                if kind == MarkKind::Bookmark {
                    let text = t_args(
                        "reader-bookmark-added",
                        &[("page", &(page.index + 1).to_string())],
                    );
                    ui.overlays().toast(NoticeLevel::Success, text);
                }
            },
        );
    }
    fn remove_mark(&mut self, ui: &mut Ui, key: MarkKey) {
        // The button answers at once; the library follows.
        if let Some(book) = self.books.get_mut(&key.page.chapter) {
            book.open.marks.retain(|m| MarkKey::from(m) != key);
        }
        let app = self.app.clone();
        ui.act(
            async move {
                app.query(move |library| library.remove_page_marks([key]).map(drop))
                    .await
            },
            |_, (), _| {},
        );
    }
    pub(super) fn invalidate_chapters(&mut self, ids: &[sumiya_core::ChapterId]) {
        self.list_stale = true;
        if self.chrome.panel != Some(Panel::Chapters) || self.closed {
            // A stale row must not let a click resume at an old position.
            self.list = None;
        }
        for (&id, book) in &mut self.books {
            book.marks_stale |= ids.is_empty() || ids.contains(&id);
            book.sides_stale |= ids.is_empty();
        }
    }
    pub(super) fn refresh_chapters(&mut self, ui: &Ui) {
        if self.list_stale && self.chrome.panel == Some(Panel::Chapters) {
            self.load_list(ui);
        }
        let Some(book) = self.books.get_mut(&self.chapter) else {
            return;
        };
        if book.refreshing || !(book.marks_stale || book.sides_stale) {
            return;
        }
        book.refreshing = true;
        book.marks_stale = false;
        let sides = std::mem::take(&mut book.sides_stale);
        let (app, chapter, page) = (self.app.clone(), self.chapter, self.ctx.page);
        ui.work(
            &self.ctx.scope,
            async move {
                let marks = app.chapter_marks(chapter).await;
                let neighbours = if sides {
                    app.chapter_neighbours(chapter).await.ok()
                } else {
                    None
                };
                (marks, neighbours)
            },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |r, _| {
                    let Some(book) = r.books.get_mut(&chapter) else {
                        return;
                    };
                    book.refreshing = false;
                    let (marks, neighbours) = result;
                    if let Ok(marks) = marks {
                        book.open.marks = marks;
                    }
                    if let Some((previous, next)) = neighbours {
                        let changed = book.open.previous.as_ref().map(|c| c.id)
                            != previous.as_ref().map(|c| c.id)
                            || book.open.next.as_ref().map(|c| c.id) != next.as_ref().map(|c| c.id);
                        book.open.previous = previous;
                        book.open.next = next;
                        r.stale = true;
                        if changed && r.is_strip() {
                            r.lay(None);
                            r.moving = true;
                        }
                    }
                });
            },
        );
    }
    pub(super) fn load_list(&mut self, ui: &Ui) {
        let Some(manga) = self.book().map(|b| b.open.manga.id) else {
            return;
        };
        if self.listing {
            return;
        }
        self.listing = true;
        self.list_stale = false;
        let (app, page, here) = (self.app.clone(), self.ctx.page, self.chapter);
        ui.work(
            &self.ctx.scope,
            async move { app.chapter_list(manga).await },
            move |ui, list, tx| {
                ui.with_page::<Self, _>(page, |r, ui| {
                    r.listing = false;
                    if r.list_stale {
                        return;
                    }
                    match list {
                        Ok(list) => {
                            // Another window may have moved on in a chapter kept nearby.
                            if r.chapter == here {
                                for chapter in &list {
                                    if chapter.id != here
                                        && let Some(book) = r.books.get_mut(&chapter.id)
                                    {
                                        let saved = &mut book.open.chapter;
                                        saved.progress = chapter.progress;
                                        saved.offset = chapter.offset;
                                        saved.finished = chapter.finished;
                                    }
                                }
                            }
                            if r.list.replace(list).is_none() {
                                tx.scroll_to_instant("chapters-scroll", 0., r.list_place());
                            }
                        }
                        Err(e) => ui.report(&e),
                    }
                });
            },
        );
    }

    /// The page as it is being looked at: better if that is on screen.
    async fn picture(
        engine: sumiya_services::reading::Engine<sumiya_renderer::PageTexture>,
        page: PageId,
        trim: bool,
        factor: Option<u8>,
    ) -> sumiya_core::Result<Picture> {
        if let Some(better) = factor.and_then(|f| engine.enhanced_picture(page, trim, f)) {
            return Ok(better);
        }
        engine
            .picture(page, trim, &Ctl::new(Priority::Visible))
            .await
    }
    pub(super) fn shown_factor(&self, page: PageId) -> Option<u8> {
        if self.original {
            None
        } else {
            self.engine.enhancement_key(page)
        }
    }
    pub(super) fn copy_page(&mut self, ui: &mut Ui) {
        let Some(page) = self.page_at_hand() else {
            return;
        };
        let work = Self::picture(
            self.engine.clone(),
            page,
            self.prefs.style.crop,
            self.shown_factor(page),
        );
        let images = self.thumbs.images().clone();
        ui.act(work, move |ui, picture, tx| {
            let (w, h) = picture.size();
            tx.copy_image(&images.rgba(w, h, picture.into_pixels()));
            ui.overlays()
                .toast(NoticeLevel::Success, t("reader-image-copied"));
        });
    }
    pub(super) fn save_page(&mut self, ui: &mut Ui) {
        let (Some(page), Some(book)) = (self.page_at_hand(), self.book()) else {
            return;
        };
        let name = format!(
            "{} - {} - {:03}",
            book.open.manga.title,
            book.open.chapter.title,
            page.index + 1
        );
        let name: String = name
            .chars()
            .map(|c| {
                if "<>:\"/\\|?*".contains(c) || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let (trim, factor) = (self.prefs.style.crop, self.shown_factor(page));
        let engine = self.engine.clone();
        let app = self.app.clone();
        let changed = trim || factor.is_some();
        ui.act(
            async move {
                if changed {
                    Ok("png")
                } else {
                    app.page_extension(page).await
                }
            },
            move |ui, ending, tx| {
                let mut options = crate::files::options("command-reader-save");
                options.file_name = Some(format!("{name}.{ending}"));
                let mut options = options.filter(ending.to_uppercase(), &[ending]);
                if ending != "png" {
                    options = options.filter("PNG", &["png"]);
                }
                crate::system::ask_save(ui, tx, options, move |ui, path, _| {
                    let app = ui.app.clone();
                    let place = path.clone();
                    ui.act(
                        async move {
                            let picture = if changed {
                                Some(Self::picture(engine, page, trim, factor).await?)
                            } else {
                                None
                            };
                            app.export_page(page, picture, path).await
                        },
                        |ui, (), _| {
                            crate::system::saved(ui, place, |ui, _| {
                                ui.overlays()
                                    .toast(NoticeLevel::Success, t("reader-image-saved"))
                            });
                        },
                    );
                });
            },
        );
    }
    pub(super) fn use_as_cover(&mut self, ui: &mut Ui) {
        let (Some(page), Some(manga)) = (self.page_at_hand(), self.book().map(|b| b.open.manga.id))
        else {
            return;
        };
        let app = self.app.clone();
        ui.act(
            async move { app.use_page_as_cover(manga, page).await },
            |ui, (), _| {
                ui.overlays()
                    .toast(NoticeLevel::Success, t("reader-cover-set"));
            },
        );
    }
    pub(super) fn open_folder(&mut self, ui: &mut Ui) {
        let (app, chapter) = (self.app.clone(), self.chapter);
        ui.act(
            async move { app.chapter_place(chapter).await },
            |ui, path, tx| {
                if tx.reveal_path(&path).is_err() {
                    ui.report(&Error::new(
                        sumiya_core::ErrorKind::NotFound,
                        path.display().to_string(),
                    ));
                }
            },
        );
    }
    pub(super) fn can_download(&self) -> bool {
        self.book()
            .is_some_and(|b| !b.open.manga.source.is_local() && !b.open.chapter.offline)
    }
    pub(super) fn download(&mut self, ui: &mut Ui) {
        let (app, chapter) = (self.app.clone(), self.chapter);
        ui.act(
            async move { app.downloads().now(vec![chapter], false).await },
            |ui, _, _| {
                ui.overlays()
                    .toast(NoticeLevel::Info, t("reader-download-started"));
            },
        );
    }
    pub(super) fn mark_read(&mut self, ui: &mut Ui) {
        let (app, chapter) = (self.app.clone(), self.chapter);
        ui.act(
            async move { app.mark_read(vec![chapter], true).await },
            |ui, (), _| {
                ui.overlays().toast(
                    NoticeLevel::Success,
                    t_args("notice-marked-read", &[("count", "1")]),
                );
            },
        );
    }
    pub(super) fn rate(&mut self, ui: &mut Ui, manga: MangaId, rating: Option<u8>) {
        for book in self.books.values_mut().filter(|b| b.open.manga.id == manga) {
            book.open.manga.rating = rating;
        }
        let app = self.app.clone();
        ui.act(
            async move {
                app.query(move |library| library.set_rating(&[manga], rating))
                    .await
            },
            |_, (), _| {},
        );
    }
    /// Try again what failed: one page, or everything on screen.
    pub(super) fn retry(&mut self, ui: &mut Ui, tx: &mut Tx, page: Option<PageId>) {
        if self.broken.remove(&self.chapter).is_some() {
            self.go(ui, tx, self.chapter, super::Aim::Resume);
            return;
        }
        let pages: Vec<PageId> = match page {
            Some(page) => vec![page],
            None => self
                .stage
                .borrow()
                .sheet
                .pages
                .iter()
                .map(|p| p.page)
                .collect(),
        };
        for page in pages {
            if self
                .engine
                .view(page)
                .is_some_and(|v| v.failed.is_some() || matches!(v.enhanced, Enhanced::Failed(_)))
            {
                self.engine.retry(page);
            }
        }
    }
    pub(super) fn has_text(&self) -> bool {
        self.app.text_reader().is_some()
    }
    /// Show the words of the pages, or their translation, or the pages as they are.
    pub(super) fn show_text(&mut self, ui: &Ui, mode: super::text::Mode) {
        let next = if self.text.mode() == mode && !self.text.retry_interrupted() {
            super::text::Mode::Off
        } else {
            mode
        };
        self.text.set(next);
        self.read_text(ui);
    }
    /// Read the pages on screen that nobody has read yet. Cheap when there are none.
    pub(super) fn read_text(&mut self, ui: &Ui) {
        let mode = self.text.mode();
        if mode == super::text::Mode::Off {
            return;
        }
        let settings = ui.settings();
        let (crop, rtl) = (self.prefs.style.crop, self.prefs.rtl);
        self.text
            .follow(&settings.ai, &settings.language, crop, rtl);
        // A components refresh can temporarily leave us without a reader. Text
        // already shown is still usable and must not disappear during that gap.
        let Some(eyes) = self.app.text_reader() else {
            return;
        };
        let stage = self.stage.borrow();
        self.text.forget(|p| {
            stage
                .sheet
                .pages
                .iter()
                .any(|q| q.page.chapter == p.chapter && q.page.index.abs_diff(p.index) <= 4)
        });
        for placed in &stage.sheet.pages {
            let page = placed.page;
            let Some(token) = self.text.begin(page, &self.ctx.scope) else {
                continue;
            };
            let (engine, eyes, id) = (self.engine.clone(), eyes.clone(), self.ctx.page);
            let translate = mode == super::text::Mode::Translation;
            let ctl = Ctl::new(if stage.is_seen(placed) {
                Priority::Visible
            } else {
                Priority::Adjacent
            })
            .cancel_with(token.clone());
            ui.work(
                &token.clone(),
                async move {
                    let picture = engine.picture(page, false, &ctl).await?;
                    eyes.read(page, &picture, translate, crop, rtl, &ctl).await
                },
                move |ui, found, _| {
                    // The result may already be on the desk when its mode changes.
                    if token.is_cancelled() {
                        return;
                    }
                    ui.with_page::<Self, _>(id, |r, ui| match found {
                        Ok(words) => r.text.put(ui, page, words),
                        Err(e) if e.is_cancelled() => {
                            // The page still belongs to this layer; only the work stopped.
                            r.text.forget(|p| p != page);
                            r.stale = true;
                        }
                        Err(e) if e.kind() == sumiya_core::ErrorKind::Busy => {
                            r.text.interrupted(page);
                            ui.report(&e);
                        }
                        Err(e) => {
                            r.text.set(super::text::Mode::Off);
                            ui.report(&e);
                        }
                    });
                },
            );
        }
    }

    /// Everything that can be done here, at the pointer.
    pub(super) fn page_menu(&mut self, ui: &mut Ui, x: f32, y: f32) {
        let Some(page) = self.page_at_hand() else {
            return;
        };
        let command = |id: &'static str| {
            let command = crate::commands::find(id);
            let item = Item::new(id, sumiya_i18n::command(id), move |ui, tx| {
                if let Some(command) = command {
                    (command.run)(ui, tx);
                }
            });
            match command {
                Some(command) => item.glyph(command.glyph).command(ui, id),
                None => item,
            }
        };
        let mark = |id: &'static str, on: &'static str, off: &'static str, kind, lit| {
            let marked = self.is_marked(page, kind);
            let mut item = command(id);
            item.title = t(if marked { off } else { on });
            if marked { item.glyph(lit) } else { item }
        };
        let mut items = vec![
            mark(
                "reader-bookmark",
                "bookmark-add",
                "bookmark-remove",
                MarkKind::Bookmark,
                &icons::BOOKMARK_ON,
            ),
            mark(
                "reader-favourite",
                "favourite-add",
                "favourite-remove",
                MarkKind::Favourite,
                &icons::HEART_ON,
            ),
            command("reader-note"),
            Item::rule(),
            command("reader-copy"),
            command("reader-save"),
            command("reader-cover"),
        ];
        if !frame().mobile {
            items.extend([
                command("reader-folder").when(crate::system::SHOWS_FOLDERS),
                Item::rule(),
                command("reader-lens"),
                command("reader-compare-pages"),
            ]);
        }
        if frame().mobile
            && let Some(why) = ui.app.enhancement_pause()
        {
            let entry = if let Some(action) = why.allow() {
                Item::new("reader-allow-battery", t(action), |ui, _| {
                    ui.change(|s| s.upscaling.on_battery = true);
                })
                .glyph(&icons::BATTERY)
            } else {
                Item::new("reader-graphics-status", t(why.message()), |ui, _| {
                    ui.go(Route::Settings(Some("upscaling")));
                })
                .glyph(&icons::INFO)
            };
            items.push(entry);
        }
        if self.engine.enhances() {
            let mut item = command("reader-upscale");
            if frame().mobile {
                let state = self
                    .engine
                    .view(page)
                    .map(|v| v.enhanced)
                    .unwrap_or_default();
                item.title = t(match state {
                    Enhanced::Ready(_) if self.original => "upscaling-enhanced",
                    Enhanced::Ready(_) => "upscaling-original",
                    Enhanced::Failed(_) => "retry",
                    Enhanced::Working(_) => "reader-enhancing",
                    Enhanced::None => "upscaling-enhance",
                });
                item.enabled = !matches!(state, Enhanced::Working(_));
            }
            items.push(item);
            items.push(command("reader-compare"));
        }
        if self.has_text() {
            items.push(command("reader-text"));
            if ui.app.text().can_translate() {
                items.push(command("reader-translate"));
            }
        }
        if !frame().mobile {
            items.extend([
                Item::rule(),
                command("reader-pages"),
                command("reader-window").when(crate::system::HAS_WINDOWS),
            ]);
        }
        if self.engine.view(page).is_some_and(|v| v.failed.is_some()) {
            items.insert(0, Item::rule());
            items.insert(0, command("reader-retry"));
        }
        ui.overlays().context_menu(x, y, items);
    }
    /// The menu of the button at the end of the bar: what the bar had no room for.
    pub(super) fn more_menu(&self, ui: &Ui, slim: bool) -> Vec<Item> {
        let command = |id: &'static str| {
            let command = crate::commands::find(id);
            let item = Item::new(
                format!("more-{id}"),
                sumiya_i18n::command(id),
                move |ui, tx| {
                    if let Some(command) = command {
                        (command.run)(ui, tx);
                    }
                },
            );
            match command {
                Some(command) => item.glyph(command.glyph).command(ui, id),
                None => item,
            }
        };
        let mut items = Vec::new();
        if slim && !frame().mobile {
            items.extend([
                command("reader-pages"),
                command("reader-chapters"),
                Item::rule(),
            ]);
        }
        items.extend([
            command("reader-go"),
            command("reader-advance").checked(self.advance.is_some()),
            command("reader-lens").checked(self.lens.on),
            command("reader-guided").checked(self.prefs.guided),
            command("reader-present").when(crate::system::HAS_WINDOWS),
            Item::rule(),
        ]);
        if self.engine.enhances() {
            items.extend([command("reader-compare"), command("reader-compare-side")]);
        }
        items.push(command("reader-compare-pages"));
        for (id, name) in self.editions.iter().take(6) {
            let id = *id;
            items.push(
                Item::new(
                    format!("edition-{id}"),
                    t_args("reader-compare-edition", &[("name", name)]),
                    move |ui, _| act(ui, |r, ui| r.compare_edition(ui, id)),
                )
                .glyph(&icons::COMPARE),
            );
        }
        items.push(Item::rule());
        if self.can_download() {
            items.push(command("reader-download"));
        }
        items.extend([
            command("reader-mark-read"),
            command("reader-folder").when(crate::system::SHOWS_FOLDERS && !frame().mobile),
            command("reader-window").when(crate::system::HAS_WINDOWS && !frame().mobile),
            command("reader-title"),
        ]);
        items
    }
    /// The same page of another edition, side by side.
    fn compare_edition(&mut self, ui: &mut Ui, other: MangaId) {
        let Some((page, _)) = self.pages_on_screen() else {
            return;
        };
        let (app, chapter, id) = (self.app.clone(), self.chapter, self.ctx.page);
        ui.act(
            async move {
                let found = app
                    .query(move |library| library.counterpart(chapter, other))
                    .await?;
                let found = found.ok_or_else(|| {
                    Error::new(sumiya_core::ErrorKind::NotFound, "no counterpart")
                        .key("error-no-counterpart")
                })?;
                app.open_chapter(found, &Ctl::new(Priority::Visible)).await
            },
            move |ui, open, _| {
                ui.with_page::<Self, _>(id, |r, _| {
                    let there = open.chapter.id;
                    let last = open.pages.saturating_sub(1);
                    if r.chapter != chapter {
                        return;
                    }
                    r.books.insert(there, super::Book::new(open, &r.prefs));
                    r.compare = Some(compare::Compare::pages(vec![
                        PageId::new(chapter, page),
                        PageId::new(there, page.min(last)),
                    ]));
                    r.stale = true;
                });
            },
        );
    }
    /// The colour that stands for the title, for the accent that follows covers.
    pub(super) fn load_tint(&mut self, ui: &Ui) {
        let Some(manga) = self.book().map(|b| b.open.manga.id) else {
            return;
        };
        let (app, page) = (self.app.clone(), self.ctx.page);
        ui.work(
            &self.ctx.scope,
            async move { app.query(move |library| library.summary(manga)).await },
            move |ui, found, _| {
                ui.with_page::<Self, _>(page, |r, _| {
                    if r.book().is_some_and(|b| b.open.manga.id == manga) {
                        r.tint = found.ok().flatten().and_then(|m| m.tint);
                    }
                });
            },
        );
    }
    pub(super) fn load_editions(&mut self, ui: &Ui) {
        let Some((manga, Some(work))) = self.book().map(|b| (b.open.manga.id, b.open.manga.work))
        else {
            self.editions.clear();
            return;
        };
        let (app, page) = (self.app.clone(), self.ctx.page);
        ui.work(
            &self.ctx.scope,
            async move { app.query(move |library| library.editions(work)).await },
            move |ui, found, _| {
                let Ok(found) = found else { return };
                ui.with_page::<Self, _>(page, |r, _| {
                    if r.book()
                        .is_none_or(|b| b.open.manga.id != manga || b.open.manga.work != Some(work))
                    {
                        return;
                    }
                    r.editions = found
                        .into_iter()
                        .filter(|m| m.id != manga)
                        .map(|m| {
                            (
                                m.id,
                                if m.source_name.is_empty() {
                                    m.title
                                } else {
                                    m.source_name
                                },
                            )
                        })
                        .collect();
                });
            },
        );
    }
}

/// The same place in a window of its own.
pub fn another_window(ui: &mut Ui, tx: &mut Tx) {
    let Some(at) = showing(ui).and_then(|r| r.pages_on_screen().map(|(page, _)| (r.chapter, page)))
    else {
        return;
    };
    shell::open_window(
        ui,
        tx,
        Route::Read(Reading {
            chapter: at.0,
            at: At::Page(at.1),
        }),
    );
}

/// A few words about a page. They hang on its bookmark.
struct Note {
    page: PageId,
    kept: Option<MarkKey>,
    changed: bool,
    edit: TextEdit,
}
pub fn write_note(ui: &mut Ui, tx: &mut Tx) {
    let Some(r) = showing(ui) else { return };
    let Some(page) = r.page_at_hand() else { return };
    let kept = r
        .marks_of(page)
        .find(|m| !m.note.is_empty())
        .or_else(|| r.marks_of(page).next());
    let note = Note {
        page,
        kept: kept.map(MarkKey::from),
        changed: false,
        edit: TextEdit::new(kept.map_or("", |m| m.note.as_str())),
    };
    ui.overlays().show(note);
    tx.focus_when_shown("note-text", false);
}
fn save_note(ui: &mut Ui) {
    let Some(note) = ui.overlays().dialog_mut::<Note>() else {
        return;
    };
    let (page, kept, words) = (note.page, note.kept, note.edit.text.trim().to_owned());
    ui.overlays().close_dialog();
    if let Some(key) = kept {
        let app = ui.app.clone();
        ui.act(
            async move {
                app.query(move |library| library.set_mark_note(key, &words))
                    .await
            },
            |_, (), _| {},
        );
    } else {
        act(ui, |r, ui| r.add_mark(ui, page, MarkKind::Bookmark, words));
    }
}
impl Dialog for Note {
    fn dismiss(&mut self, ui: &mut Ui) -> bool {
        ui.discard_changes(self.changed)
    }
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let style = body(14., 450.).lh((21. * frame().text).round());
        let field = text_input(&self.edit, style)
            .key("note-text")
            .label(t("reader-note-hint"))
            .placeholder(t("reader-note-hint"), c.ink3)
            .color(c.ink)
            .caret(c.accent_ink, c.accent_soft)
            .no_focus_ring()
            .w_full()
            .min_h((126. * frame().text).round())
            .max_h((frame().h - 260.).max(120.))
            .on_edit_opt(|ui: &mut Ui| ui.overlays().dialog_mut::<Note>().map(|n| &mut n.edit))
            .on_input_change(|ui: &mut Ui, _| {
                if let Some(note) = ui.overlays().dialog_mut::<Note>() {
                    note.changed = true;
                }
            });
        let shell = col()
            .w_full()
            .px(11.)
            .py(9.)
            .radius(4.)
            .fill(c.bg)
            .border(1., c.line)
            .focus_within_ring(1.5, 0., c.accent_ink)
            .child(field);
        dialog(
            "note",
            t_args(
                "reader-note-title",
                &[("page", &(self.page.index + 1).to_string())],
            ),
            480.,
            shell,
            vec![
                button("note-cancel", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                button("note-save", t("save"))
                    .primary()
                    .on(|ui, _| save_note(ui)),
            ],
        )
    }
}

impl Reader {
    /// Which panel is open, for the buttons that open them.
    pub(super) fn is_open(&self, panel: Panel) -> bool {
        self.chrome.panel == Some(panel)
    }
}
