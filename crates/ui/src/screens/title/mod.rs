//! The page of a title: what it is, how far one is, and its chapters.
mod aside;
pub mod chapters;
pub mod edit;
mod head;
mod list;
pub mod migrate;

use super::{
    Ctx,
    library::{plan::Selection, trouble},
};
use crate::{
    Reading, Route, Ui,
    kit::*,
    state::{At, Screen},
};
use chapters::{Look, Row};
use rune::{Image, Key, KeyEvent, TextEdit};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};
use sumiya_core::{
    CancellationToken, Chapter, ChapterId, Ctl, DownloadState, Error, ErrorKind, Event, MangaId,
    MangaSummary, Priority, text::fold,
};
use sumiya_i18n::{t, t_args};
use sumiya_services::{Backdrop, lists::TitlePage};

/// The widest the page gets before it is centred.
const MAX: f32 = 1720.;
const SCROLL: &str = "title-scroll";
fn has_aside() -> bool {
    room() - 2. * gutter(MAX) >= 960. * frame().text.max(1.)
}

/// The order used by range selection excludes volume headings and gaps. Build it
/// together with the sticky headers, not on every frame or key press.
#[derive(Default)]
struct Listing {
    rows: Rc<Vec<Row>>,
    order: Vec<ChapterId>,
    heads: Vec<usize>,
}

impl Listing {
    fn arrange(&mut self, list: &[Chapter], look: &Look, selection: &mut Selection<ChapterId>) {
        self.rows = Rc::new(chapters::arrange(list, look));
        self.order.clear();
        self.heads.clear();
        for (i, row) in self.rows.iter().enumerate() {
            match row {
                Row::Chapter(n) => self.order.push(list[*n].id),
                Row::Volume { .. } => self.heads.push(i),
                Row::Gap(_) => {}
            }
        }
        // The count, the anchor and the targets of every action must agree, even
        // when a selected chapter is filtered away by the action itself.
        let visible =
            (!selection.is_empty()).then(|| self.order.iter().copied().collect::<HashSet<_>>());
        selection.retain(|id| visible.as_ref().is_some_and(|ids| ids.contains(&id)));
    }

    fn shown<'a>(&'a self, list: &'a [Chapter]) -> impl Iterator<Item = &'a Chapter> {
        self.rows.iter().filter_map(move |row| match row {
            Row::Chapter(i) => Some(&list[*i]),
            _ => None,
        })
    }

    /// A volume action covers the releases counted in its heading, queued oldest first.
    fn volume_ids(&self, list: &[Chapter], of: Option<f64>, oldest_first: bool) -> Vec<ChapterId> {
        let mut ids: Vec<_> = self
            .shown(list)
            .filter(|c| c.volume == of)
            .map(|c| c.id)
            .collect();
        if !oldest_first {
            ids.reverse();
        }
        ids
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Job {
    state: DownloadState,
    completed: u32,
    pages: Option<u32>,
}

pub struct TitleScreen {
    ctx: Ctx,
    id: MangaId,
    /// What the shelf knew, until the page itself has arrived.
    seed: Option<MangaSummary>,
    page: Option<Rc<TitlePage>>,
    failed: Option<Error>,
    asked: u64,
    stale: bool,
    refreshing: bool,
    look: Look,
    search: TextEdit,
    listing: Listing,
    groups: Vec<String>,
    version: u64,
    selection: Selection<ChapterId>,
    jobs: HashMap<ChapterId, Job>,
    jobs_stale: bool,
    jobs_asked: u64,
    /// The wash behind the head, and what it was made for.
    backdrop: Option<((i64, Backdrop), Image)>,
    painting: Option<(i64, Backdrop)>,
    /// The whole synopsis is shown.
    told: bool,
    /// On narrow windows: the facts instead of the chapters.
    details: bool,
    notes: TextEdit,
    notes_focused: bool,
    /// When the note was last touched, until it is saved.
    noted: Option<Instant>,
    /// The latest write and the signal it gives the next one when it finishes.
    writing: Option<(Instant, CancellationToken)>,
    place: Place,
    /// Height of the head, above the chapters.
    above: Rc<Cell<f32>>,
}

impl TitleScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx, id: MangaId) -> Self {
        let seed = ui.opening.clone().filter(|m| m.id == id);
        let mut screen = Self {
            ctx,
            id,
            seed,
            page: None,
            failed: None,
            asked: 0,
            stale: false,
            refreshing: false,
            look: Look::default(),
            search: TextEdit::new(""),
            listing: Listing::default(),
            groups: Vec::new(),
            version: 0,
            selection: Selection::default(),
            jobs: HashMap::new(),
            jobs_stale: false,
            jobs_asked: 0,
            backdrop: None,
            painting: None,
            told: false,
            details: false,
            notes: TextEdit::new(""),
            notes_focused: false,
            noted: None,
            writing: None,
            place: Place::default(),
            above: Rc::default(),
        };
        screen.load(ui);
        screen.load_jobs(ui);
        screen
    }

