//! One search over the library and every source. The library answers while one types, the
//! sources once asked; what they say is put together by work as it comes.
mod hints;
mod preview;
mod results;
mod status;

use super::{Ctx, online::barrier};
use crate::{Route, Ui, kit::*, state::Screen};
use hints::Hints;
use rune::{Key, KeyEvent, TextEdit};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};
use sumiya_core::{
    CancellationToken, Ctl, Error, Event, MangaId, MangaSummary, Priority, SourceId, SourceInfo,
    text::sort_key,
};
use sumiya_i18n::{t, t_args};
use sumiya_library::SearchResults;
use sumiya_metadata::{SourceState, SourceStatus};
use sumiya_services::online::{Answer, Footing, Peek, Wanted, Work};

/// Hits of each kind the library gives.
const OWN: usize = 60;
/// After this long without an answer a source is called slow.
const SLOW: Duration = Duration::from_secs(5);
const PANEL: f32 = 430.;
const FIELD: &str = "search-field-main";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Works,
    Chapters,
    /// Text recognised on pages.
    Pages,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sort {
    #[default]
    Relevance,
    Sources,
    Title,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    /// How each source is doing.
    Status,
    Preview,
}
/// Where a title of a source is told apart from all others.
type Address = (SourceId, String);

pub struct SearchScreen {
    ctx: Ctx,
    field: TextEdit,
    hints: Hints,
    /// The trimmed text the results belong to, and whether it was submitted.
    query: String,
    asked: bool,
    own: SearchResults,
    looking: bool,
    library: CancellationToken,
    works: Vec<Work>,
    statuses: Vec<SourceStatus>,
    /// A retry incorporates the previous answer. Run them in order, never in parallel.
    retries: VecDeque<SourceId>,
    sources: Vec<SourceInfo>,
    listing: CancellationToken,
    known: bool,
    kept_stale: bool,
    sources_stale: bool,
    footing: Option<Footing>,
    languages: Vec<String>,
    only_favourites: bool,
    only: Option<Vec<SourceId>>,
    kept_only: bool,
    sort: Sort,
    kind: Kind,
    /// Places in `works` on show, in order.
    shown: Vec<usize>,
    version: u64,
    search: CancellationToken,
    searching: bool,
    turn: u64,
    /// When each source was seen to start.
    since: HashMap<SourceId, Instant>,
    failed: Option<Error>,
    /// Identities given to titles found, for their covers and pages.
    met: HashMap<Address, MangaSummary>,
    meeting: HashMap<Address, Option<Error>>,
    details: CancellationToken,
    open: Option<u64>,
    /// The source chosen for the open work.
    chosen: HashMap<u64, Address>,
    peeks: HashMap<MangaId, Option<Result<Peek, Error>>>,
    whole_text: bool,
    /// Every source of the open work is listed.
    whole_choice: bool,
    side: Option<Side>,
    /// The reader has moved in the list: nothing may shift under them any more.
    settled: bool,
    place: Place,
}
fn screen(ui: &mut Ui, f: impl FnOnce(&mut SearchScreen, &mut Ui)) {
    ui.with::<SearchScreen, _>(f);
}
/// Resolve the current offers when the action runs, not when the row was drawn.
fn on_work(ui: &mut Ui, key: u64, f: impl FnOnce(&SearchScreen, &mut Ui, &Work)) {
    screen(ui, |s, ui| {
        if let Some(w) = s.work(key) {
            f(s, ui, w);
        }
    });
}

