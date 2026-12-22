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
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use sumiya_core::{
    CancellationToken, Ctl, Error, Event, MangaId, MangaSummary, Priority, SourceId, SourceInfo,
    text::sort_key,
};
use sumiya_i18n::{t, t_args};
use sumiya_library::SearchResults;
use sumiya_metadata::SourceState;
use sumiya_services::online::{Answer, Peek, Wanted, Work};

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
    /// What the sources were asked last.
    asked: Option<String>,
    /// What the library says about the text in the field.
    own: SearchResults,
    own_asked: u64,
    works: Vec<Work>,
    answer: Answer,
    sources: Vec<SourceInfo>,
    known: bool,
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
    meeting: HashSet<Address>,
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

impl SearchScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx, text: &str) -> Self {
        let mut s = Self {
            ctx,
            field: TextEdit::new(text),
            hints: Hints::default(),
            asked: None,
            own: SearchResults::default(),
            own_asked: 0,
            works: Vec::new(),
            answer: Answer::default(),
            sources: Vec::new(),
            known: false,
            languages: ui.settings().network.languages.clone(),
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
            meeting: HashSet::new(),
            open: None,
            chosen: HashMap::new(),
            peeks: HashMap::new(),
            whole_text: false,
            whole_choice: false,
            side: None,
            settled: false,
            place: Place::default(),
        };
        s.meet_sources(ui);
        s.hints.recent(ui, &s.ctx);
        if !text.trim().is_empty() {
            s.submit(ui);
        }
        s
    }
    fn text(&self) -> String {
        self.field.text.trim().to_owned()
    }
    /// The answers on show are those of the sources, not only of the library.
    fn is_asked(&self) -> bool {
        self.asked.as_deref() == Some(self.field.text.trim())
    }
    fn meet_sources(&mut self, ui: &mut Ui) {
        let (app, page) = (ui.app.clone(), self.ctx.page);
        ui.work(
            &self.ctx.scope,
            async move { app.sources().await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, ui| {
                    s.known = true;
                    match result {
                        Ok(list) => s.sources = list,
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
        self.languages.is_empty()
            || matches!(language, "all" | "multi" | "other" | "")
            || self.languages.iter().any(|l| l == language)
    }

    /// The text changed: the library answers at once.
    fn typed(&mut self, ui: &mut Ui) {
        self.hints.ask(ui, &self.ctx, &self.text());
        if !self.is_asked() {
            self.search.cancel();
            self.searching = false;
            self.kind = Kind::Works;
        }
        self.look_at_home(ui);
    }
    fn look_at_home(&mut self, ui: &mut Ui) {
        self.own_asked += 1;
        let (turn, text) = (self.own_asked, self.text());
        if text.is_empty() {
            self.own = SearchResults::default();
            self.works.clear();
            self.answer = Answer::default();
            self.asked = None;
            self.open = None;
            self.side = None;
            self.arrange();
            return;
        }
        let (app, page) = (ui.app.clone(), self.ctx.page);
        let asked = text.clone();
        let work = async move {
            let own = app.search_library(asked.clone(), OWN).await?;
            let works = app.works_of(&asked, &own.titles);
            Ok((own, works))
        };
        ui.work(
            &self.ctx.scope,
            work,
            move |ui, result: sumiya_core::Result<_>, _| {
                ui.with_page::<Self, _>(page, |s, ui| {
                    if s.own_asked != turn {
                        return;
                    }
                    match result {
                        Ok((own, works)) => {
                            s.own = own;
                            if !s.is_asked() {
                                s.answer = Answer::default();
                                s.settled = false;
                                s.take(works);
                            }
                            if s.searching && s.answer.sources.is_empty() {
                                s.ask(ui);
                            }
                        }
                        Err(e) => ui.report(&e),
                    }
                });
            },
        );
    }
    /// Ask everybody for what is in the field.
    fn submit(&mut self, ui: &mut Ui) {
        let text = self.text();
        if text.is_empty() {
            return;
        }
        self.hints.close();
        self.asked = Some(text.clone());
        ui.reroute(self.ctx.page, Route::Search(text.clone()));
        let app = ui.app.clone();
        ui.act(
            async move { app.query(move |library| library.record_search(&text)).await },
            |_, (), _| {},
        );
        self.begin();
        // The library first: its titles are what the others are compared with.
        self.look_at_home(ui);
    }
    fn begin(&mut self) {
        self.search.cancel();
        self.search = self.ctx.scope.child_token();
        self.turn += 1;
        self.searching = true;
        self.answer = Answer::default();
        self.since.clear();
        self.failed = None;
        self.settled = false;
        self.open = None;
        // Another question, another list: this one begins at its top.
        self.place = Place::default();
        if self.side == Some(Side::Preview) {
            self.side = None;
        }
    }
    fn ask(&mut self, ui: &mut Ui) {
        let Some(query) = self.asked.clone() else {
            return;
        };
        if barrier(ui).is_some() || self.sources.is_empty() && self.known {
            self.searching = false;
            return;
        }
        let wanted = Wanted {
            query,
            languages: self.languages.clone(),
            only_favourites: self.only_favourites,
            only: self.only.clone(),
        };
        let (app, desk, page, turn) = (ui.app.clone(), ui.desk(), self.ctx.page, self.turn);
        let ctl = Ctl::new(Priority::Visible).cancel_with(self.search.clone());
        let kept = self.own.titles.clone();
        let tell = move |answer: Answer| {
            desk.put(move |ui, _| {
                ui.with_page::<Self, _>(page, |s, _| s.answered(turn, answer));
            });
        };
        ui.work(
            &self.search.clone(),
            async move { app.search_online(wanted, kept, tell, &ctl).await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, _| s.ended(turn, result));
            },
        );
    }
    /// Ask one source again, keeping what the others said.
    fn ask_again(&mut self, ui: &mut Ui, source: SourceId) {
        let Some(query) = self.asked.clone() else {
            return;
        };
        let before = self.answer.clone();
        if let Some(state) = self.answer.sources.iter_mut().find(|s| s.source == source) {
            state.state = SourceState::Running;
        }
        self.since.insert(source, Instant::now());
        self.settled = true;
        let (app, desk, page, turn) = (ui.app.clone(), ui.desk(), self.ctx.page, self.turn);
        let ctl = Ctl::new(Priority::Visible).cancel_with(self.ctx.scope.clone());
        let kept = self.own.titles.clone();
        let tell = move |new: Answer| {
            desk.put(move |ui, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    let Some(state) = new.sources.into_iter().next() else {
                        return;
                    };
                    // The first word is only that it was asked: the old answers stay.
                    if s.turn != turn
                        || matches!(state.state, SourceState::Waiting | SourceState::Running)
                    {
                        return;
                    }
                    if let Some(old) = s
                        .answer
                        .sources
                        .iter_mut()
                        .find(|o| o.source == state.source)
                    {
                        *old = state;
                    }
                    s.answer.works.clone_from(&new.works);
                    s.take(new.works);
                });
            });
        };
        ui.work(
            &self.ctx.scope,
            async move {
                app.search_again(query, source, before.works, kept, tell, &ctl)
                    .await
            },
            |ui, result, _| {
                if let Err(e) = result {
                    ui.report(&e);
                }
            },
        );
    }
    fn answered(&mut self, turn: u64, answer: Answer) {
        if self.turn != turn {
            return;
        }
        for s in &answer.sources {
            if s.state == SourceState::Running {
                self.since.entry(s.source).or_insert_with(Instant::now);
            }
        }
        self.searching = !answer.finished;
        let works = answer.works.clone();
        self.answer = answer;
        self.take(works);
    }
    fn ended(&mut self, turn: u64, result: sumiya_core::Result<()>) {
        if self.turn == turn {
            self.searching = false;
            if let Err(e) = result
                && !e.is_cancelled()
            {
                self.failed = Some(e);
            }
        }
    }
    fn stop(&mut self) {
        self.search.cancel();
        self.searching = false;
        for s in &mut self.answer.sources {
            if matches!(s.state, SourceState::Waiting | SourceState::Running) {
                s.state = SourceState::Stopped;
            }
        }
    }
    /// The filters that decide who is asked changed.
    fn rescope(&mut self, ui: &mut Ui) {
        if self.is_asked() {
            self.begin();
            self.ask(ui);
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
            Sort::Sources => shown.sort_by_key(|i| std::cmp::Reverse(self.works[*i].sources())),
            Sort::Title => shown.sort_by_cached_key(|i| sort_key(&self.works[*i].title)),
        }
        self.shown = shown;
        self.version += 1;
        if self
            .open
            .is_some_and(|key| !self.works.iter().any(|w| w.key == key))
        {
            self.open = None;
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
    fn introduce(&mut self, ui: &mut Ui, list: Vec<(SourceId, sumiya_core::SourceManga)>) {
        let list: Vec<_> = list
            .into_iter()
            .filter(|(source, m)| {
                let at = (*source, m.url.clone());
                !self.met.contains_key(&at) && self.meeting.insert(at)
            })
            .collect();
        if list.is_empty() {
            return;
        }
        let (app, page) = (ui.app.clone(), self.ctx.page);
        ui.work(
            &self.ctx.scope,
            async move { app.identify(list).await },
            move |ui, result, _| {
                ui.with_page::<Self, _>(page, |s, ui| match result {
                    Ok(found) => {
                        for (source, url, m) in found {
                            s.meeting.remove(&(source, url.clone()));
                            s.met.insert((source, url), m);
                        }
                        s.look_closer(ui);
                    }
                    Err(e) => tracing::warn!("results without identity: {e:#}"),
                });
            },
        );
    }

    // ── Moving about ─────────────────────────────────────────────────────────────────
    fn go_to(&mut self, ui: &mut Ui, tx: &mut Tx, n: usize) {
        let Some(key) = self.shown.get(n).map(|i| self.works[*i].key) else {
            return;
        };
        self.settled = true;
        tx.scroll_into_view(format!("work-{key}"));
        tx.focus_when_shown(format!("work-{key}"), true);
        // Beside the list the preview follows; over it, it would hide it.
        if self.side == Some(Side::Preview) && results::is_docked() {
            self.show_work(ui, key);
        }
    }
    fn keys(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        if self.kind != Kind::Works || self.shown.is_empty() || e.mods.alt {
            return false;
        }
        let here = tx
            .focused()
            .and_then(|k| k.rsplit('/').next())
            .and_then(|k| k.strip_prefix("work-")?.parse::<u64>().ok())
            .and_then(|key| self.shown.iter().position(|i| self.works[*i].key == key));
        let last = self.shown.len() - 1;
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
            _ => {
                let Some(work) = here.map(|n| self.works[self.shown[n]].clone()) else {
                    return false;
                };
                match &e.key {
                    Key::Enter => self.open_page(ui, &work, e.mods.cmd),
                    Key::Right => self.show_work(ui, work.key),
                    Key::Text(s) if s == " " => self.show_work(ui, work.key),
                    Key::Text(s) if s == "+" => self.keep(ui, &work),
                    _ => return false,
                }
                return true;
            }
        };
        self.go_to(ui, tx, to);
        true
    }
}
/// New answers without moving what is already there: works keep their place, new ones go
/// to the end.
fn steady(before: &[Work], mut new: Vec<Work>) -> Vec<Work> {
    let mut out = Vec::with_capacity(new.len());
    for old in before {
        // A title of the library alone may since have been found online too.
        let same = |w: &Work| {
            w.key == old.key
                || !old.kept.is_empty()
                    && w.kept.iter().any(|m| old.kept.iter().any(|o| o.id == m.id))
        };
        if let Some(at) = new.iter().position(same) {
            out.push(new.remove(at));
        }
    }
    out.append(&mut new);
    out
}

