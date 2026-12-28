//! One source: what it lists, its search and its filters, in a wall without an end.
mod sets;

use super::{
    Ctx,
    library::{act, assign, plan::Selection, tiles},
    online::{
        barrier, barrier_page, faces,
        form::{At, Form},
        health, remember,
        web::{Check, Preferences, trouble, ways_out},
    },
};
use crate::{
    Route, Ui,
    kit::*,
    overlay::{self, Item},
    state::Screen,
};
use rune::{Key, KeyEvent, TextEdit};
use std::{
    cell::Cell,
    collections::HashSet,
    sync::{Mutex, PoisonError},
};
use sumiya_core::{
    CancellationToken, Ctl, Error, ErrorKind, Event, Feed, FieldValue, MangaId, MangaSummary,
    Priority, SourceId, SourceInfo,
};
use sumiya_i18n::{language_name, number, relative, t, t_args};
use sumiya_services::{Change, online::FilterSet};

const PANEL: f32 = 300.;
const DOCK: f32 = 900.;
/// Pages in a row without a title not seen yet, after which the source is at its end.
const REPEATS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Popular,
    Latest,
    /// Words, filters or both.
    Search,
}

pub struct SourceScreen {
    ctx: Ctx,
    id: SourceId,
    about: Option<SourceInfo>,
    meeting: u64,
    /// Turned off, not uninstalled. No requests until it is turned back on.
    inactive: Option<SourceInfo>,
    /// The other sources of the same extension: other languages, as a rule.
    siblings: Vec<SourceInfo>,
    kind: Kind,
    query: TextEdit,
    /// What the titles on show answer.
    asked_for: String,
    applied: Vec<(String, FieldValue)>,
    form: Option<Form>,
    form_failed: Option<Error>,
    form_request: Option<CancellationToken>,
    /// Applied filters and unfinished edits, while the extension describes its new controls.
    restore: Option<(FilterSet, FilterSet)>,
    reload: bool,
    panel: bool,
    sets: Vec<FilterSet>,
    titles: Vec<MangaSummary>,
    seen: HashSet<MangaId>,
    /// Titles the library has, from here or from another source.
    kept: HashSet<MangaId>,
    pages: u32,
    more: bool,
    repeats: u8,
    busy: bool,
    /// The next page was requested while the network or runtime was unavailable.
    waiting: bool,
    failed: Option<Error>,
    /// The request under way; a new question ends it.
    request: CancellationToken,
    asked: u64,
    /// Counts the lists begun: each has a scroll position of its own.
    run: u64,
    selection: Selection,
    cursor: Option<usize>,
    cols: Cell<usize>,
    visible: Cell<(usize, usize)>,
    place: Place,
    stale: bool,
}

/// What the next page of a source starts with: a search made elsewhere.
static PRESET: Mutex<Option<(SourceId, String)>> = Mutex::new(None);
/// Open a source, asking it for something at once.
pub fn open(ui: &mut Ui, tx: &Tx, id: SourceId, query: &str) {
    if !query.is_empty() {
        *PRESET.lock().unwrap_or_else(PoisonError::into_inner) = Some((id, query.to_owned()));
    }
    if tx.mods().cmd {
        ui.open_tab(Route::Source(id), false)
    } else {
        ui.go(Route::Source(id))
    }
}

fn screen(ui: &mut Ui, f: impl FnOnce(&mut SourceScreen, &mut Ui)) {
    ui.with::<SourceScreen, _>(f);
}
const FORM: At = |ui| {
    ui.screen_mut::<SourceScreen>()
        .and_then(|s| s.form.as_mut())
};