impl SearchScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx, text: &str) -> Self {
        let mut s = Self::blank(ctx, text, ui.settings().network.languages.clone());
        s.meet_sources(ui);
        if text.trim().is_empty() {
            s.hints.recent(ui, &s.ctx);
        } else {
            s.submit(ui);
        }
        s
    }
    fn blank(ctx: Ctx, text: &str, languages: Vec<String>) -> Self {
        Self {
            ctx,
            field: TextEdit::new(text),
            hints: Hints::default(),
            query: String::new(),
            asked: false,
            own: SearchResults::default(),
            looking: false,
            library: CancellationToken::new(),
            works: Vec::new(),
            statuses: Vec::new(),
            retries: VecDeque::new(),
            sources: Vec::new(),
            listing: CancellationToken::new(),
            known: false,
            kept_stale: false,
            sources_stale: false,
            footing: None,
            languages,
            only_favourites: false,
            only: None,
            kept_only: false,
            sort: Sort::default(),
            kind: Kind::default(),
            shown: Vec::new(),
            version: 0,
            search: CancellationToken::new(),
            searching: false,
            turn: 0,
            since: HashMap::new(),
            failed: None,
            met: HashMap::new(),
            meeting: HashMap::new(),
            details: CancellationToken::new(),
            open: None,
            chosen: HashMap::new(),
            peeks: HashMap::new(),
            whole_text: false,
            whole_choice: false,
            side: None,
            settled: false,
            place: Place::default(),
        }
    }
    fn meet_sources(&mut self, ui: &mut Ui) {
        self.listing.cancel();
        self.listing = self.ctx.scope.child_token();
        let request = self.listing.clone();
        let (app, page) = (ui.app.clone(), self.ctx.page);
        ui.work(
            &self.listing,
            async move {
                let sources = app.sources().await?;
                let footing = if sources.is_empty() {
                    Some(app.footing().await?)
                } else {
                    None
                };
                Ok((sources, footing))
            },
            move |ui, result: sumiya_core::Result<_>, _| {
                if request.is_cancelled() {
                    return;
                }
                ui.with_page::<Self, _>(page, |s, ui| {
                    s.known = true;
                    match result {
                        Ok((sources, footing)) => {
                            s.sources = sources;
                            s.footing = footing;
                        }
                        Err(e) => ui.report(&e),
                    }
                });
            },
        );
    }
    /// The sources a search would ask, with the filters as they are.
    fn wanted_sources(&self) -> impl Iterator<Item = &SourceInfo> {
        self.sources.iter().filter(|s| match &self.only {
            Some(only) => only.contains(&s.id),
            None => (s.favorite || !self.only_favourites) && self.speaks(&s.language),
        })
    }
    fn speaks(&self, language: &str) -> bool {
        // Count the same sources as GlobalSearch, including regional variants.
        let variant = |base: &str, code: &str| {
            code.as_bytes().get(base.len()) == Some(&b'-')
                && code[..base.len()].eq_ignore_ascii_case(base)
        };
        self.languages.is_empty()
            || ["all", "multi", "other", ""]
                .iter()
                .any(|l| l.eq_ignore_ascii_case(language))
            || self.languages.iter().any(|l| {
                l.eq_ignore_ascii_case(language) || variant(l, language) || variant(language, l)
            })
    }

    /// The text changed: the library answers at once.
    fn typed(&mut self, ui: &mut Ui) {
        let text = self.field.text.trim();
        if self.query == text {
            return;
        }
        self.hints.ask(ui, &self.ctx, text);
        if self.asked {
            ui.reroute(self.ctx.page, Route::Search(String::new()));
        }
        self.start(ui, false);
    }
    fn submit(&mut self, ui: &mut Ui) {
        if self.field.text.trim().is_empty() {
            return;
        }
        self.hints.close();
        self.start(ui, true);
        let (app, page, text) = (ui.app.clone(), self.ctx.page, self.query.clone());
        ui.reroute(page, Route::Search(text.clone()));
        ui.act(
            async move { app.query(move |library| library.record_search(&text)).await },
            move |ui, (), _| {
                ui.with_page::<Self, _>(page, |s, ui| s.hints.recent(ui, &s.ctx));
            },
        );
    }
    fn rescope(&mut self, ui: &mut Ui) {
        if self.asked {
            self.start(ui, true);
        }
    }
    fn start(&mut self, ui: &mut Ui, online: bool) {
        if self.begin(online) {
            self.look_at_home(ui);
        } else if self.searching && !self.looking {
            self.ask(ui, None);
        }
    }
    /// Reset the previous question. Return whether a library lookup is needed.
    /// Submitting the text just typed reuses its results or its pending lookup.
    fn begin(&mut self, online: bool) -> bool {
        let text = self.field.text.trim();
        let changed = self.query != text;
        let reload = changed || self.asked && !self.looking;
        if changed {
            text.clone_into(&mut self.query);
            self.side = None;
            self.kind = Kind::Works;
            self.details.cancel();
            self.details = self.ctx.scope.child_token();
            self.met.clear();
            self.meeting.clear();
            self.chosen.clear();
            self.peeks.clear();
        }
        self.search.cancel();
        self.turn += 1;
        self.asked = online;
        self.searching = online;
        self.statuses.clear();
        self.retries.clear();
        self.since.clear();
        self.failed = None;
        self.settled = false;
        self.open = None;
        self.place = Place::default();
        if self.side == Some(Side::Preview) {
            self.side = None;
        }
        if reload {
            self.library.cancel();
            self.looking = !self.query.is_empty();
            if changed {
                self.own = SearchResults::default();
            }
            self.works.clear();
            self.arrange();
        }
        reload && self.looking
    }
    fn look_at_home(&mut self, ui: &mut Ui) {
        self.library.cancel();
        self.library = self.ctx.scope.child_token();
        self.looking = true;
        let request = self.library.clone();
        let (app, page, text) = (ui.app.clone(), self.ctx.page, self.query.clone());
        let work = async move {
            let own = app.search_library(text.clone(), OWN).await?;
            let works = app.works_of(&text, &own.titles);
            Ok((own, works))
        };
        ui.work(
            &self.library,
            work,
            move |ui, result: sumiya_core::Result<_>, _| {
                if request.is_cancelled() {
                    return;
                }
                ui.with_page::<Self, _>(page, |s, ui| {
                    s.looking = false;
                    match result {
                        Ok((own, works)) => {
                            // Even an explicitly submitted search may be offline or
                            // have no sources. The library is a result in its own right.
                            s.own = own;
                            s.take(works);
                        }
                        Err(e) => ui.report(&e),
                    }
                    if s.searching {
                        s.ask(ui, None);
                    }
                });
            },
        );
    }
    fn ask(&mut self, ui: &mut Ui, again: Option<SourceId>) {
        if again.is_none() && (barrier(ui).is_some() || self.sources.is_empty() && self.known) {
            self.searching = false;
            if self.side == Some(Side::Status) {
                self.side = None;
            }
            return;
        }
        enum Ask {
            All(Wanted),
            Again(String, SourceId, Vec<Work>),
        }
        let query = self.query.clone();
        let ask = match again {
            Some(source) => {
                self.settled = true;
                self.since.insert(source, Instant::now());
                self.set_status(source, SourceState::Running);
                Ask::Again(query, source, self.works.clone())
            }
            None => Ask::All(Wanted {
                query,
                languages: self.languages.clone(),
                only_favourites: self.only_favourites,
                only: self.only.clone(),
            }),
        };
        let (app, desk, page) = (ui.app.clone(), ui.desk(), self.ctx.page);
        self.searching = true;
        self.search = self.ctx.scope.child_token();
        let ctl = Ctl::new(Priority::Visible).cancel_with(self.search.clone());
        let kept = self.own.titles.clone();
        let request = self.search.clone();
        let tell = move |answer: Answer| {
            let request = request.clone();
            desk.put(move |ui, _| {
                ui.with_page::<Self, _>(page, |s, ui| {
                    if s.answered(&request, again, answer) {
                        // A better source may now be first for the open work.
                        s.look_closer(ui);
                    }
                });
            });
        };
        let work = async move {
            match ask {
                Ask::All(wanted) => app.search_online(wanted, kept, tell, &ctl).await,
                Ask::Again(query, source, works) => {
                    app.search_again(query, source, works, kept, tell, &ctl)
                        .await
                }
            }
        };
        let request = self.search.clone();
        ui.work(&self.search, work, move |ui, result, _| {
            if request.is_cancelled() {
                return;
            }
            ui.with_page::<Self, _>(page, |s, ui| {
                s.ended(again, result);
                if let Some(next) = s.retries.pop_front() {
                    s.ask(ui, Some(next));
                }
            });
        });
    }
    fn set_status(&mut self, source: SourceId, state: SourceState) {
        if let Some(old) = self.statuses.iter_mut().find(|s| s.source == source) {
            old.state = state;
        }
    }
    fn ask_again(&mut self, ui: &mut Ui, source: SourceId) {
        if !self.statuses.iter().any(|s| {
            s.source == source && matches!(s.state, SourceState::Stopped | SourceState::Failed(_))
        }) {
            return;
        }
        if self.searching {
            self.retries.push_back(source);
            self.set_status(source, SourceState::Waiting);
        } else {
            self.ask(ui, Some(source));
        }
    }
    fn answered(
        &mut self,
        request: &CancellationToken,
        again: Option<SourceId>,
        answer: Answer,
    ) -> bool {
        // `tell` can already be on the desk when the search is stopped or replaced.
        if request.is_cancelled() {
            return false;
        }
        if let Some(source) = again {
            let Some(status) = answer.sources.into_iter().find(|s| s.source == source) else {
                return false;
            };
            if matches!(status.state, SourceState::Waiting | SourceState::Running) {
                return false;
            }
            self.set_status(source, status.state);
        } else {
            self.statuses = answer.sources;
            for s in &mut self.statuses {
                if self.retries.contains(&s.source) {
                    s.state = SourceState::Waiting;
                } else if s.state == SourceState::Running {
                    self.since.entry(s.source).or_insert_with(Instant::now);
                }
            }
        }
        self.take(answer.works);
        true
    }
    fn ended(&mut self, again: Option<SourceId>, result: sumiya_core::Result<()>) {
        self.searching = false;
        if let Some(source) = again {
            if let Some(s) = self.statuses.iter_mut().find(|s| s.source == source)
                && s.state == SourceState::Running
            {
                s.state = match result {
                    Err(e) if e.is_cancelled() => SourceState::Stopped,
                    Err(e) => SourceState::Failed(e),
                    Ok(()) => SourceState::Failed(missing_source()),
                };
            }
        } else if let Err(e) = result {
            for s in &mut self.statuses {
                if matches!(s.state, SourceState::Waiting | SourceState::Running)
                    && !self.retries.contains(&s.source)
                {
                    s.state = SourceState::Stopped;
                }
            }
            if !e.is_cancelled() {
                self.failed = Some(e);
            }
        }
        if self.statuses.is_empty() && self.side == Some(Side::Status) {
            self.side = None;
        }
    }
    fn stop(&mut self) {
        self.search.cancel();
        self.searching = false;
        self.retries.clear();
        for s in &mut self.statuses {
            if matches!(s.state, SourceState::Waiting | SourceState::Running) {
                s.state = SourceState::Stopped;
            }
        }
    }

    fn take(&mut self, works: Vec<Work>) {
        self.works = if self.settled || self.place.offset() > 8. {
            steady(&self.works, works)
        } else {
            works
        };
        self.arrange();
    }
    /// Decide which works are on show and in which order.
    fn arrange(&mut self) {
        let mut shown: Vec<usize> = (0..self.works.len())
            .filter(|i| !self.kept_only || self.works[*i].is_kept())
            .collect();
        match self.sort {
            Sort::Relevance => {}
            Sort::Sources => {
                shown.sort_by_cached_key(|i| std::cmp::Reverse(self.works[*i].sources()))
            }
            Sort::Title => shown.sort_by_cached_key(|i| sort_key(&self.works[*i].title)),
        }
        self.shown = shown;
        self.version += 1;
        if self.result_count() == 0 {
            self.kind = Kind::Works;
        }
        if self
            .open
            .is_some_and(|key| !self.shown.iter().any(|i| self.works[*i].key == key))
        {
            self.open = None;
            self.side = None;
        }
    }
    fn work(&self, key: u64) -> Option<&Work> {
        self.works.iter().find(|w| w.key == key)
    }

    /// Give the works on screen an identity, so that they have a cover.
    fn meet(&mut self, ui: &mut Ui, range: std::ops::Range<usize>) {
        let list: Vec<(SourceId, sumiya_core::SourceManga)> = self
            .shown
            .get(range.start.min(self.shown.len())..range.end.min(self.shown.len()))
            .into_iter()
            .flatten()
            .filter_map(|i| {
                let w = &self.works[*i];
                if !w.kept.is_empty() || w.offers.iter().any(|o| o.known.is_some()) {
                    return None;
                }
                let offer = w
                    .offers
                    .iter()
                    .find(|o| o.manga.cover.is_some())
                    .or_else(|| w.offers.first())?;
                Some((offer.source, offer.manga.clone()))
            })
            .collect();
        self.introduce(ui, list);
    }
    fn introduce(&mut self, ui: &mut Ui, mut list: Vec<(SourceId, sumiya_core::SourceManga)>) {
        let mut pending = Vec::new();
        list.retain(|(source, m)| {
            let at = (*source, m.url.clone());
            if self.met.contains_key(&at) || self.meeting.contains_key(&at) {
                return false;
            }
            self.meeting.insert(at.clone(), None);
            pending.push(at);
            true
        });
        if list.is_empty() {
            return;
        }
        let (app, page) = (ui.app.clone(), self.ctx.page);
        let request = self.details.clone();
        ui.work(
            &self.details,
            async move { app.identify(list).await },
            move |ui, result, _| {
                if request.is_cancelled() {
                    return;
                }
                ui.with_page::<Self, _>(page, |s, ui| {
                    let failure = match result {
                        Ok(found) => {
                            for (source, url, m) in found {
                                let at = (source, url);
                                s.meeting.remove(&at);
                                s.met.insert(at, m);
                            }
                            None
                        }
                        Err(e) => {
                            tracing::warn!("results without identity: {e:#}");
                            Some(e)
                        }
                    };
                    // A source removed since the search is omitted by `identify`.
                    for at in pending {
                        if let Some(state) = s.meeting.get_mut(&at) {
                            *state = Some(failure.clone().unwrap_or_else(missing_source));
                        }
                    }
                    s.look_closer(ui);
                });
            },
        );
    }

    // ── Moving about ─────────────────────────────────────────────────────────────────
    fn result_count(&self) -> usize {
        match self.kind {
            Kind::Works => self.shown.len(),
            Kind::Chapters => self.own.chapters.len(),
            Kind::Pages => self.own.pages.len(),
        }
    }
    fn result_key(&self, n: usize) -> String {
        match self.kind {
            Kind::Works => format!("work-{}", self.works[self.shown[n]].key),
            Kind::Chapters => format!("chapter-hit-{}", self.own.chapters[n].chapter),
            Kind::Pages => format!("page-hit-{n}"),
        }
    }
    fn result_at(&self, path: &str) -> Option<usize> {
        let key = path.rsplit('/').next()?;
        match self.kind {
            Kind::Works => {
                let id = key.strip_prefix("work-")?.parse::<u64>().ok()?;
                self.shown.iter().position(|i| self.works[*i].key == id)
            }
            Kind::Chapters => {
                let id = key
                    .strip_prefix("chapter-hit-")?
                    .parse::<sumiya_core::ChapterId>()
                    .ok()?;
                self.own.chapters.iter().position(|hit| hit.chapter == id)
            }
            Kind::Pages => key
                .strip_prefix("page-hit-")?
                .parse()
                .ok()
                .filter(|n| *n < self.own.pages.len()),
        }
    }
    fn enter_list(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        if self.result_count() == 0 {
            return false;
        }
        self.hints.close();
        self.go_to(ui, tx, 0);
        true
    }
    fn go_to(&mut self, ui: &mut Ui, tx: &mut Tx, n: usize) {
        let key = self.result_key(n);
        tx.scroll_into_view(key.clone());
        tx.focus_when_shown(key, true);
        if self.kind == Kind::Works {
            self.settled = true;
            // Beside the list the preview follows; over it, it would hide it.
            if self.side == Some(Side::Preview) && results::is_docked() {
                self.show_work(ui, self.works[self.shown[n]].key);
            }
        }
    }
    fn keys(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let count = self.result_count();
        if count == 0 || e.mods.alt {
            return false;
        }
        let here = tx.focused().and_then(|key| self.result_at(key));
        let last = count - 1;
        let to = match e.key {
            Key::Down => here.map_or(0, |n| (n + 1).min(last)),
            Key::Up => match here {
                Some(0) => {
                    tx.focus(FIELD, true);
                    return true;
                }
                Some(n) => n - 1,
                None => 0,
            },
            Key::PageDown => here.map_or(0, |n| (n + 6).min(last)),
            Key::PageUp => here.map_or(0, |n| n.saturating_sub(6)),
            Key::Home => 0,
            Key::End => last,
            Key::Enter if self.kind != Kind::Works => {
                let Some(n) = here else { return false };
                let (chapter, at) = if self.kind == Kind::Chapters {
                    (self.own.chapters[n].chapter, crate::At::Resume)
                } else {
                    let hit = &self.own.pages[n];
                    (hit.chapter, crate::At::Page(hit.page))
                };
                results::read_hit(ui, chapter, at, e.mods.cmd);
                return true;
            }
            _ => {
                let Some(n) = here.filter(|_| self.kind == Kind::Works) else {
                    return false;
                };
                let work = &self.works[self.shown[n]];
                match &e.key {
                    Key::Enter => self.open_page(ui, work, e.mods.cmd),
                    Key::Right => self.show_work(ui, work.key),
                    Key::Text(s) if s == " " => self.show_work(ui, work.key),
                    Key::Text(s) if s == "+" => self.keep(ui, work),
                    _ => return false,
                }
                return true;
            }
        };
        self.go_to(ui, tx, to);
        true
    }
}
fn missing_source() -> Error {
    Error::new(sumiya_core::ErrorKind::NotFound, "the source is gone").key("error-source-missing")
}
/// New answers without moving what is already there: works keep their place, new ones go
/// to the end.
fn steady(before: &[Work], mut new: Vec<Work>) -> Vec<Work> {
    let mut order = HashMap::with_capacity(before.len());
    let mut kept = HashMap::new();
    for (i, old) in before.iter().enumerate() {
        order.insert(old.key, i);
        for m in &old.kept {
            kept.insert(m.id, i);
        }
    }
    // A title of the library alone may since have been found online too.
    new.sort_by_cached_key(|w| {
        order
            .get(&w.key)
            .copied()
            .into_iter()
            .chain(w.kept.iter().filter_map(|m| kept.get(&m.id).copied()))
            .min()
            .unwrap_or(usize::MAX)
    });
    new
}