    fn load(&mut self, ui: &mut Ui) {
        self.stale = false;
        self.asked += 1;
        let (asked, id, page) = (self.asked, self.id, self.ctx.page);
        let app = ui.app.clone();
        ui.work(
            &self.ctx.scope,
            async move { app.title_page(id).await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, ui| {
                    if s.asked != asked {
                        return;
                    }
                    match result {
                        Ok(found) => s.arrived(ui, found),
                        Err(e) => s.failed = Some(e),
                    }
                });
            },
        );
    }
    fn arrived(&mut self, ui: &mut Ui, mut found: TitlePage) {
        let first = self.page.is_none();
        self.failed = None;
        if !self.notes_focused
            && self.noted.is_none()
            && self.writing.is_none()
            && self.notes.text != found.details.manga.notes
        {
            self.notes = TextEdit::new(&found.details.manga.notes);
        }
        if let Some(text) = &mut found.details.manga.description {
            *text = head::tidy(text);
        }
        self.groups = chapters::groups(&found.details.chapters);
        self.look.hidden.clone_from(&found.hidden_groups);
        self.seed = Some(found.title.clone());
        // Opened from a list of a source: nobody has asked for its chapters yet.
        let bare = first
            && found.details.manga.refreshed.is_none()
            && !found.details.manga.source.is_local();
        self.page = Some(Rc::new(found));
        self.arrange();
        if bare {
            self.refresh(ui, false);
        }
    }
    fn load_jobs(&mut self, ui: &mut Ui) {
        self.jobs_stale = false;
        self.jobs_asked += 1;
        let turn = self.jobs_asked;
        let app = ui.app.clone();
        let (id, page) = (self.id, self.ctx.page);
        ui.work(
            &self.ctx.scope,
            async move { app.downloads().list().await },
            move |ui, list, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    if s.jobs_asked != turn {
                        return;
                    }
                    let Ok(list) = list else { return };
                    s.jobs = list
                        .into_iter()
                        .filter(|d| d.manga == id && d.state != DownloadState::Done)
                        .map(|d| {
                            (
                                d.chapter,
                                Job {
                                    state: d.state,
                                    completed: d.completed,
                                    pages: d.pages,
                                },
                            )
                        })
                        .collect();
                });
            },
        );
    }
    /// Ask the source what is new. `loud` says what came of it.
    fn refresh(&mut self, ui: &mut Ui, loud: bool) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        let app = ui.app.clone();
        let (id, page) = (self.id, self.ctx.page);
        let ctl = Ctl::new(Priority::Visible).cancel_with(self.ctx.scope.clone());
        ui.work(
            &self.ctx.scope,
            async move { app.refresh_title(id, &ctl).await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, ui| {
                    s.refreshing = false;
                    match result {
                        Ok(change) => {
                            s.load(ui);
                            if loud {
                                let count = change.new.len().to_string();
                                ui.overlays().toast(
                                    sumiya_core::NoticeLevel::Success,
                                    t_args("library-updated", &[("count", &count)]),
                                );
                            }
                        }
                        // Nobody asked, and what is known already is here to be read.
                        Err(e) if !loud && !s.chapters().is_empty() => {
                            tracing::info!("not refreshed: {e:#}")
                        }
                        Err(e) => ui.report(&e),
                    }
                });
            },
        );
    }

    fn arrange(&mut self) {
        let Some(page) = &self.page else { return };
        self.look.text.clone_from(&self.search.text);
        self.listing
            .arrange(&page.details.chapters, &self.look, &mut self.selection);
        self.version += 1;
    }
    fn chapters(&self) -> &[Chapter] {
        self.page.as_deref().map_or(&[], |p| &p.details.chapters)
    }
    fn chapter(&self, id: ChapterId) -> Option<&Chapter> {
        self.chapters().iter().find(|c| c.id == id)
    }
    fn selected(&self) -> impl Iterator<Item = &Chapter> {
        self.listing
            .shown(self.chapters())
            .filter(|c| self.selection.has(c.id))
    }
    fn chosen(&self) -> Vec<ChapterId> {
        self.selected().map(|c| c.id).collect()
    }
    fn chosen_saved(&self) -> Vec<ChapterId> {
        self.selected()
            .filter(|c| c.offline)
            .map(|c| c.id)
            .collect()
    }

    fn save_notes(&mut self, ui: &mut Ui) {
        let Some(at) = self.noted.take() else { return };
        let done = CancellationToken::new();
        let previous = self.writing.replace((at, done.clone()));
        let (id, text, app) = (self.id, self.notes.text.clone(), ui.app.clone());
        let (page, desk) = (self.ctx.page, ui.desk());
        ui.app.exec().vital(async move {
            let _finished = done.drop_guard();
            if let Some((_, previous)) = previous {
                previous.cancelled().await;
            }
            let result = app.query(move |library| library.set_notes(id, &text)).await;
            desk.put(move |ui, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    if s.writing.as_ref().is_some_and(|(when, _)| *when == at) {
                        if result.is_ok() {
                            s.writing = None;
                        } else {
                            // Try again when leaving, without replacing a newer edit.
                            s.noted.get_or_insert(at);
                        }
                    }
                });
                if let Err(e) = result {
                    ui.report(&e);
                }
            });
        });
    }

    /// Have the wash painted for the size and the colours there are now.
    fn paint(&mut self, ui: &mut Ui) {
        let Some(m) = &self.seed else { return };
        let f = frame();
        let c = p();
        // Half the pixels are more than enough for something without edges.
        let wide = ((room() * f.scale / 2.) as u32).div_ceil(160).clamp(2, 10) * 160;
        let look = Backdrop {
            width: wide,
            height: 260,
            ground: hex(c.bg),
            ink: hex(c.ink2),
        };
        let key = (m.cover_revision, look);
        if self.painting == Some(key) || self.backdrop.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        // Made for another theme it would swallow the text.
        if self
            .backdrop
            .as_ref()
            .is_some_and(|((_, old), _)| old.ground != look.ground)
        {
            self.backdrop = None;
        }
        self.painting = Some(key);
        let app = ui.app.clone();
        let (id, page) = (self.id, self.ctx.page);
        let ctl = Ctl::new(Priority::Visible).cancel_with(self.ctx.scope.clone());
        ui.work(
            &self.ctx.scope,
            async move { app.backdrop(id, look, &ctl).await },
            move |ui, result, _| {
                let image = result.ok().map(|picture| ui.covers.image(picture));
                ui.with_page::<Self, _>(page, |s, _| {
                    // Without a cover the page is simply plain; asking again changes nothing.
                    if let Some(image) = image.filter(|_| s.painting == Some(key)) {
                        s.backdrop = Some((key, image));
                    }
                });
            },
        );
    }
}