impl SourceScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx, id: SourceId) -> Self {
        let preset = PRESET
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take_if(|(source, _)| *source == id);
        let query = preset.map(|(_, q)| q).unwrap_or_default();
        let mut s = Self {
            ctx,
            id,
            about: None,
            meeting: 0,
            inactive: None,
            siblings: Vec::new(),
            kind: if query.is_empty() {
                Kind::Popular
            } else {
                Kind::Search
            },
            query: TextEdit::new(query.as_str()),
            asked_for: query,
            applied: Vec::new(),
            form: None,
            form_failed: None,
            form_request: None,
            restore: None,
            reload: false,
            panel: false,
            sets: Vec::new(),
            titles: Vec::new(),
            seen: HashSet::new(),
            kept: HashSet::new(),
            pages: 0,
            more: true,
            repeats: 0,
            busy: true,
            waiting: false,
            failed: None,
            request: CancellationToken::new(),
            asked: 0,
            run: 0,
            selection: Selection::default(),
            cursor: None,
            cols: Cell::new(1),
            visible: Cell::new((0, 0)),
            place: Place::default(),
            stale: false,
        };
        s.meet(ui);
        s
    }
    /// Learn who this source is; ask it for titles the first time.
    fn meet(&mut self, ui: &mut Ui) {
        self.meeting += 1;
        let (meeting, opening) = (self.meeting, self.about.is_none());
        let app = ui.app.clone();
        let (page, id) = (self.ctx.page, self.id);
        let work = async move {
            let all = app.sources().await?;
            let about = all.iter().find(|a| a.id == id).cloned();
            // The gateway lists only enabled sources. A disabled one still has a
            // page in the list of sources, and the reader can turn it back on.
            let Some(source) = &about else {
                let extensions = app.extensions().clone();
                let inactive = app.query(move |_| extensions.source(id)).await?;
                return Ok((None, Vec::new(), None, Some(inactive)));
            };
            let siblings = all
                .into_iter()
                .filter(|a| a.package == source.package)
                .collect();
            // Health updates are independent of edits to the saved filters.
            let sets = if opening {
                Some(app.filter_sets(id).await?)
            } else {
                None
            };
            Ok((about, siblings, sets, None))
        };
        ui.work(
            &self.ctx.scope,
            work,
            move |ui, result: sumiya_core::Result<_>, _| {
                ui.with_page::<Self, _>(page, |s, ui| {
                    if meeting != s.meeting {
                        return;
                    }
                    let (about, siblings, sets, inactive) = match result {
                        Ok(data) => data,
                        Err(e) if !opening && e.kind() != ErrorKind::NotFound => {
                            return ui.report(&e);
                        }
                        Err(e) => {
                            s.unavailable(None);
                            s.failed = Some(e);
                            return;
                        }
                    };
                    let Some(about) = about else {
                        s.unavailable(inactive);
                        return;
                    };
                    // A change of favourite, order or health leaves the list in place.
                    s.reload |= s.about.as_ref().is_none_or(|old| {
                        old.version != about.version || old.package != about.package
                    });
                    s.inactive = None;
                    s.siblings = siblings;
                    if let Some(sets) = sets {
                        s.sets = sets;
                        if s.siblings.len() > 1 {
                            remember(ui, about.package.clone(), id);
                        }
                    }
                    s.about = Some(about);
                });
            },
        );
    }

    fn feed(&self) -> Feed {
        match self.kind {
            Kind::Popular => Feed::Popular,
            Kind::Latest => Feed::Latest,
            Kind::Search => Feed::Search {
                query: self.asked_for.clone(),
                filters: self.applied.clone(),
            },
        }
    }
    fn clear_list(&mut self) {
        self.request.cancel();
        self.titles.clear();
        self.seen.clear();
        self.kept.clear();
        self.pages = 0;
        self.more = true;
        self.repeats = 0;
        self.busy = false;
        self.waiting = false;
        self.visible.set((0, 0));
        self.failed = None;
        self.cursor = None;
        self.selection.clear();
        self.run += 1;
        self.place = Place::default();
    }
    /// Begin a list from its first page.
    fn start(&mut self, ui: &mut Ui) {
        self.clear_list();
        if self.restore.is_some() {
            self.busy = true;
            if self.form_request.is_none() && self.about.is_some() {
                self.load_form(ui);
            }
        } else {
            self.next(ui);
        }
    }
    fn next(&mut self, ui: &mut Ui) {
        let Some(about) = self.about.as_ref().filter(|_| !self.busy && self.more) else {
            return;
        };
        self.waiting = barrier(ui).is_some();
        if self.waiting {
            return;
        }
        let about = about.clone();
        self.busy = true;
        self.failed = None;
        self.asked += 1;
        self.request = self.ctx.scope.child_token();
        let (asked, page, number) = (self.asked, self.ctx.page, self.pages + 1);
        let (app, feed) = (ui.app.clone(), self.feed());
        let ctl = Ctl::new(Priority::Visible).cancel_with(self.request.clone());
        ui.work(
            &self.request.clone(),
            async move { app.browse(about, &feed, number, &ctl).await },
            move |ui, result, tx| {
                ui.with_page::<Self, _>(page, |s, ui| {
                    if s.asked != asked || s.request.is_cancelled() {
                        return;
                    }
                    s.busy = false;
                    match result {
                        Ok(found) => {
                            s.pages = number;
                            let before = s.titles.len();
                            s.kept.extend(found.kept);
                            for m in found.titles {
                                if s.seen.insert(m.id) {
                                    s.titles.push(m);
                                }
                            }
                            s.repeats = if s.titles.len() == before {
                                s.repeats + 1
                            } else {
                                0
                            };
                            s.more = found.more && s.repeats < REPEATS;
                            // A tall window may want more than one page.
                            s.reach(ui);
                        }
                        Err(e) => s.failed = Some(e),
                    }
                    tx.request_poll();
                });
            },
        );
    }
    /// Ask for the next page before the reader gets to the end.
    fn reach(&mut self, ui: &mut Ui) {
        let ahead = self.cols.get() * 3;
        if self.failed.is_none() && self.visible.get().1 + ahead >= self.titles.len() {
            self.next(ui);
        }
    }
    fn show(&mut self, ui: &mut Ui, kind: Kind) {
        self.restore = None;
        self.kind = kind;
        if kind != Kind::Search {
            self.query = TextEdit::new("");
            self.asked_for.clear();
            self.applied.clear();
            if let Some(form) = &mut self.form {
                form.reset();
            }
        }
        self.start(ui);
    }
    /// Ask for the words in the field and the filters in the panel.
    fn search(&mut self, ui: &mut Ui) {
        self.asked_for = self.query.text.trim().to_owned();
        self.applied = self.form.as_ref().map(Form::changes).unwrap_or_default();
        if self.asked_for.is_empty() && self.applied.is_empty() {
            self.show(ui, Kind::Popular);
        } else {
            self.show(ui, Kind::Search);
        }
    }

    fn apply_filters(&mut self, ui: &mut Ui) {
        self.search(ui);
        // A floating panel would cover the results just requested.
        if room() < DOCK {
            self.panel = false;
        }
    }

    fn unavailable(&mut self, inactive: Option<SourceInfo>) {
        self.reload = false;
        self.about = None;
        self.inactive = inactive;
        self.panel = false;
        self.clear_form();
        self.clear_list();
    }
    fn clear_form(&mut self) {
        if let Some(request) = self.form_request.take() {
            request.cancel();
        }
        if let Some(form) = self.form.take()
            && (!self.applied.is_empty() || form.count() > 0)
        {
            let remember = |values: &[(String, FieldValue)]| {
                FilterSet::new(String::new(), String::new(), form.fields(), values)
            };
            self.restore = Some((remember(&self.applied), remember(&form.changes())));
        }
        self.applied.clear();
        self.form_failed = None;
    }
    fn open_panel(&mut self, ui: &mut Ui, on: bool) {
        self.panel = on;
        if on && self.form.is_none() && self.form_request.is_none() && self.about.is_some() {
            self.load_form(ui);
        }
    }
    fn load_form(&mut self, ui: &mut Ui) {
        self.form_failed = None;
        let (gateway, id, page) = (ui.app.gateway().clone(), self.id, self.ctx.page);
        let request = self.ctx.scope.child_token();
        self.form_request = Some(request.clone());
        let ctl = Ctl::new(Priority::Visible).cancel_with(request.clone());
        ui.work(
            &request.clone(),
            async move { gateway.filters(id, &ctl).await },
            move |ui, result, _| {
                if request.is_cancelled() {
                    return;
                }
                ui.with_page::<Self, _>(page, |s, ui| {
                    s.form_request = None;
                    let fields = match result {
                        Ok(fields) => fields,
                        Err(e) => {
                            if s.restore.is_some() {
                                s.busy = false;
                                s.failed = Some(e.clone());
                            }
                            s.form_failed = Some(e);
                            return;
                        }
                    };
                    let restart = s.restore.is_some();
                    let lost = s.set_form(fields);
                    if lost > 0 {
                        ui.overlays().toast(
                            sumiya_core::NoticeLevel::Warning,
                            t_args("filter-set-lost", &[("count", &lost.to_string())]),
                        );
                    }
                    if restart {
                        s.start(ui);
                    }
                });
            },
        );
    }
    fn set_form(&mut self, fields: Vec<sumiya_core::Field>) -> usize {
        let mut form = Form::new(fields);
        let mut lost = 0;
        if let Some((applied, draft)) = self.restore.take() {
            let (values, missing) = applied.apply(form.fields());
            lost = missing;
            for (key, value) in values {
                form.set(&key, value);
            }
            self.applied = form.changes();
            let (values, _) = draft.apply(form.fields());
            form.apply(&values);
            if self.kind == Kind::Search && self.asked_for.is_empty() && self.applied.is_empty() {
                self.kind = Kind::Popular;
            }
        }
        self.form = Some(form);
        lost
    }
    fn use_set(&mut self, ui: &mut Ui, i: usize) {
        let (Some(form), Some(set)) = (&mut self.form, self.sets.get(i)) else {
            return;
        };
        let (values, lost) = set.apply(form.fields());
        form.apply(&values);
        self.query = TextEdit::new(set.query.as_str());
        if lost > 0 {
            let text = t_args("filter-set-lost", &[("count", &lost.to_string())]);
            ui.overlays().toast(sumiya_core::NoticeLevel::Warning, text);
        }
        self.apply_filters(ui);
    }
    fn save_sets(&mut self, ui: &mut Ui, sets: Vec<FilterSet>) {
        self.sets = sets.clone();
        let (app, id) = (ui.app.clone(), self.id);
        ui.act(
            async move { app.save_filter_sets(id, sets).await },
            |_, (), _| {},
        );
    }

    /// Titles on show may have entered the library, or left it.
    fn refresh_marks(&mut self, ui: &mut Ui, only: Option<&[MangaId]>) {
        let ids: Vec<MangaId> = match only {
            Some(ids) => ids
                .iter()
                .copied()
                .filter(|id| self.seen.contains(id))
                .collect(),
            None => self.titles.iter().map(|m| m.id).collect(),
        };
        if ids.is_empty() {
            return;
        }
        let (app, page, run) = (ui.app.clone(), self.ctx.page, self.run);
        ui.work(
            &self.ctx.scope,
            async move { app.query(move |l| l.summaries_of(&ids)).await },
            move |ui, found, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    if s.run != run {
                        return;
                    }
                    let Ok(found) = found else { return };
                    let mut new: std::collections::HashMap<MangaId, MangaSummary> =
                        found.into_iter().map(|m| (m.id, m)).collect();
                    for m in &mut s.titles {
                        if let Some(next) = new.remove(&m.id) {
                            if next.favorite {
                                s.kept.insert(next.id);
                            } else if m.favorite {
                                s.kept.remove(&next.id);
                            }
                            *m = next;
                        }
                    }
                });
            },
        );
    }

    fn chosen(&self) -> Vec<MangaId> {
        self.selection.list(self.titles.iter().map(|m| m.id))
    }

    // ── Moving about ─────────────────────────────────────────────────────────────────
    fn go_to(&mut self, tx: &mut Tx, i: usize) {
        let cols = self.cols.get();
        self.cursor = Some(i);
        tx.scroll_into_view(format!("{cols}-{}", i / cols));
        if let Some(m) = self.titles.get(i) {
            tx.focus_when_shown(format!("found-{}", m.id), true);
        }
    }
    fn keys(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let n = self.titles.len();
        if n == 0 || e.mods.alt {
            return false;
        }
        let here = tx
            .focused()
            .and_then(|k| k.rsplit('/').next())
            .and_then(|k| k.strip_prefix("found-")?.parse().ok())
            .and_then(|id| self.titles.iter().position(|m| m.id == MangaId(id)));
        let id = here.map(|i| self.titles[i].id);
        let rows = ((self.visible.get().1 - self.visible.get().0) / self.cols.get())
            .saturating_sub(1)
            .max(1);
        let Some(to) = step(
            &e.key,
            here.or(self.cursor),
            self.visible.get().0.min(n - 1),
            n,
            self.cols.get(),
            rows,
        ) else {
            match &e.key {
                Key::Text(s) if s == " " => {
                    let Some(id) = id else { return false };
                    self.selection.toggle(id);
                }
                Key::Enter if e.mods.cmd => {
                    let Some(id) = id else { return false };
                    ui.open_tab(Route::Manga(id), false);
                }
                Key::Text(s) if s == "+" => {
                    let ids = if self.selection.is_empty() {
                        id.into_iter().collect()
                    } else {
                        self.chosen()
                    };
                    act::change(ui, ids, Change::Kept(true));
                    self.selection.clear();
                }
                _ => return false,
            }
            return true;
        };
        if e.mods.shift {
            let order: Vec<MangaId> = self.titles.iter().map(|m| m.id).collect();
            if let Some(id) = id.filter(|_| self.selection.is_empty()) {
                self.selection.toggle(id);
            }
            self.selection.extend(&order, to, false);
        }
        self.go_to(tx, to);
        true
    }

    // ── Drawing ──────────────────────────────────────────────────────────────────────
    fn cell(&self, ui: &Ui, i: usize, w: f32) -> El {
        let Some(m) = self.titles.get(i) else {
            return el();
        };
        let c = p();
        let id = m.id;
        let active = self.selection.is_active();
        let on = self.selection.has(id);
        let line = m.author.clone().unwrap_or_default();
        let mut face = faces::tile(
            ui,
            format!("found-{id}"),
            m,
            w,
            line,
            self.kept.contains(&id),
            active.then_some(on),
        );
        if active && frame().mobile {
            face = face
                .checked(on)
                .child(tick_mark(on.then_some(true)).absolute(w - 23., 7.).inert());
        } else if active || frame().hover {
            face = face.child(
                tick(format!("found-{id}-tick"), t("select"), on, move |ui, _| {
                    screen(ui, |s, _| s.selection.toggle(id))
                })
                .absolute(w - 27., 7.)
                .focusable(false)
                .fill(if on { c.accent } else { c.bg.alpha(0.82) })
                .group_opacity(if active { 1. } else { 0. }, 1.),
            );
        }
        tiles::ready(face, m)
            .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                let mods = tx.mods();
                screen(ui, |s, ui| {
                    s.cursor = Some(i);
                    if mods.shift {
                        let order: Vec<MangaId> = s.titles.iter().map(|m| m.id).collect();
                        s.selection.extend(&order, i, mods.cmd);
                    } else if mods.cmd || s.selection.is_active() {
                        s.selection.toggle(id);
                    } else if let Some(m) = s.titles.get(i).cloned() {
                        tiles::open(ui, &m);
                    }
                });
            })
            .on_middle_press(move |ui: &mut Ui| ui.open_tab(Route::Manga(id), false))
            .on_secondary_press(move |ui: &mut Ui, at, _| {
                screen(ui, |s, ui| {
                    let ids = if s.selection.has(id) {
                        s.chosen()
                    } else {
                        vec![id]
                    };
                    act::menu(ui, ids, (at.x, at.y), act::From::Anywhere);
                });
            })
    }
    /// What comes after the last title.
    fn foot(&self, about: &SourceInfo) -> El {
        let c = p();
        let line = row()
            .key("source-foot")
            .w_full()
            .min_h(76.)
            .center()
            .gap(12.)
            .live_region(rune::LiveRegion::Polite);
        if let Some(e) = &self.failed {
            return col().w_full().py(14.).child(note(
                "page-failed",
                &icons::WARNING,
                sumiya_i18n::error(e),
                Some(row().gap(8.).children(ways_out(e, about, false, |ui, _| {
                    screen(ui, |s, ui| s.next(ui))
                }))),
            ));
        }
        if self.busy {
            return line.child(spinner(18., c.accent_ink)).child(label(
                t("source-loading-more"),
                body(13., 480.),
                c.ink3,
            ));
        }
        if self.more {
            return line.child(
                button("load-more", t("sources-load-more"))
                    .on(|ui, _| screen(ui, |s, ui| s.next(ui))),
            );
        }
        line.child(label(
            t_args("source-end", &[("count", &self.titles.len().to_string())]),
            body(12.5, 460.),
            c.ink3,
        ))
    }
    fn body(&self, ui: &Ui, width: f32, g: f32) -> El {
        let place = |content: El| el().w_full().grow(1.).h_full().px(g).pb(24.).child(content);
        if let Some(source) = &self.inactive {
            let (id, package) = (self.id, source.package.clone());
            let mut ways = Vec::new();
            if !source.enabled {
                ways.push(
                    button("source-enable", t("sources-enable"))
                        .primary()
                        .glyph(&icons::PLAY)
                        .on(move |ui, _| {
                            let app = ui.app.clone();
                            let extensions = app.extensions().clone();
                            ui.act(
                                async move {
                                    app.query(move |_| extensions.set_source_enabled(id, true))
                                        .await
                                },
                                |_, (), _| {},
                            );
                        }),
                );
            }
            ways.push(
                button("to-extension", t("sources-to-extension"))
                    .glyph(&icons::EXTENSIONS)
                    .on(move |ui, _| super::extensions::show(ui, package.clone())),
            );
            let hint = if source.enabled {
                t("error-extension-disabled")
            } else {
                Cow::Borrowed("")
            };
            return place(empty(t("sources-off"), hint, ways, false));
        }
        if let Some(b) = barrier(ui).filter(|_| self.titles.is_empty()) {
            return place(barrier_page(ui, b));
        }
        let Some(about) = &self.about else {
            return match &self.failed {
                Some(e) => super::library::trouble(e, g, |ui, _| ui.go(Route::Sources)),
                None => self.ghosts(ui, width, g),
            };
        };
        if self.titles.is_empty() {
            if let Some(e) = &self.failed {
                return place(trouble(ui, e, about, |ui, _| {
                    screen(ui, |s, ui| s.start(ui))
                }));
            }
            if self.busy {
                return self.ghosts(ui, width, g);
            }
            return place(self.nothing(about));
        }
        let gap = dense(26., 20., 14.);
        let (cols, cell) = columns(width, faces::wanted_width(ui, width), gap);
        self.cols.set(cols);
        let height = tiles::cover_height(cell) + faces::caption_height();
        let run = self.run;
        let grid = wall(
            self.titles.len(),
            (cols, cell),
            height,
            gap,
            self.asked,
            |ui, i, w| ui.screen::<Self>().map_or_else(el, |s| s.cell(ui, i, w)),
            move |ui, range| {
                screen(ui, |s, ui| {
                    if s.run == run {
                        s.visible.set((range.start, range.end));
                        s.reach(ui);
                    }
                });
                false
            },
        )
        .role("list");
        let bottom = if self.selection.is_active() { 90. } else { 16. };
        scroller_at(
            format!("source-scroll-{}", self.run),
            &self.place,
            col()
                .w_full()
                .px(g)
                .pt(2.)
                .pb(bottom)
                .child(grid)
                .child(self.foot(about)),
        )
        .on_key(|ui: &mut Ui, e, tx| {
            ui.with::<Self, _>(|s, ui| s.keys(ui, e, tx))
                .unwrap_or(false)
        })
    }
    fn ghosts(&self, ui: &Ui, width: f32, g: f32) -> El {
        let gap = dense(26., 20., 14.);
        let (cols, cell) = columns(width, faces::wanted_width(ui, width), gap);
        let rows = (frame().h / (tiles::cover_height(cell) + faces::caption_height() + gap)).ceil()
            as usize;
        col()
            .key("ghosts")
            .w_full()
            .grow(1.)
            .min_h(0.)
            .px(g)
            .pt(2.)
            .gap(gap)
            .clip_rounded(0.)
            .a11y_hidden()
            .transition(transition(false))
            .enter_delay(0.15)
            .children((0..rows.max(1)).map(|_| {
                row()
                    .w_full()
                    .gap(gap)
                    .children((0..cols).map(|_| faces::ghost(cell)))
            }))
    }
    fn nothing(&self, about: &SourceInfo) -> El {
        if self.kind == Kind::Search {
            let mut ways = vec![
                button("search-clear", t("source-search-clear"))
                    .on(|ui, _| screen(ui, |s, ui| s.show(ui, Kind::Popular))),
            ];
            if !self.asked_for.is_empty() {
                let query = self.asked_for.clone();
                ways.push(
                    button("search-everywhere", t("search-everywhere"))
                        .glyph(&icons::EXPLORE)
                        .on(move |ui, _| ui.go(Route::Search(query.clone()))),
                );
            }
            return empty(t("empty-search"), t("empty-search-hint"), ways, false);
        }
        let mut ways = vec![
            button("retry", t("retry"))
                .glyph(&icons::REFRESH)
                .on(|ui, _| again(ui)),
        ];
        if about.configurable {
            let own = about.clone();
            ways.push(
                button("to-preferences", t("sources-preferences"))
                    .glyph(&icons::SETTINGS)
                    .on(move |ui, _| Preferences::open(ui, own.clone())),
            );
        }
        empty(t("empty-source"), t("empty-source-hint"), ways, false)
    }

    fn sibling_name(about: &SourceInfo, sibling: &SourceInfo) -> String {
        if sibling.name == about.name {
            language_name(&sibling.language)
        } else {
            format!("{} · {}", sibling.name, language_name(&sibling.language))
        }
    }

    fn tools(&self, ui: &Ui) -> Vec<El> {
        let Some(about) = &self.about else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let id = about.id;
        if !frame().phone() && self.siblings.len() > 1 {
            let names = self
                .siblings
                .iter()
                .map(|s| Self::sibling_name(about, s).into())
                .collect();
            let ids: Vec<_> = self.siblings.iter().map(|s| s.id).collect();
            let now = ids.iter().position(|i| *i == id);
            let width = if room() < 700. { 130. } else { 180. };
            out.push(select(
                ui,
                "source-language",
                t("language"),
                names,
                now,
                width,
                move |ui, i| {
                    if ids[i] != id {
                        ui.replace(Route::Source(ids[i]));
                    }
                },
            ));
        }
        let (glyph, tip) = if about.favorite {
            (&icons::STAR_ON, "sources-unfavourite")
        } else {
            (&icons::STAR, "sources-favourite")
        };
        let on = about.favorite;
        out.push(tool_state(
            "source-favourite",
            glyph,
            t(tip),
            on,
            move |ui, _| {
                let extensions = ui.app.extensions().clone();
                let app = ui.app.clone();
                ui.act(
                    async move { app.query(move |_| extensions.set_favorite(id, !on)).await },
                    |_, (), _| {},
                );
            },
        ));
        if ui.window().overlays.is_open("source-more") {
            overlay::menu(ui, "source-more", Align::End, self.more(about));
        }
        out.push(tool("source-more", &icons::MORE, t("more"), |ui, _| {
            if frame().phone() {
                screen(ui, |s, ui| {
                    if let Some(about) = &s.about {
                        ui.overlays().context_menu(0., 0., s.more(about));
                    }
                });
            } else {
                ui.overlays().toggle("source-more")
            }
        }));
        out
    }

    fn more(&self, about: &SourceInfo) -> Vec<Item> {
        let (first, second, third) = (about.clone(), about.clone(), about.clone());
        let mut items = vec![
            Item::new("source-refresh", t("refresh"), |ui, _| again(ui))
                .glyph(&icons::REFRESH)
                .hint("F5"),
            Item::new(
                "source-preferences",
                t("sources-preferences"),
                move |ui, _| Preferences::open(ui, first.clone()),
            )
            .glyph(&icons::SETTINGS)
            .enabled(about.configurable),
            Item::new("source-check", t("sources-verify"), move |ui, _| {
                Check::open(ui, second.clone(), |ui, _| again(ui))
            })
            .glyph(&icons::GLOBE),
            Item::new("source-test", t("sources-diagnose"), move |ui, _| {
                super::sources::diagnose(ui, third.clone())
            })
            .glyph(&icons::PULSE),
            Item::rule(),
            Item::new("source-select", t("source-select-many"), |ui, _| {
                screen(ui, |s, _| s.selection.mode = true)
            })
            .glyph(&icons::SELECT),
        ];
        if frame().phone() && self.siblings.len() > 1 {
            let current = about.id;
            let choices = self
                .siblings
                .iter()
                .map(|s| {
                    let id = s.id;
                    Item::new(
                        format!("source-language-{id}"),
                        Self::sibling_name(about, s),
                        move |ui, _| {
                            if id != current {
                                ui.replace(Route::Source(id));
                            }
                        },
                    )
                    .checked(id == current)
                })
                .collect();
            items.insert(
                1,
                Item::sub("source-language", t("language"), choices).glyph(&icons::GLOBE),
            );
        }
        items
    }
    fn bar(&self) -> Vec<El> {
        if self.inactive.is_some() {
            return Vec::new();
        }
        let latest = self.about.as_ref().is_some_and(|a| a.latest);
        let narrow = room() < 640.;
        let mut out = Vec::new();
        let names: Vec<Cow<'static, str>> = if latest {
            vec![t("source-popular"), t("source-latest")]
        } else {
            vec![t("source-popular")]
        };
        let now = match self.kind {
            Kind::Popular => Some(0),
            Kind::Latest => Some(1),
            Kind::Search => None,
        };
        out.push(segmented("source-feed", &names, now, 96., |ui, i| {
            screen(ui, |s, ui| {
                s.show(ui, if i == 0 { Kind::Popular } else { Kind::Latest })
            });
        }));
        let hint = match &self.about {
            Some(a) => Cow::Owned(t_args("search-in-source", &[("source", &a.name)])),
            None => t("search"),
        };
        out.push(
            field(
                Field {
                    key: "source-search",
                    glyph: Some(&icons::SEARCH),
                    hint,
                    edit: &self.query,
                }
                .search(),
                |ui: &mut Ui| ui.edit::<Self>(|s| &mut s.query),
                |ui, _| {
                    // Emptying the field brings back what was there before the search.
                    screen(ui, |s, ui| {
                        if s.query.text.is_empty() && !s.asked_for.is_empty() {
                            s.search(ui);
                        }
                    });
                },
                |ui, _| screen(ui, |s, ui| s.search(ui)),
            )
            .min_w(if narrow { 150. } else { 220. })
            .max_w(460.),
        );
        let n = self.applied.len();
        if frame().mobile {
            out.push(tool_state(
                "source-filters",
                &icons::FILTER,
                t("filters"),
                self.panel || n > 0,
                |ui, _| screen(ui, |s, ui| s.open_panel(ui, !s.panel)),
            ));
            return out;
        }
        let face = button(
            "source-filters",
            if n > 0 {
                Cow::Owned(format!("{} · {}", t("filters"), number(n as f64)))
            } else {
                t("filters")
            },
        )
        .glyph(&icons::FILTER)
        .on(|ui, _| screen(ui, |s, ui| s.open_panel(ui, !s.panel)))
        .expanded(self.panel);
        out.push(if self.panel || n > 0 {
            face.fill(p().accent_soft)
        } else {
            face
        });
        out
    }

    fn filters(&self, ui: &Ui, width: f32) -> El {
        let c = p();
        let close = tool(
            "source-filters-close",
            &icons::CLOSE,
            t("close"),
            |ui, _| screen(ui, |s, _| s.panel = false),
        );
        let mut panel = col()
            .key("source-panel")
            .role("region")
            .label(t("sources-filters"))
            .w(width)
            .h_full()
            .fill(c.bg)
            .border_sides([0., 0., 0., 1.], c.line);
        let head = |first: El| {
            if frame().mobile {
                return if self
                    .form
                    .as_ref()
                    .is_some_and(|form| form.fields().len() > 16 && form.is_useful())
                {
                    row().w_full().px(16.).pb(8.).child(first)
                } else {
                    el()
                };
            }
            row()
                .w_full()
                .pl(16.)
                .pr(10.)
                .py(10.)
                .gap(6.)
                .center_y()
                .child(first)
                .child(close)
        };
        let Some(form) = &self.form else {
            let words = match &self.form_failed {
                Some(e) => col()
                    .padding(16.)
                    .gap(12.)
                    .child(
                        label(
                            sumiya_i18n::error(e),
                            body(13., 450.).lh((19. * frame().text).round()),
                            c.ink2,
                        )
                        .w_full()
                        .wrap(),
                    )
                    .child(
                        row().child(
                            button("filters-retry", t("retry"))
                                .on(|ui, _| screen(ui, |s, ui| s.open_panel(ui, true))),
                        ),
                    ),
                None => row()
                    .padding(16.)
                    .gap(10.)
                    .center_y()
                    .child(spinner(16., c.accent_ink))
                    .child(
                        label(
                            t("source-starting"),
                            body(13., 450.).lh((19. * frame().text).round()),
                            c.ink2,
                        )
                        .shrink()
                        .wrap(),
                    ),
            };
            return panel
                .child(head(
                    label(t("filters"), display(17., 620.), c.ink).grow(1.),
                ))
                .child(words);
        };
        if !form.is_useful() {
            return panel
                .child(head(
                    label(t("filters"), display(17., 620.), c.ink).grow(1.),
                ))
                .child(
                    el().padding(16.).child(
                        label(
                            t("sources-no-filters"),
                            body(13., 450.).lh((19. * frame().text).round()),
                            c.ink2,
                        )
                        .w_full()
                        .wrap(),
                    ),
                );
        }
        panel = panel.child(head(if form.fields().len() > 16 {
            field(
                Field {
                    key: "source-filter-search",
                    glyph: Some(&icons::SEARCH),
                    hint: t("filter-search"),
                    edit: &form.search,
                }
                .search(),
                |ui: &mut Ui| FORM(ui).map(|f| &mut f.search),
                |_, _| {},
                |_, _| {},
            )
        } else {
            label(t("filters"), display(17., 620.), c.ink).grow(1.)
        }));
        let pending = form.changes() != self.applied;
        let can_reset = form.count() > 0 || !self.applied.is_empty();
        let controls = col()
            .w_full()
            .children((!self.sets.is_empty()).then(|| self.kept_sets(form)))
            .child(form.panel(ui, "filter", FORM, |ui, _| screen(ui, Self::apply_filters)));
        panel.child(scroller("source-filter-list", controls)).child(
            row()
                .w_full()
                .padding(12.)
                .gap(8.)
                .center_y()
                .border_sides([1., 0., 0., 0.], c.line)
                .child(
                    button("filters-apply", t("apply"))
                        .tone(if pending { Tone::Primary } else { Tone::Plain })
                        .wide()
                        .on(|ui, _| screen(ui, Self::apply_filters))
                        .shrink(),
                )
                .child(
                    tool(
                        "filters-save",
                        &icons::BOOKMARK,
                        t("filter-set-save"),
                        sets::Name::open,
                    )
                    .disabled(form.count() == 0)
                    .opacity(if form.count() == 0 { 0.4 } else { 1. }),
                )
                .child(
                    tool("filters-reset", &icons::RESTORE, t("reset"), |ui, _| {
                        screen(ui, |s, ui| {
                            if let Some(form) = &mut s.form {
                                form.reset();
                            }
                            if !s.applied.is_empty() {
                                s.search(ui);
                            }
                        });
                    })
                    .disabled(!can_reset)
                    .opacity(if can_reset { 1. } else { 0.4 }),
                ),
        )
    }
    fn kept_sets(&self, form: &Form) -> El {
        let list = self.sets.iter().enumerate().map(|(i, set)| {
            let on = matches_set(set, form, &self.asked_for, &self.applied);
            chip(format!("set-{i}"), set.name.clone(), on, move |ui, _| {
                screen(ui, |s, ui| s.use_set(ui, i))
            })
            .on_secondary_press(move |ui: &mut Ui, at, _| {
                let items = vec![
                    Item::new("set-delete", t("delete"), move |ui, _| {
                        screen(ui, |s, ui| {
                            let mut sets = s.sets.clone();
                            if i < sets.len() {
                                sets.remove(i);
                                s.save_sets(ui, sets);
                            }
                        });
                    })
                    .glyph(&icons::TRASH)
                    .danger(),
                ];
                ui.overlays().context_menu(at.x, at.y, items);
            })
        });
        row()
            .key("filter-sets")
            .w_full()
            .px(16.)
            .pb(10.)
            .gaps(6., 6.)
            .flex_wrap()
            .children(list)
    }

    fn new_selection(&self) -> bool {
        self.titles
            .iter()
            .any(|m| !m.favorite && self.selection.has(m.id))
    }
    fn add_selected(ui: &mut Ui, tx: &mut Tx, category: bool) {
        let ids = ui.screen::<Self>().map(Self::chosen).unwrap_or_default();
        screen(ui, |s, _| s.selection.clear());
        if category {
            act::change(ui, ids.clone(), Change::Kept(true));
            assign::Assign::open(ui, tx, ids, assign::Kind::Category);
        } else {
            act::change(ui, ids, Change::Kept(true));
        }
    }
    fn bulk(&self, width: f32) -> El {
        let c = p();
        let n = self.selection.len();
        if frame().mobile {
            return selection_bar(
                n,
                |ui| screen(ui, |s, _| s.selection.clear()),
                |ui| screen(ui, |s, _| s.selection.all(s.titles.iter().map(|m| m.id))),
                |ui, _| {
                    let fresh = ui.screen::<Self>().is_some_and(Self::new_selection);
                    ui.overlays().context_menu(
                        0.,
                        0.,
                        vec![
                            Item::new("bulk-add", t("library-add"), |ui, tx| {
                                Self::add_selected(ui, tx, false)
                            })
                            .glyph(&icons::PLUS)
                            .enabled(fresh),
                            Item::new("bulk-add-to", t("source-add-to-category"), |ui, tx| {
                                Self::add_selected(ui, tx, true)
                            })
                            .glyph(&icons::LIBRARY),
                        ],
                    );
                },
            );
        }
        let fresh = self.new_selection();
        let mut bar = row()
            .key("bulk")
            .role("toolbar")
            .label(t_args("selected-count", &[("count", &n.to_string())]))
            .max_w(width - 24.)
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
                .shrink()
                .truncate()
                .pr(10.)
                .live_region(rune::LiveRegion::Polite),
            )
            .child(
                button("bulk-add", t("library-add"))
                    .primary()
                    .glyph(&icons::PLUS)
                    .disabled(!fresh)
                    .on(|ui, tx| Self::add_selected(ui, tx, false)),
            );
        let assign = |ui: &mut Ui, tx: &mut Tx| Self::add_selected(ui, tx, true);
        let title = t("source-add-to-category");
        bar = bar.child(if width > 620. * frame().text {
            button("bulk-add-to", title)
                .quiet()
                .glyph(&icons::LIBRARY)
                .disabled(n == 0)
                .on(assign)
        } else {
            tool("bulk-add-to", &icons::LIBRARY, title, assign)
                .disabled(n == 0)
                .opacity(if n == 0 { 0.45 } else { 1. })
        });
        row()
            .key("bulk-place")
            .pin(Some(0.), None, Some(0.), Some(20.))
            .justify_center()
            .transition(rise())
            .child(bar)
    }
}
fn matches_set(
    set: &FilterSet,
    form: &Form,
    query: &str,
    applied: &[(String, FieldValue)],
) -> bool {
    if applied.is_empty() || set.query != query || set.values.len() != applied.len() {
        return false;
    }
    let (mut values, lost) = set.apply(form.fields());
    // An extension update can reorder the same controls under different keys.
    values.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    lost == 0 && values == applied
}
/// Where a key leads in a wall of `n` cells. Nothing for keys that do not move.
fn step(
    key: &Key,
    at: Option<usize>,
    first: usize,
    n: usize,
    cols: usize,
    rows: usize,
) -> Option<usize> {
    let last = n.checked_sub(1)?;
    let move_by = |by: isize| {
        // The first key shows where the keyboard is; the next ones move.
        at.map_or(first, |i| {
            let to = i as isize + by;
            if to < 0 {
                i % cols
            } else if to as usize > last && by > 1 && i / cols < last / cols {
                last
            } else if to as usize > last {
                i
            } else {
                to as usize
            }
        })
    };
    let cols_ = cols as isize;
    Some(match key {
        Key::Left => at.map_or(first, |i| i.saturating_sub(1)),
        Key::Right => at.map_or(first, |i| (i + 1).min(last)),
        Key::Up => move_by(-cols_),
        Key::Down => move_by(cols_),
        Key::PageUp => move_by(-cols_ * rows as isize),
        Key::PageDown => move_by(cols_ * rows as isize),
        Key::Home => 0,
        Key::End => last,
        _ => return None,
    })
}
/// The same list, asked for again.
fn again(ui: &mut Ui) {
    screen(ui, |s, ui| {
        ui.app.extensions().forget_answers(Some(s.id));
        s.start(ui);
    });
}