impl Screen for SearchScreen {
    fn title(&self, _: &Ui) -> String {
        if self.asked {
            t_args("search-of", &[("text", &self.query)])
        } else {
            t("nav-search").into_owned()
        }
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        self.page(ui)
    }
    fn event(&mut self, ui: &mut Ui, event: &Event) {
        match event {
            Event::Settings
                if is_mobile()
                    && (ui.settings().privacy.incognito
                        || !ui.settings().privacy.search_history) =>
            {
                self.hints.close()
            }
            Event::Library => self.kept_stale = true,
            Event::Extensions => self.sources_stale = true,
            _ => {}
        }
    }
    fn takes_back(&self) -> bool {
        self.side.is_some()
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let find = matches!(e.key, Key::Command('f')) && !e.mods.shift;
        if find || (!tx.text_focused() && matches!(&e.key, Key::Text(s) if s == "/")) {
            if frame().mobile && self.side.take().is_some() {
                self.open = None;
                tx.focus_when_shown(FIELD, true);
            } else {
                tx.focus(FIELD, true);
                tx.select_all_text(FIELD);
            }
            return true;
        }
        if tx.text_focused() {
            return false;
        }
        if e.key == Key::Escape {
            if self.side.is_some() {
                self.side = None;
                self.open = None;
                return true;
            }
            if frame().mobile {
                return false;
            }
            tx.focus(FIELD, true);
            return true;
        }
        tx.focused().is_none() && self.keys(ui, e, tx)
    }
    fn tick(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        if std::mem::take(&mut self.kept_stale) {
            self.refresh_kept(ui);
        }
        if std::mem::take(&mut self.sources_stale) {
            self.meet_sources(ui);
        }
        // A source turns slow while nothing else happens.
        if self.searching {
            let next = self
                .statuses
                .iter()
                .filter(|s| s.state == SourceState::Running)
                .filter_map(|s| SLOW.checked_sub(self.since.get(&s.source)?.elapsed()))
                .min();
            if let Some(next) = next {
                tx.wake_after(next + Duration::from_millis(20));
            }
        }
        false
    }
    fn shown(&mut self, ui: &mut Ui) {
        self.kept_stale = false;
        if self.query.is_empty() {
            self.hints.recent(ui, &self.ctx);
        } else {
            self.refresh_kept(ui);
        }
    }
}