impl Screen for SearchScreen {
    fn title(&self, _: &Ui) -> String {
        match &self.asked {
            Some(text) => t_args("search-of", &[("text", text)]),
            None => t("nav-search").into_owned(),
        }
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        self.page(ui)
    }
    fn event(&mut self, ui: &mut Ui, event: &Event) {
        match event {
            Event::Library if !self.text().is_empty() => self.refresh_kept(ui),
            Event::Extensions => self.meet_sources(ui),
            _ => {}
        }
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let find = matches!(e.key, Key::Command('f')) && !e.mods.shift;
        if find || (!tx.text_focused() && matches!(&e.key, Key::Text(s) if s == "/")) {
            tx.focus(FIELD, true);
            tx.select_all_text(FIELD);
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
            tx.focus(FIELD, true);
            return true;
        }
        tx.focused().is_none() && self.keys(ui, e, tx)
    }
    fn tick(&mut self, _: &mut Ui, tx: &mut Tx) -> bool {
        // A source turns slow while nothing else happens.
        if self.searching {
            let next = self
                .answer
                .sources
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
        self.refresh_kept(ui);
    }
}

impl SearchScreen {
    /// Titles entered the library or left it: the marks follow, the list stays.
    fn refresh_kept(&mut self, ui: &mut Ui) {
        if self.works.is_empty() {
            return;
        }
        let text = self.text();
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
            Ok((now, app.search_library(text, OWN).await?.titles))
        };
        ui.work(
            &self.ctx.scope,
            work,
            move |ui, result: sumiya_core::Result<_>, _| {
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
                            _ => w.offers.is_empty(),
                        });
                    }
                    s.own.titles = own;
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