impl Screen for SourceScreen {
    fn title(&self, _: &Ui) -> String {
        self.about
            .as_ref()
            .or(self.inactive.as_ref())
            .map_or_else(|| t("source").into_owned(), |a| a.name.clone())
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        if frame().mobile && self.panel {
            return Sheet::new(t("filters"), self.filters(ui, room()).shrink().min_h(0.))
                .back(|ui, _| screen(ui, |s, _| s.panel = false))
                .build();
        }
        let docked = self.panel && room() >= DOCK;
        let g = gutter(4000.);
        let wide = room() - if docked { PANEL } else { 0. };
        let width = (wide - 2. * g).floor();
        let mut main = col().key("source-main").w(wide).h_full().min_h(0.);
        if !self.titles.is_empty()
            && let Some(banner) = super::online::barrier_note(ui)
        {
            main = main.child(under_heading(el().w_full().px(g).pb(14.).child(banner)));
        }
        main = main.child(self.body(ui, width, g));
        if self.selection.is_active() {
            main = main.child(self.bulk(wide));
        }
        let mut content = row().w_full().grow(1.).shrink().min_h(0.).child(main);
        if self.panel {
            let panel = self.filters(ui, PANEL.min(room()));
            content = content.child(if docked {
                panel
            } else {
                panel
                    .pin(None, Some(0.), Some(0.), Some(0.))
                    .shadow(0., 40., p().shadow)
                    .transition(from_side())
            });
        }
        let mut sheet = Sheet::new(self.title(ui), content)
            .max(4000.)
            .busy(self.busy && self.pages > 0)
            .tools(self.tools(ui))
            .bar(self.bar());
        if let Some(about) = self.about.as_ref().filter(|_| room() >= 760.) {
            // How it is doing, beside its name.
            let mut state = row()
                .gap(7.)
                .center_y()
                .mr(6.)
                .child(health::dot(health::Verdict::of(&about.health)));
            state =
                state.child(label(health::line(&about.health), body(12., 480.), p().ink3).nowrap());
            if let Some(at) = about.health.last_success {
                state = state.help(t_args("sources-last-success", &[("date", &relative(at))]));
            }
            sheet.tools.insert(0, state);
        }
        sheet.build()
    }
    fn event(&mut self, ui: &mut Ui, event: &Event) {
        match event {
            Event::Library => self.stale = true,
            Event::Manga(ids) => self.refresh_marks(ui, Some(ids)),
            Event::Extensions => self.meet(ui),
            Event::SourceHealth(id) if *id == self.id => self.meet(ui),
            Event::SourcePreferences(id) if *id == self.id => self.reload = true,
            _ => {}
        }
    }
    fn takes_back(&self) -> bool {
        self.panel || self.selection.is_active()
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        if self.inactive.is_some() {
            return false;
        }
        let find = matches!(e.key, Key::Command('f')) && !e.mods.shift;
        if find || (!tx.text_focused() && matches!(&e.key, Key::Text(s) if s == "/")) {
            if self.panel && frame().mobile {
                self.panel = false;
                tx.focus_when_shown("source-search", true);
            } else {
                tx.focus("source-search", true);
                tx.select_all_text("source-search");
            }
            return true;
        }
        if tx.text_focused() {
            let here = tx.focused().is_some_and(|k| k.ends_with("source-search"));
            return match e.key {
                Key::Escape => {
                    tx.blur();
                    true
                }
                Key::Down if here && !self.titles.is_empty() => {
                    self.go_to(tx, 0);
                    true
                }
                _ => false,
            };
        }
        match e.key {
            Key::Function(5) => {
                ui.app.extensions().forget_answers(Some(self.id));
                self.start(ui);
            }
            Key::Escape if self.panel && (frame().mobile || !self.selection.is_active()) => {
                self.panel = false;
            }
            Key::Escape if self.selection.is_active() => self.selection.clear(),
            Key::Command('a') => self.selection.all(self.titles.iter().map(|m| m.id)),
            _ if tx.focused().is_none() => return self.keys(ui, e, tx),
            _ => return false,
        }
        true
    }
    fn tick(&mut self, ui: &mut Ui, _: &mut Tx) -> bool {
        if std::mem::take(&mut self.reload) && self.about.is_some() {
            self.clear_form();
            if self.panel && self.restore.is_none() {
                self.load_form(ui);
            }
            self.start(ui);
            return true;
        }
        if std::mem::take(&mut self.stale) {
            self.refresh_marks(ui, None);
        }
        if self.waiting && barrier(ui).is_none() {
            self.next(ui);
            return true;
        }
        false
    }
    fn shown(&mut self, ui: &mut Ui) {
        self.stale = true;
        if !self.reload && self.titles.is_empty() && !self.busy && self.failed.is_none() {
            self.next(ui);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(key: &str, title: &str) -> sumiya_core::Field {
        sumiya_core::Field {
            key: key.into(),
            title: title.into(),
            summary: None,
            control: sumiya_core::FieldControl::Toggle { value: false },
        }
    }

    fn with_source(test: impl FnOnce(&mut rune::Runtime<Ui>)) {
        use crate::screens::testing::until;

        crate::test_window(Route::Library, |window| {
            window.state.change(|s| s.network.offline = true);
            window.state.app.database().write(|tx| {
                tx.execute("INSERT INTO repo(id,url,fingerprint,validators,catalog) VALUES(1,'https://example.org','f','{}','{}')", [])?;
                tx.execute("INSERT INTO install(package,repo,version,hash,classes,sources) VALUES('pkg',1,1,'h','c','[]')", [])?;
                tx.execute("INSERT INTO source(id,package,name,language) VALUES(7,'pkg','Source','en')", [])?;
                Ok(())
            }).unwrap();
            window.state.replace(Route::Source(SourceId(7)));
            until(window, "source", |w| {
                w.state.screen::<SourceScreen>().unwrap().about.is_some()
            });
            test(window);
        });
    }

    #[test]
    fn starring_a_source_keeps_the_list_and_position_but_an_update_starts_over() {
        use crate::screens::testing::until;

        with_source(|window| {
            let app = window.state.app.clone();
            let id = SourceId(7);
            let titles: Vec<_> = (0..60)
                .map(|n| sumiya_core::SourceManga {
                    url: format!("/{n}"),
                    title: format!("Title {n}"),
                    ..Default::default()
                })
                .collect();
            let source = app.extensions().source(id).unwrap();
            let ids = app.library().upsert_listing(&source, &titles).unwrap();
            let first = ids[0];
            let summaries = app.library().summaries_of(&ids).unwrap();
            window.update(move |ui, _| {
                let s = ui.screen_mut::<SourceScreen>().unwrap();
                s.titles = summaries;
                s.seen.extend(ids);
                s.selection.toggle(first);
                s.more = false;
                s.waiting = false;
            });
            window.frame(1. / 60.);
            window.update(|ui, tx| {
                let s = ui.screen::<SourceScreen>().unwrap();
                tx.scroll_to_instant(format!("source-scroll-{}", s.run), 0., 240.);
            });
            until(window, "scrolled", |w| {
                w.state.screen::<SourceScreen>().unwrap().place.offset() > 0.
            });
            let offset = window
                .state
                .screen::<SourceScreen>()
                .unwrap()
                .place
                .offset();
            app.extensions().set_favorite(id, true).unwrap();
            until(window, "starred", |w| {
                w.state
                    .screen::<SourceScreen>()
                    .unwrap()
                    .about
                    .as_ref()
                    .is_some_and(|s| s.favorite)
            });
            let s = window.state.screen::<SourceScreen>().unwrap();
            assert_eq!(s.titles[0].id, first);
            assert!(s.selection.has(first));
            assert_eq!(s.place.offset(), offset);

            app.database()
                .write(|tx| {
                    tx.execute("UPDATE install SET version=2 WHERE package='pkg'", [])?;
                    Ok(())
                })
                .unwrap();
            app.exec().emit(Event::Extensions);
            until(window, "new version", |w| {
                w.state
                    .screen::<SourceScreen>()
                    .unwrap()
                    .about
                    .as_ref()
                    .is_some_and(|s| s.version == 2)
            });
            let s = window.state.screen::<SourceScreen>().unwrap();
            assert!(s.titles.is_empty());
            assert!(s.selection.is_empty());
            assert_eq!(s.place.offset(), 0.);
        });
    }

    #[test]
    fn updated_controls_keep_the_applied_filters_separate_from_unfinished_edits() {
        with_source(|window| {
            window
                .state
                .with::<SourceScreen, _>(|s, ui| {
                    s.kind = Kind::Search;
                    s.applied = vec![("a".into(), FieldValue::Toggle(true))];
                    let mut form = Form::new(vec![field("a", "One"), field("b", "Two")]);
                    form.set("b", FieldValue::Toggle(true));
                    s.form = Some(form);
                    s.event(ui, &Event::SourcePreferences(SourceId(9)));
                    s.tick(ui, &mut Tx::default());
                    assert!(s.form.is_some());
                    s.event(ui, &Event::SourcePreferences(s.id));
                    s.tick(ui, &mut Tx::default());
                    assert!(s.form.is_none());
                    s.set_form(vec![field("a", "Two"), field("b", "One")]);
                    assert_eq!(s.applied, [("b".into(), FieldValue::Toggle(true))]);
                    assert_eq!(
                        s.form.as_ref().unwrap().changes(),
                        [("a".into(), FieldValue::Toggle(true))]
                    );
                })
                .unwrap();
        });
    }

    #[test]
    fn saved_filter_highlight_tracks_words_and_remapped_fields() {
        let old = [field("a", "One"), field("b", "Two")];
        let applied = [
            ("a".into(), FieldValue::Toggle(true)),
            ("b".into(), FieldValue::Toggle(true)),
        ];
        let set = FilterSet::new("Named".into(), "Night".into(), &old, &applied);
        let form = Form::new(vec![field("a", "Two"), field("b", "One")]);
        assert!(matches_set(&set, &form, "Night", &applied));
        assert!(!matches_set(&set, &form, "Day", &applied));
        assert!(!matches_set(&set, &form, "Night", &applied[..1]));
    }
    #[test]
    fn keys_walk_a_wall() {
        let go = |key: Key, at| step(&key, at, 8, 23, 5, 2);
        assert_eq!(
            go(Key::Down, None),
            Some(8),
            "the first key only shows where one is"
        );
        assert_eq!(go(Key::Down, Some(3)), Some(8));
        assert_eq!(go(Key::Down, Some(19)), Some(22), "a short last row");
        assert_eq!(go(Key::Down, Some(21)), Some(21));
        assert_eq!(go(Key::Up, Some(3)), Some(3));
        assert_eq!(go(Key::PageDown, Some(1)), Some(11));
        assert_eq!(go(Key::PageUp, Some(12)), Some(2));
        assert_eq!(
            (go(Key::Home, Some(9)), go(Key::End, Some(9))),
            (Some(0), Some(22))
        );
        assert_eq!(
            (go(Key::Left, Some(0)), go(Key::Right, Some(22))),
            (Some(0), Some(22))
        );
        assert_eq!(go(Key::Enter, Some(1)), None);
        assert_eq!(step(&Key::Down, None, 0, 0, 5, 1), None);
    }
}