impl SearchScreen {
    /// Titles entered the library or left it: the marks follow, the list stays.
    fn refresh_kept(&mut self, ui: &mut Ui) {
        if self.query.is_empty() {
            return;
        }
        if !self.asked || self.looking || !self.searching && self.statuses.is_empty() {
            self.look_at_home(ui);
            return;
        }
        if self.works.is_empty() {
            return;
        }
        self.library.cancel();
        self.library = self.ctx.scope.child_token();
        let request = self.library.clone();
        let text = self.query.clone();
        let ids: Vec<MangaId> = self
            .works
            .iter()
            .flat_map(|w| {
                w.offers
                    .iter()
                    .filter_map(|o| Some(o.known.as_ref()?.id))
                    .chain(w.kept.iter().map(|m| m.id))
            })
            .chain(self.met.values().map(|m| m.id))
            .collect();
        let (app, page) = (ui.app.clone(), self.ctx.page);
        let work = async move {
            let now = app.query(move |library| library.summaries_of(&ids)).await?;
            Ok((now, app.search_library(text, OWN).await?))
        };
        ui.work(
            &self.library,
            work,
            move |ui, result: sumiya_core::Result<_>, _| {
                if request.is_cancelled() {
                    return;
                }
                ui.with_page::<Self, _>(page, |s, _| {
                    let Ok((now, own)) = result else { return };
                    let now: HashMap<MangaId, MangaSummary> =
                        now.into_iter().map(|m| (m.id, m)).collect();
                    for m in s.met.values_mut() {
                        if let Some(new) = now.get(&m.id) {
                            m.clone_from(new);
                        }
                    }
                    for w in &mut s.works {
                        for o in &mut w.offers {
                            // Met during this search, so not known when it was asked.
                            if o.known.is_none()
                                && let Some(m) = s.met.get(&(o.source, o.manga.url.clone()))
                            {
                                o.known = Some(known_of(m));
                            } else if let Some(k) = &mut o.known
                                && let Some(m) = now.get(&k.id)
                            {
                                *k = known_of(m);
                            }
                        }
                        w.kept.retain_mut(|m| match now.get(&m.id) {
                            Some(new) if new.favorite => {
                                m.clone_from(new);
                                true
                            }
                            Some(_) => false,
                            None => true,
                        });
                    }
                    s.works
                        .retain(|w| !w.offers.is_empty() || !w.kept.is_empty());
                    s.own = own;
                    s.arrange();
                });
            },
        );
    }
}
fn known_of(m: &MangaSummary) -> sumiya_services::online::Known {
    sumiya_services::online::Known {
        id: m.id,
        revision: m.cover_revision,
        favorite: m.favorite,
        chapters: m.counts.total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(key: u64, kept: &[i64]) -> Work {
        Work {
            key,
            title: format!("Work {key}"),
            author: None,
            editions: Vec::new(),
            offers: Vec::new(),
            kept: kept
                .iter()
                .map(|id| MangaSummary {
                    id: MangaId(*id),
                    favorite: true,
                    ..MangaSummary::default()
                })
                .collect(),
            found_as: None,
            languages: Vec::new(),
        }
    }
    fn keys(list: &[Work]) -> Vec<u64> {
        list.iter().map(|w| w.key).collect()
    }

    fn searching() -> SearchScreen {
        let ctx = Ctx {
            page: 1,
            scope: CancellationToken::new(),
        };
        let mut s = SearchScreen::blank(ctx, "Garden", Vec::new());
        s.query = "Garden".into();
        s.asked = true;
        s.searching = true;
        s
    }
    fn answer(key: u64) -> Answer {
        Answer {
            works: vec![work(key, &[])],
            sources: vec![SourceStatus {
                source: SourceId(7),
                name: "Books".into(),
                language: "en".into(),
                state: SourceState::Running,
            }],
            finished: false,
        }
    }

    #[test]
    fn a_queued_answer_cannot_reopen_a_stopped_or_edited_search() {
        let mut s = searching();
        let request = s.search.clone();
        assert!(s.answered(&request, None, answer(1)));
        s.stop();
        assert!(!s.answered(&request, None, answer(2)));
        assert_eq!(keys(&s.works), [1]);
        assert_eq!(s.statuses[0].state, SourceState::Stopped);

        let mut s = searching();
        let request = s.search.clone();
        s.answered(&request, None, answer(1));
        s.open = Some(1);
        s.side = Some(Side::Preview);
        s.field = TextEdit::new("Paper");
        assert!(s.begin(false));
        s.answered(&request, None, answer(2));
        assert!(s.works.is_empty() && s.statuses.is_empty() && s.side.is_none());
        s.field = TextEdit::new("Garden");
        assert!(s.begin(false));
        assert!(!s.asked, "typing the old text must not submit it");
        assert!(
            !s.begin(true),
            "Return should join the pending library lookup"
        );
    }

    #[test]
    fn retry_without_an_answer_settles_and_keeps_the_other_results() {
        for failure in [
            None,
            Some(Error::new(sumiya_core::ErrorKind::Network, "down")),
        ] {
            let mut s = searching();
            let request = s.search.clone();
            s.answered(&request, None, answer(1));
            let source = Some(SourceId(7));
            assert!(!s.answered(&request, source, answer(2)));
            assert!(!s.answered(&request, source, Answer::default()));
            let expected = failure.clone().unwrap_or_else(missing_source);
            s.ended(source, failure.map_or(Ok(()), Err));
            assert!(!s.searching);
            assert_eq!(keys(&s.works), [1]);
            assert_eq!(s.statuses[0].state, SourceState::Failed(expected));
        }
    }

    #[test]
    fn a_search_error_releases_running_sources_without_losing_queued_retries() {
        let mut s = searching();
        let request = s.search.clone();
        let mut update = answer(1);
        update.sources.push(SourceStatus {
            source: SourceId(8),
            state: SourceState::Failed(missing_source()),
            ..update.sources[0].clone()
        });
        s.retries.push_back(SourceId(8));
        s.answered(&request, None, update);
        s.ended(
            None,
            Err(Error::new(sumiya_core::ErrorKind::Network, "down")),
        );
        assert_eq!(s.statuses[0].state, SourceState::Stopped);
        assert_eq!(s.statuses[1].state, SourceState::Waiting);
        s.stop();
        assert_eq!(s.statuses[1].state, SourceState::Stopped);
        assert!(s.retries.is_empty());
    }

    #[test]
    fn arrows_target_the_visible_kind_even_without_a_matching_work() {
        let mut s = searching();
        let chapter = sumiya_core::ChapterId(42);
        s.own.chapters.push(sumiya_library::ChapterHit {
            chapter,
            manga: MangaId(5),
            title: "Series".into(),
            chapter_title: "Garden".into(),
            finished: false,
            offline: false,
            cover_revision: 0,
        });
        s.own.pages.push(sumiya_library::PageHit {
            chapter,
            manga: MangaId(5),
            title: "Series".into(),
            chapter_title: "Garden".into(),
            page: 3,
            snippet: "Garden".into(),
            marks: Vec::new(),
        });
        s.kind = Kind::Chapters;
        assert_eq!(s.result_count(), 1);
        assert_eq!(s.result_key(0), "chapter-hit-42");
        assert_eq!(s.result_at("rows/chapter-hit-42"), Some(0));
        s.kind = Kind::Pages;
        assert_eq!(s.result_key(0), "page-hit-0");
        assert_eq!(s.result_at("rows/page-hit-0"), Some(0));
        assert_eq!(s.result_at("rows/chapter-hit-42"), None);
        s.own.pages.clear();
        s.take(vec![work(9, &[])]);
        assert_eq!(s.result_key(0), "work-9");
    }

    #[test]
    fn language_filter_counts_regional_sources_and_multilingual_ones() {
        let mut s = searching();
        s.languages = vec!["en".into(), "pt-BR".into()];
        assert!(s.speaks("EN-us") && s.speaks("pt") && s.speaks("Multi"));
        assert!(!s.speaks("pt-PT") && !s.speaks("eng"));
    }

    #[test]
    fn nothing_moves_under_the_reader() {
        let before = [work(1, &[]), work(2, &[7]), work(3, &[])];
        // Two new ones that would be better answers, one gone, and the title of the
        // library now found by a source.
        let after = steady(
            &before,
            vec![work(9, &[]), work(3, &[]), work(8, &[7]), work(4, &[])],
        );
        assert_eq!(keys(&after), [8, 3, 9, 4]);
        assert_eq!(keys(&steady(&[], vec![work(5, &[]), work(6, &[])])), [5, 6]);
    }
}