/// A theme colour as the services want it.
pub fn hex(c: Color) -> u32 {
    [c.r, c.g, c.b].iter().fold(0, |out, v| {
        let v = v.clamp(0., 1.);
        let s = if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        out << 8 | (s * 255.).round() as u32
    })
}
/// What a chapter is called.
pub fn name_of(c: &Chapter) -> String {
    let title = c.title.trim();
    if !title.is_empty() {
        return title.to_owned();
    }
    match (c.volume, c.number) {
        (Some(v), Some(_)) => t_args(
            "chapter-volume-number",
            &[
                ("volume", &chapters::figure(Some(v))),
                ("number", &chapters::figure(c.number)),
            ],
        ),
        (None, Some(_)) => t_args("chapter-number", &[("number", &chapters::figure(c.number))]),
        (Some(v), None) => t_args("chapter-volume", &[("volume", &chapters::figure(Some(v)))]),
        (None, None) => t("chapter").into_owned(),
    }
}
/// Open a menu right under a control, however it was pressed.
fn under(tx: &mut Tx, key: &str, items: Vec<crate::overlay::Item>) {
    tx.read_layout(
        key.to_owned(),
        move |ui: &mut Ui, at: Option<[f32; 4]>, _: &mut Tx| {
            let [x, y, _, h] = at.unwrap_or([0.; 4]);
            ui.overlays().context_menu(x, y + h + 4., items);
        },
    );
}
/// Show other chapters, or the same in another order. The controls stay where they are:
/// the viewport would rather follow the chapter it had at the top.
fn rearrange(ui: &mut Ui, f: impl FnOnce(&mut TitleScreen) + Send + 'static) {
    ui.desk().put(move |ui, tx| {
        screen(ui, |s, _| {
            f(s);
            s.arrange();
            tx.scroll_to_instant(SCROLL, 0., s.place.offset().min(s.above.get()));
        });
    });
}
fn screen(ui: &mut Ui, f: impl FnOnce(&mut TitleScreen, &mut Ui)) {
    ui.with::<TitleScreen, _>(f);
}
fn read(ui: &mut Ui, chapter: ChapterId, at: At) {
    ui.go(Route::Read(Reading { chapter, at }));
}

impl Screen for TitleScreen {
    fn title(&self, _: &Ui) -> String {
        self.seed
            .as_ref()
            .map_or_else(|| t("title").into_owned(), |m| m.title.clone())
    }

    fn cover_tint(&self) -> Option<u32> {
        self.seed.as_ref().and_then(|m| m.tint)
    }

    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let g = gutter(MAX);
        if let Some(e) = &self.failed {
            let gone = e.kind() == ErrorKind::NotFound;
            return col()
                .w_full()
                .h_full()
                .pt(24.)
                .pb(24.)
                .child(trouble(e, g, move |ui, _| {
                    if gone {
                        ui.replace(Route::Library);
                    } else {
                        screen(ui, |s, ui| {
                            s.failed = None;
                            s.load(ui);
                        });
                    }
                }));
        }
        let width = room() - 2. * g;
        let split = has_aside();
        let choosing = (split || !self.details) && self.selection.is_active();
        let above = self.above.clone();
        let head = self.head(ui, width, g).on_layout_any(move |at, tx| {
            above.set(at[3]);
            tx.live_only();
        });
        let mut content = col().w_full().child(head);
        let side = if width >= 1400. { 340. } else { 300. };
        let list = || self.list(ui, if split { width - side - 44. } else { width }, !split);
        let below = row().w_full().px(g).gap(44.).items_start().pb(if choosing {
            list::bulk_height() + 52.
        } else {
            48.
        });
        content = content.child(if split {
            below.child(list().grow(1.).shrink().min_w(0.)).child(
                scrolling(
                    col()
                        .key("aside")
                        .w(side)
                        .max_h(frame().page())
                        .scroll(rune::ScrollSpec::default())
                        .child(self.aside(ui, side)),
                )
                .w(side)
                .sticky_top(0.),
            )
        } else if self.details {
            below.child(
                col()
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .child(self.tabs(width))
                    .child(self.aside(ui, width)),
            )
        } else {
            below.child(list().grow(1.).shrink().min_w(0.))
        });
        let mut page = el()
            .w_full()
            .h_full()
            .child(col().w_full().h_full().child(page_scroll(
                SCROLL,
                &self.place,
                content,
                list::scroll_margin(),
            )));
        if self.refreshing {
            page = page.child(working(room(), 0.));
        }
        if choosing {
            page = page.child(self.bulk());
        }
        if frame().mobile {
            let bar = row()
                .key("header")
                .w_full()
                .px(4.)
                .min_h(56.)
                .center_y()
                .child(tool("go-back", &icons::BACK, t("back"), |ui, _| {
                    if ui.can_go(false) {
                        ui.step(false);
                    } else {
                        ui.start(Route::Library);
                    }
                }))
                .child(el().grow(1.))
                .children(self.seed.as_ref().map(|m| self.secondary(m, width)));
            return headed(bar, None, page.shrink().min_h(0.), false);
        }
        page
    }

    fn event(&mut self, _: &mut Ui, event: &Event) {
        match event {
            Event::Library | Event::Categories | Event::Collections => self.stale = true,
            Event::Manga(ids) if ids.contains(&self.id) => self.stale = true,
            Event::Chapters(id, _) | Event::Tracking(id) if *id == self.id => self.stale = true,
            Event::Queue => self.jobs_stale = true,
            Event::Download(d) if d.manga == self.id => {
                if d.state == DownloadState::Done {
                    self.jobs.remove(&d.chapter);
                    self.stale = true;
                } else {
                    self.jobs.insert(
                        d.chapter,
                        Job {
                            state: d.state,
                            completed: d.completed,
                            pages: d.pages,
                        },
                    );
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let find = matches!(e.key, Key::Command('f')) && !e.mods.shift;
        if find || (!tx.text_focused() && matches!(&e.key, Key::Text(s) if s == "/")) {
            self.details = false;
            tx.scroll_into_view("chapter-search");
            tx.focus_when_shown("chapter-search", true);
            tx.select_all_text("chapter-search");
            return true;
        }
        if tx.text_focused() {
            let here = tx.focused().is_some_and(|k| k.ends_with("chapter-search"));
            if here
                && matches!(e.key, Key::Down | Key::Enter)
                && let Some(&first) = self.listing.order.first()
            {
                list::focus(tx, first);
                return true;
            }
            if e.key == Key::Escape {
                if here && !self.search.text.is_empty() {
                    self.search = TextEdit::new("");
                    self.arrange();
                } else {
                    tx.blur();
                }
                return true;
            }
            return false;
        }
        match e.key {
            Key::Function(5) => self.refresh(ui, true),
            Key::Function(2) => edit::open(ui, vec![self.id]),
            _ if self.details && !has_aside() => return false,
            Key::Escape if self.selection.is_active() => self.selection.clear(),
            Key::Command('a') => self.selection.all(self.listing.order.iter().copied()),
            _ => return self.list_keys(ui, e, tx),
        }
        true
    }

    fn tick(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        if self.jobs_stale {
            self.load_jobs(ui);
        }
        if self.stale {
            self.load(ui);
        }
        self.paint(ui);
        if let Some(at) = self.noted
            && self.writing.as_ref().is_none_or(|(when, _)| *when != at)
        {
            const REST: Duration = Duration::from_millis(900);
            match REST.checked_sub(at.elapsed()) {
                Some(wait) if !wait.is_zero() => tx.wake_after(wait),
                _ => self.save_notes(ui),
            }
        }
        false
    }
    fn shown(&mut self, ui: &mut Ui) {
        if let Some(m) = &self.seed {
            ui.opening = Some(m.clone());
        }
        self.stale = true;
        self.load_jobs(ui);
    }
    fn hidden(&mut self, ui: &mut Ui) {
        self.notes_focused = false;
        self.save_notes(ui);
    }
    /// A window that is covered or minimised has no ticks to save them later.
    fn focus(&mut self, ui: &mut Ui, on: bool) {
        if !on {
            self.save_notes(ui);
        }
    }
    fn put_away(&mut self, ui: &mut Ui) {
        self.save_notes(ui);
    }
}

impl TitleScreen {
    /// Every other name of the title, without repeating it.
    fn other_names(&self) -> Vec<String> {
        let Some(page) = &self.page else {
            return Vec::new();
        };
        let own = fold(&page.title.title);
        page.details
            .aliases
            .iter()
            .map(|a| a.title.clone())
            .filter(|a| fold(a) != own)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::testing::{book, until};
    use chapters::Show;

    #[test]
    fn a_note_is_saved_when_the_window_loses_the_focus() {
        crate::test_window(Route::Settings(None), |window| {
            let app = window.state.app.clone();
            let id = book(&app, "Spring");
            let mut ui = Ui::new(app.clone(), Route::Manga(id), true);
            screen(&mut ui, |s, _| {
                s.notes = TextEdit::new("Read it again");
                s.noted = Some(Instant::now());
            });
            ui.with_current(|screen, ui| screen.focus(ui, false));
            // Without another tick: a hidden window has none.
            let start = Instant::now();
            while app
                .exec()
                .block_on(app.title_page(id))
                .unwrap()
                .details
                .manga
                .notes
                != "Read it again"
            {
                assert!(start.elapsed() < Duration::from_secs(10));
                std::thread::sleep(Duration::from_millis(2));
            }
        });
    }

    #[test]
    fn new_chapter_data_does_not_stop_a_fling_or_hide_search_behind_back() {
        use rune::{
            Runtime,
            TouchPhase::{Ended, Moved, Started},
        };
        crate::test_window(Route::Settings(None), |window| {
            let app = window.state.app.clone();
            let id = book(&app, "Spring");
            app.database()
                .write(|tx| {
                    tx.execute(
                        "WITH RECURSIVE n(i) AS (SELECT 2 UNION ALL SELECT i+1 FROM n WHERE i<90)
                     INSERT INTO chapter(id,manga,url,position,number,volume)
                     SELECT i,?,'/'||i,-i,i,CASE WHEN i>45 THEN 2 ELSE 1 END FROM n",
                        [id.0],
                    )?;
                    Ok(())
                })
                .unwrap();
            let mut page = app.exec().block_on(app.title_page(id)).unwrap();
            let oldest = page.details.chapters.pop().unwrap();
            let mut ui = Ui::new(app.clone(), Route::Manga(id), true);
            screen(&mut ui, |s, ui| s.arrived(ui, page.clone()));
            let mut w = Runtime::new(
                ui,
                |ui, cx| {
                    phone_frame(ui, cx);
                    ui.screen_view(cx)
                },
                (412., 820.),
                rune::Env::new(true, 1.),
            );
            w.frame(0.);
            w.frame(1. / 60.);
            let rect = |w: &Runtime<Ui>, key: &str| {
                w.elements()
                    .into_iter()
                    .find(|e| !e.exiting && e.key.as_deref() == Some(key))
                    .unwrap()
                    .rect
            };
            let viewport = rect(&w, SCROLL);
            for (phase, y, t) in [
                (Started, 690., 0.),
                (Moved, 580., 0.04),
                (Moved, 445., 0.08),
                (Ended, 445., 0.09),
            ] {
                w.touch(1, phase, 80., y, t);
                w.frame(1. / 60.);
            }
            page.details.chapters.push(oldest);
            w.update(move |ui, _| screen(ui, |s, ui| s.arrived(ui, page)));
            let mut last = rect(&w, "head")[1];
            for _ in 0..18 {
                w.frame(1. / 60.);
                let y = rect(&w, "head")[1];
                assert!(y < last, "coast stopped: {last} -> {y}");
                assert_eq!(rect(&w, SCROLL), viewport);
                last = y;
            }
            assert_eq!(rect(&w, "chapter-tools")[1], viewport[1]);
            for (phase, y, t) in [
                (Started, 310., 0.42),
                (Moved, 342., 0.5),
                (Moved, 407., 0.62),
                (Ended, 407., 1.),
            ] {
                w.touch(2, phase, 80., y, t);
                w.frame(1. / 60.);
                let header = rect(&w, "header");
                let tools = rect(&w, "chapter-tools");
                assert_eq!(tools[1], header[1] + header[3]);
                assert_eq!(rect(&w, "row-0")[1], tools[1] + tools[3]);
                if y == 342. {
                    assert!(header[1] < 0. && tools[1] > 0.);
                }
            }
            let [_, y, _, height] = rect(&w, "header");
            assert_eq!(y, viewport[1]);
            assert_eq!(rect(&w, "chapter-tools")[1], y + height);
            assert!(w.find("chapter-search").is_some());
            w.update(|_, tx| list::focus(tx, ChapterId(90)));
            for _ in 0..4 {
                w.frame(1. / 60.);
            }
            let volume = rect(&w, "row-0");
            assert!(
                w.elements()
                    .iter()
                    .any(|e| e.focused && e.key.as_deref() == Some("chapter-90"))
            );
            assert!(rect(&w, "chapter-90")[1] >= volume[1] + volume[3] - 0.1);
            let (x, y) = w.find("volume-read-0").unwrap();
            w.touch(3, Started, x, y, 1.2);
            w.touch(3, Ended, x, y, 1.25);
            w.frame(1. / 60.);
            until(&mut w, "tapped volume", |_| {
                app.library().chapter(ChapterId(90)).unwrap().finished
            });
            assert!(!app.library().chapter(ChapterId(45)).unwrap().finished);
        });
    }

    #[test]
    fn a_large_library_button_leaves_room_for_the_last_title_action() {
        crate::test_window(Route::Library, |w| {
            let id = book(&w.state.app, "Spring");
            let mut title = w.state.app.library().summary(id).unwrap().unwrap();
            title.favorite = false;
            title.source = sumiya_core::SourceId(1);
            let mut phone = rune::Runtime::new(
                Ui::new(w.state.app.clone(), Route::Manga(id), true),
                |ui, cx| {
                    crate::theme::set(ui, cx, false);
                    on_phone([0.; 4], || ui.screen_view(cx))
                },
                (320., 660.),
                rune::Env::new(true, 1.),
            );
            phone.state.screen_mut::<TitleScreen>().unwrap().seed = Some(title);
            phone.set_system_text_scale(1.6);
            phone.frame(0.);
            let mut end = 0.;
            let elements = phone.elements();
            for key in [
                "go-back",
                "title-keep",
                "title-download",
                "title-refresh",
                "title-more",
            ] {
                let [x, _, width, _] = elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap()
                    .rect;
                assert!(x >= end && x + width <= 320., "{key} at {x} + {width}");
                end = x + width;
            }
        });
    }

    #[test]
    fn the_first_frame_uses_the_visible_cover_even_with_a_background_tab() {
        crate::test_window(Route::Library, |window| {
            let ui = &mut window.state;
            ui.change(|s| s.appearance.accent = sumiya_core::AccentChoice::Dynamic);
            let cover = |ui: &mut Ui, name, tint| {
                let id = book(&ui.app, name);
                let mut m = ui.app.library().summary(id).unwrap().unwrap();
                m.tint = Some(tint);
                ui.opening = Some(m);
                Route::Manga(id)
            };
            let first = cover(ui, "Spring", 0x20c040);
            ui.go(first);
            assert_eq!(ui.cover_tint(), Some(0x20c040));
            let other = cover(ui, "Winter", 0x2040c0);
            ui.open_tab(other, false);
            assert_eq!(ui.cover_tint(), Some(0x20c040));
            ui.select_tab(1);
            assert_eq!(ui.cover_tint(), Some(0x2040c0));
        });
    }

    #[test]
    fn only_a_title_in_the_library_can_move_to_another_edition() {
        crate::test_window(Route::Library, |window| {
            let app = window.state.app.clone();
            let from = book(&app, "Spring");
            let to = book(&app, "Autumn");
            app.library().group_editions(&[from, to], true).unwrap();
            window.state.replace(Route::Manga(from));
            let edition = format!("edition-move-{to}");
            until(window, "edition", |w| w.find(&edition).is_some());
            assert!(window.find("title-migrate-open").is_some());
            app.library().set_favorite(&[from], false).unwrap();
            until(window, "removed", |w| w.find("title-keep").is_some());
            assert!(window.find("title-migrate-open").is_none());
            assert!(window.find(&edition).is_none());
        });
    }

    #[test]
    fn a_note_put_away_before_the_pause_is_on_disk_when_the_program_closes() {
        let _turn = crate::speak("en");
        let dir = tempfile::tempdir().unwrap();
        let app =
            sumiya_services::App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        let id = book(&app, "Winter");
        let mut ui = Ui::new(app.clone(), Route::Manga(id), true);
        ui.with::<TitleScreen, _>(|s, ui| {
            s.notes = TextEdit::new("Just before closing");
            s.noted = Some(Instant::now());
            s.put_away(ui);
        })
        .unwrap();
        drop(ui);
        app.shutdown();
        assert_eq!(
            app.library().manga(id).unwrap().notes,
            "Just before closing"
        );
    }

    #[test]
    fn closing_a_hidden_page_does_not_overwrite_a_newer_note_from_another_window() {
        let _turn = crate::speak("en");
        let dir = tempfile::tempdir().unwrap();
        let app =
            sumiya_services::App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        let id = book(&app, "Spring");
        let mut ui = Ui::new(app.clone(), Route::Manga(id), true);
        let done = ui
            .with::<TitleScreen, _>(|s, ui| {
                s.notes = TextEdit::new("Older");
                s.noted = Some(Instant::now());
                s.hidden(ui);
                s.writing.as_ref().unwrap().1.clone()
            })
            .unwrap();
        app.exec().block_on(done.cancelled());
        assert_eq!(app.library().manga(id).unwrap().notes, "Older");
        app.library().set_notes(id, "Newer").unwrap();
        // The hidden window has not polled its desk since the first save.
        ui.with_current(|screen, ui| screen.hidden(ui));
        drop(ui);
        app.shutdown();
        assert_eq!(app.library().manga(id).unwrap().notes, "Newer");
    }

    #[test]
    fn a_refresh_leaves_the_note_being_written_alone() {
        crate::test_window(Route::Library, |window| {
            let id = book(&window.state.app, "Winter");
            window.state.replace(Route::Manga(id));
            until(window, "title", |w| {
                w.state.screen::<TitleScreen>().unwrap().page.is_some()
            });
            let app = &window.state.app;
            let old = app.exec().block_on(app.title_page(id)).unwrap();
            window
                .state
                .with::<TitleScreen, _>(|s, ui| {
                    s.notes_focused = true;
                    s.notes = TextEdit::new("One ");
                    s.arrived(ui, old.clone());
                    assert_eq!(s.notes.text, "One ");
                    s.notes_focused = false;
                    s.noted = Some(Instant::now());
                    s.save_notes(ui);
                    s.arrived(ui, old);
                    assert_eq!(s.notes.text, "One ");
                })
                .unwrap();
        });
    }

    #[test]
    fn volume_actions_exclude_other_groups_and_filtered_chapters() {
        let chapters: Vec<_> = (1..=5)
            .map(|n| Chapter {
                id: ChapterId(n),
                finished: n == 3,
                scanlator: (n == 2).then(|| "Hidden".into()),
                volume: Some(if n == 5 { 1. } else { 2. }),
                ..Chapter::default()
            })
            .collect();
        let mut listing = Listing::default();
        for oldest_first in [false, true] {
            let look = Look {
                hidden: vec!["Hidden".into()],
                show: Show::Unread,
                oldest_first,
                ..Look::default()
            };
            listing.arrange(&chapters, &look, &mut Selection::default());
            assert_eq!(
                listing.volume_ids(&chapters, Some(2.), oldest_first),
                [ChapterId(4), ChapterId(1)]
            );
        }
    }

    #[test]
    fn changing_filters_keeps_only_visible_selection_and_resets_a_hidden_anchor() {
        let chapters: Vec<_> = (1..=4)
            .map(|n| Chapter {
                id: ChapterId(n),
                finished: n == 4,
                volume: Some(if n > 2 { 1. } else { 2. }),
                ..Chapter::default()
            })
            .collect();
        let mut listing = Listing::default();
        let mut selection = Selection::default();
        selection.toggle(ChapterId(1));
        selection.toggle(ChapterId(4));
        listing.arrange(
            &chapters,
            &Look {
                show: Show::Unread,
                oldest_first: true,
                ..Look::default()
            },
            &mut selection,
        );
        assert_eq!(listing.order, [ChapterId(3), ChapterId(2), ChapterId(1)]);
        assert_eq!(selection.len(), 1);
        assert!(selection.has(ChapterId(1)));
        selection.extend(&listing.order, 0, false);
        selection.extend(&listing.order, 1, false);
        assert_eq!(
            selection.list(listing.order.iter().copied()),
            [ChapterId(3), ChapterId(2)]
        );
        listing.arrange(&chapters, &Look::default(), &mut selection);
        assert_eq!(selection.list(listing.order), [ChapterId(2), ChapterId(3)]);
    }
}
