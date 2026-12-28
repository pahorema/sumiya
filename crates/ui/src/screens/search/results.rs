//! The page of the search and its lists.
use super::{FIELD, Kind, PANEL, SearchScreen, Side, Sort, on_work, screen};
use crate::{
    Reading, Route, Ui,
    kit::*,
    overlay::Item,
    screens::{
        library::{act, tiles},
        online::{Barrier, Split, barrier, barrier_note, faces, start, web::language},
    },
    state::At,
};
use rune::{Key, Span};
use std::collections::HashMap;
use sumiya_core::{MangaId, SourceId};
use sumiya_i18n::{language_name, number, t, t_args};
use sumiya_library::{ChapterHit, PageHit};
use sumiya_metadata::{Edition, SourceState};
use sumiya_services::online::{FoundAs, Offer, Work};

const MAX: f32 = 1500.;
/// From this width on a row has columns.
const COLUMNS: f32 = 980.;

/// There is room for the panel beside the list.
pub fn is_docked() -> bool {
    room() >= 1000.
}
pub fn edition_name(e: Edition) -> Cow<'static, str> {
    t(match e {
        Edition::Color => "edition-color",
        Edition::Official => "edition-official",
        Edition::Omnibus => "edition-omnibus",
        Edition::Novel => "edition-novel",
        Edition::Anthology => "edition-anthology",
        Edition::Doujin => "edition-doujin",
        Edition::Pilot => "edition-pilot",
    })
}
/// Why a work is here, when its title does not say it.
pub fn found_words(f: &FoundAs) -> String {
    match f {
        FoundAs::Name(name) => t_args("found-as-name", &[("name", name)]),
        FoundAs::Person(name) => t_args("found-as-person", &[("name", name)]),
        FoundAs::Genre(name) => t_args("found-as-genre", &[("name", name)]),
        FoundAs::Alike => t("found-as-alike").into_owned(),
        FoundAs::Notes => t("found-as-notes").into_owned(),
        FoundAs::Description => t("found-as-description").into_owned(),
    }
}
fn row_height() -> f32 {
    (dense(132., 118., 98.) * frame().text.max(0.9)).round()
}

impl SearchScreen {
    pub(super) fn page(&self, ui: &Ui) -> El {
        let split = Split::of(MAX, PANEL, self.side.is_some());
        if frame().mobile
            && let Some(side) = self.side
        {
            return self.side_panel(ui, side, room());
        }
        self.hints.show();
        let main = col()
            .key("search-main")
            .w(split.main)
            .h_full()
            .min_h(0.)
            .child(self.body(ui, split.list, split.left, split.right));
        let mut content = row().w_full().grow(1.).shrink().min_h(0.).child(main);
        if let Some(side) = self.side {
            content = content.child(split.place(self.side_panel(ui, side, split.panel)));
        }
        let mut sheet = Sheet::new(t("nav-search"), content)
            .max(MAX)
            .busy(self.searching || self.looking)
            .bar(self.bar(ui));
        if self.result_count() > 0 || !self.works.is_empty() {
            sheet = sheet.count(self.result_count());
        }
        sheet.build()
    }

    fn bar(&self, ui: &Ui) -> Vec<El> {
        let mut out = vec![self.input()];
        let asks = self.wanted_sources().count();
        let free = barrier(ui).is_none();
        out.push(
            button("search-go", t("search"))
                .primary()
                .disabled(!free || asks == 0 || self.query.is_empty())
                .on(|ui, _| screen(ui, |s, ui| s.submit(ui))),
        );
        if frame().phone() {
            if !self.sources.is_empty() || !self.works.is_empty() {
                let active = self.kept_only
                    || self.only_favourites
                    || self.only.is_some()
                    || !self.languages.is_empty();
                out.push(crate::overlay::options(
                    "search-filter",
                    "filters",
                    active,
                    |ui| ui.screen::<Self>().map_or_else(Vec::new, |s| s.filters(ui)),
                ));
            }
        } else {
            out.extend(self.filters(ui));
        }
        out
    }
    fn filters(&self, ui: &Ui) -> Vec<El> {
        let mut out = self.scope(ui);
        if self.kind == Kind::Works && !self.works.is_empty() {
            out.push(chip(
                "search-kept",
                t("library-in"),
                self.kept_only,
                |ui, _| {
                    screen(ui, |s, _| {
                        s.kept_only ^= true;
                        s.place.forget();
                        s.arrange();
                    });
                },
            ));
            let names = vec![
                t("search-sort-relevance"),
                t("search-sort-sources"),
                t("sort-title"),
            ];
            out.push(select(
                ui,
                "search-sort",
                t("sort"),
                names,
                Some(self.sort as usize),
                160.,
                |ui, i| {
                    screen(ui, |s, _| {
                        s.sort = [Sort::Relevance, Sort::Sources, Sort::Title][i];
                        s.settled = false;
                        s.arrange();
                    });
                },
            ));
        }
        out
    }
    fn input(&self) -> El {
        let f = Field {
            key: FIELD,
            glyph: Some(&icons::SEARCH),
            hint: t("search-title"),
            edit: &self.field,
        };
        field_with_keys(
            f.search(),
            |ui: &mut Ui, e, tx| {
                ui.with::<Self, _>(|s, ui| match e.key {
                    Key::Down if s.hints.step(1) => true,
                    Key::Up if s.hints.step(-1) => true,
                    Key::Down | Key::PageDown => s.enter_list(ui, tx),
                    Key::Tab => {
                        s.hints.close();
                        false
                    }
                    Key::Escape if s.hints.is_open() => {
                        s.hints.close();
                        true
                    }
                    Key::Escape => {
                        s.hints.close();
                        if s.side.take().is_some() {
                            s.open = None;
                        } else {
                            tx.blur();
                        }
                        true
                    }
                    _ => false,
                })
                .unwrap_or(false)
            },
            |ui: &mut Ui| ui.edit::<Self>(|s| &mut s.field),
            |ui, _| screen(ui, |s, ui| s.typed(ui)),
            |ui, _| {
                screen(ui, |s, ui| match s.hints.chosen() {
                    Some(text) => s.search_for(ui, &text),
                    None => s.submit(ui),
                });
            },
        )
        .min_w(if frame().phone() {
            120.
        } else if room() < 640. {
            180.
        } else {
            320.
        })
        .max_w(640.)
        .on_focus_within_change(|ui: &mut Ui, on, _| {
            if !on {
                screen(ui, |s, _| s.hints.left());
            }
        })
        .on_mount(|ui: &mut Ui, tx: &mut Tx| {
            // One comes here to type, unless something is being searched already.
            if !frame().mobile && ui.screen::<Self>().is_some_and(|s| !s.asked) {
                tx.focus_when_shown(FIELD, false);
            }
        })
    }
    /// Who is asked: languages, sources, favourites.
    fn scope(&self, ui: &Ui) -> Vec<El> {
        let mut out = Vec::new();
        let mut spoken: HashMap<&str, usize> = HashMap::new();
        for s in &self.sources {
            *spoken.entry(s.language.as_str()).or_default() += 1;
        }
        if spoken.len() > 1 {
            let mut list: Vec<(&str, usize)> = spoken.into_iter().collect();
            list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            let caption = match self.languages.as_slice() {
                [] => t("sources-all-languages").into_owned(),
                [one] => language_name(one),
                many => t_args("languages-count", &[("count", &many.len().to_string())]),
            };
            let choices = list
                .into_iter()
                .map(|(code, n)| Choice {
                    value: code.to_owned(),
                    name: language_name(code),
                    on: self.languages.iter().any(|l| l == code),
                    count: Some(n),
                })
                .collect();
            out.push(pick_many(
                ui,
                "search-languages",
                caption,
                choices,
                !self.languages.is_empty(),
                200.,
                |ui, code| {
                    let code = code.to_owned();
                    screen(ui, |s, ui| {
                        match s.languages.iter().position(|l| *l == code) {
                            Some(i) => drop(s.languages.remove(i)),
                            None => s.languages.push(code),
                        }
                        s.only = None;
                        s.rescope(ui);
                    });
                },
            ));
        }
        if self.sources.len() > 1 {
            let caption = match &self.only {
                None => t("search-all-sources").into_owned(),
                Some(list) => t_args("sources-count", &[("count", &list.len().to_string())]),
            };
            let choices = self
                .sources
                .iter()
                .map(|s| Choice {
                    value: s.id.to_string(),
                    name: format!("{} · {}", s.name, language_name(&s.language)),
                    on: self.only.as_ref().is_some_and(|o| o.contains(&s.id)),
                    count: None,
                })
                .collect();
            out.push(pick_many(
                ui,
                "search-only",
                caption,
                choices,
                self.only.is_some(),
                200.,
                |ui, id| {
                    let Ok(id) = id.parse::<SourceId>() else {
                        return;
                    };
                    screen(ui, |s, ui| {
                        let mut only = s.only.take().unwrap_or_default();
                        match only.iter().position(|o| *o == id) {
                            Some(i) => drop(only.remove(i)),
                            None => only.push(id),
                        }
                        s.only = (!only.is_empty()).then_some(only);
                        s.rescope(ui);
                    });
                },
            ));
        }
        if self.sources.iter().any(|s| s.favorite) {
            out.push(chip(
                "search-favourites",
                t("search-only-pinned"),
                self.only_favourites && self.only.is_none(),
                |ui, _| {
                    screen(ui, |s, ui| {
                        s.only_favourites = s.only.is_some() || !s.only_favourites;
                        s.only = None;
                        s.rescope(ui);
                    });
                },
            ));
        }
        out
    }

    fn body(&self, ui: &Ui, width: f32, left: f32, right: f32) -> El {
        let pad = |content: El| col().w_full().pl(left).pr(right).child(content);
        if self.query.is_empty() {
            if !frame().mobile
                && let Some(footing) = self.footing
                && self.hints.recent.is_empty()
            {
                // The library can be searched all the same, but this is the page for more.
                let page = pad(start::begin(ui, footing)).pt(16.).pb(40.);
                return scroller("search-start", page);
            }
            return scroller("search-before", pad(self.before(ui)).pb(40.));
        }
        let mut head = col().key("search-summary").w_full().pl(left).pr(right);
        let blocked = barrier(ui);
        if let Some(banner) = barrier_note(ui) {
            head = head.child(el().w_full().pb(12.).child(banner));
        }
        if let Some(e) = &self.failed {
            let again =
                button("search-retry", t("retry")).on(|ui, _| screen(ui, |s, ui| s.rescope(ui)));
            head = head.child(el().w_full().pb(12.).child(note(
                "search-failed",
                &icons::WARNING,
                sumiya_i18n::error(e),
                Some(again),
            )));
        }
        head = head.children(self.progress_line());
        if !self.own.chapters.is_empty() || !self.own.pages.is_empty() {
            head = head.child(self.kinds(width));
        }
        let list = match self.kind {
            Kind::Chapters if !self.own.chapters.is_empty() => {
                let list = rows(
                    self.own.chapters.len(),
                    line_height(),
                    (1, self.version),
                    |ui, i| {
                        ui.screen::<Self>()
                            .and_then(|s| s.own.chapters.get(i))
                            .map_or_else(String::new, |h| format!("chapter-hit-{}", h.chapter))
                    },
                    |ui, i| {
                        ui.screen::<Self>()
                            .and_then(|s| s.own.chapters.get(i))
                            .map_or_else(el, |h| chapter_row(ui, h))
                    },
                );
                scroller(format!("search-chapters-{}", self.turn), pad(list).pb(40.))
            }
            Kind::Pages if !self.own.pages.is_empty() => {
                let list = rows(
                    self.own.pages.len(),
                    96.,
                    (2, self.version),
                    |_, i| format!("page-hit-{i}"),
                    |ui, i| {
                        ui.screen::<Self>()
                            .and_then(|s| s.own.pages.get(i))
                            .map_or_else(el, |h| page_row(i, h))
                    },
                );
                scroller(format!("search-pages-{}", self.turn), pad(list).pb(40.))
            }
            _ if self.shown.is_empty() => pad(self.nothing(blocked))
                .key("search-empty")
                .grow(1.)
                .shrink()
                .min_h(0.),
            _ => {
                let mut content = col().w_full();
                if !self.asked && blocked.is_none() {
                    content = content.children(self.invitation());
                }
                let list = rows(
                    self.shown.len(),
                    row_height(),
                    (0, self.version),
                    |ui, n| {
                        ui.screen::<Self>()
                            .and_then(|s| Some(format!("work-{}", s.works[*s.shown.get(n)?].key)))
                            .unwrap_or_default()
                    },
                    move |ui, n| {
                        ui.screen::<Self>()
                            .and_then(|s| Some(s.work_row(ui, &s.works[*s.shown.get(n)?], width)))
                            .unwrap_or_else(el)
                    },
                )
                .role("list")
                .on_visible_rows(|ui: &mut Ui, range| {
                    screen(ui, |s, ui| s.meet(ui, range));
                    false
                });
                scroller_at(
                    format!("search-list-{}", self.turn),
                    &self.place,
                    pad(content.child(list)).pb(40.),
                )
            }
        }
        .on_key(|ui: &mut Ui, e, tx| {
            ui.with::<Self, _>(|s, ui| s.keys(ui, e, tx))
                .unwrap_or(false)
        });
        let head = if self.kind == Kind::Works && !self.shown.is_empty() {
            under_heading(head)
        } else {
            head
        };
        col()
            .key("search-body")
            .w_full()
            .h_full()
            .min_h(0.)
            .child(head)
            .child(list)
    }
    fn kinds(&self, width: f32) -> El {
        let all = [
            (Kind::Works, "search-works", self.shown.len()),
            (Kind::Chapters, "chapters", self.own.chapters.len()),
            (Kind::Pages, "search-pages", self.own.pages.len()),
        ];
        let offered: Vec<_> = all
            .into_iter()
            .filter(|(kind, _, n)| *kind == Kind::Works || *n > 0)
            .collect();
        let names: Vec<Cow<'static, str>> = offered
            .iter()
            .map(|(_, key, n)| format!("{} · {}", t(key), number(*n as f64)).into())
            .collect();
        let kinds: Vec<Kind> = offered.iter().map(|o| o.0).collect();
        let now = kinds.iter().position(|k| *k == self.kind).or(Some(0));
        row()
            .w_full()
            .pt(4.)
            .pb(14.)
            .child(segmented(
                "search-kind",
                &names,
                now,
                ((width - 8.) / (names.len() as f32 * frame().text))
                    .floor()
                    .min(160.),
                move |ui, i| {
                    let kind = kinds[i];
                    screen(ui, |s, _| {
                        s.kind = kind;
                        if kind != Kind::Works && s.side == Some(Side::Preview) {
                            s.side = None;
                            s.open = None;
                        }
                    });
                },
            ))
            .on_key(|ui: &mut Ui, e, tx| {
                e.key == Key::Down
                    && !e.mods.alt
                    && ui
                        .with::<Self, _>(|s, ui| s.enter_list(ui, tx))
                        .unwrap_or(false)
            })
    }
    /// What is on show comes from the library alone: offer the rest.
    fn invitation(&self) -> Option<El> {
        let count = self.wanted_sources().count();
        if count == 0 {
            return None;
        }
        let c = p();
        let words = t_args(
            "search-ask-sources",
            &[("text", &self.query), ("count", &count.to_string())],
        );
        Some(
            row()
                .key("search-ask")
                .role("button")
                .label(words.clone())
                .focusable(true)
                .w_full()
                .min_h((48. * frame().text).round())
                .px(12.)
                .py(8.)
                .mb(8.)
                .gap(12.)
                .center_y()
                .radius(4.)
                .fill(c.accent_soft)
                .hover(c.hover)
                .cursor(Cursor::Pointer)
                .child(icon(&icons::EXPLORE, 18.).color(c.accent_ink))
                .child(
                    label(words, body(13.5, 580.), c.ink)
                        .grow(1.)
                        .shrink()
                        .wrap(),
                )
                .children((room() > 620.).then(|| label("↵", body(14., 600.), c.ink3)))
                .on_press(|ui: &mut Ui| screen(ui, |s, ui| s.submit(ui))),
        )
    }
    fn nothing(&self, blocked: Option<Barrier>) -> El {
        if self.searching || self.looking {
            return col().w_full().child(skeleton());
        }
        if !self.asked && blocked.is_none() && self.wanted_sources().next().is_some() {
            return col()
                .w_full()
                .children(self.invitation())
                .child(label(t("search-not-in-library"), body(13., 450.), p().ink3).pt(10.));
        }
        // The mobile empty state owns its scroller and needs the remaining height.
        let message = |title, hint, actions| {
            let block = empty(title, hint, actions, false);
            if frame().mobile {
                block
            } else {
                el().w_full().pt(70.).child(block)
            }
        };
        if self.kept_only && !self.works.is_empty() {
            let all = button("search-show-all", t("filter-clear")).on(|ui, _| {
                screen(ui, |s, _| {
                    s.kept_only = false;
                    s.arrange();
                });
            });
            return message(t("search-none-kept"), "".into(), vec![all]);
        }
        let mut ways = Vec::new();
        let failed = frame().mobile
            && blocked.is_none()
            && !self.statuses.is_empty()
            && self
                .statuses
                .iter()
                .all(|s| matches!(s.state, SourceState::Failed(_)));
        if failed {
            ways.push(
                button("search-recover", t("search-sources-title"))
                    .primary()
                    .glyph(&icons::SOURCES)
                    .on(Self::toggle_status),
            );
        }
        if self.sources.is_empty() && self.known && blocked != Some(Barrier::Component) {
            ways.push(
                button("to-extensions", t("start-extension-go"))
                    .primary()
                    .glyph(&icons::EXTENSIONS)
                    .on(|ui, _| ui.go(Route::Extensions)),
            );
        }
        if self.only.is_some() || self.only_favourites || !self.languages.is_empty() {
            ways.push(
                button("search-widen", t("search-widen"))
                    .glyph(&icons::EXPLORE)
                    .on(|ui, _| {
                        screen(ui, |s, ui| {
                            s.only = None;
                            s.only_favourites = false;
                            s.languages.clear();
                            s.rescope(ui);
                        });
                    }),
            );
        }
        if failed {
            message(t("search-all-failed"), t("search-not-in-library"), ways)
        } else if frame().mobile && blocked.is_some() {
            message(t("search-not-in-library"), "".into(), ways)
        } else {
            message(t("empty-search"), t("empty-search-hint"), ways)
        }
    }

    // ── A work ───────────────────────────────────────────────────────────────────────
    /// The title that stands for a work: one of the library, or the first one met.
    pub(super) fn face_of(&self, w: &Work) -> Option<(MangaId, i64)> {
        if let Some(m) = w.kept.first() {
            return Some((m.id, m.cover_revision));
        }
        let known = |o: &Offer| o.known.as_ref().map(|k| (k.id, k.revision));
        let met = |o: &Offer| {
            self.met
                .get(&(o.source, o.manga.url.clone()))
                .map(|m| (m.id, m.cover_revision))
        };
        // One with a picture, if any has one.
        let pictured = || w.offers.iter().filter(|o| o.manga.cover.is_some());
        pictured()
            .find_map(known)
            .or_else(|| pictured().find_map(met))
            .or_else(|| w.offers.iter().find_map(|o| known(o).or_else(|| met(o))))
    }
    fn work_row(&self, ui: &Ui, w: &Work, width: f32) -> El {
        let c = p();
        let h = row_height();
        let art_h = (h - 24.).min(touch(f32::INFINITY, 100.));
        let art_w = (art_h / 1.5).round();
        let key = w.key;
        let face = self
            .face_of(w)
            .and_then(|(id, revision)| ui.covers.get(id, revision, art_w));
        let kept = w.is_kept();
        let open = self.open == Some(key);
        let title = display(17., 620.);
        let mut name = row().w_full().gap(9.).center_y().child(
            label(w.title.clone(), title, c.ink)
                .shrink()
                .truncate()
                .help_when_truncated(w.title.clone()),
        );
        name = name.children(w.editions.iter().map(|e| tag(edition_name(*e))));
        let mut facts: Vec<String> = w.author.iter().cloned().collect();
        if let Some(n) = w.chapters() {
            facts.push(t_args("chapters-count", &[("count", &n.to_string())]));
        }
        let mut words = col().grow(1.).shrink().min_w(0.).gap(5.).child(name);
        if !facts.is_empty() {
            words = words.child(
                label(facts.join(" · "), body(12.5, 480.), c.ink2)
                    .w_full()
                    .truncate(),
            );
        }
        if let Some(why) = &w.found_as {
            words = words.child(
                row()
                    .w_full()
                    .gap(6.)
                    .center_y()
                    .child(icon(&icons::INFO, 12.).color(c.ink3))
                    .child(
                        label(found_words(why), body(12., 480.), c.ink3)
                            .shrink()
                            .truncate(),
                    ),
            );
        }
        // With room to spare the sources get a column of their own.
        let wide = width >= COLUMNS;
        let places = if wide {
            width * 0.36
        } else {
            width - art_w - 180.
        };
        if !wide {
            words = words.child(self.places_line(w, places));
        }
        let mut spoken = vec![w.title.clone()];
        spoken.extend(w.editions.iter().map(|e| edition_name(*e).into_owned()));
        spoken.extend(facts);
        spoken.push(t_args(
            "sources-count",
            &[("count", &w.sources().to_string())],
        ));
        spoken.extend(kept.then(|| t("library-in").into_owned()));
        let state = if kept {
            row()
                .gap(6.)
                .center_y()
                .child(icon(&icons::CHECK, 14.).color(c.accent_ink))
                .children(
                    (width > 560.)
                        .then(|| label(t("library-in"), body(12.5, 600.), c.accent_ink).nowrap()),
                )
        } else {
            reveal(
                format!("work-{key}"),
                [tool(
                    format!("work-{key}-add"),
                    &icons::PLUS,
                    t("library-add"),
                    move |ui, _| on_work(ui, key, Self::keep),
                )],
            )
        };
        let line = row()
            .key(format!("work-{key}"))
            .role("button")
            .label(spoken.join(", "))
            .a11y_selected(open)
            .focusable(true)
            .cursor(Cursor::Pointer)
            .w_full()
            .h(h)
            .pl(touch(10., 4.))
            .pr(touch(12., 0.))
            .gap(touch(16., 8.))
            .center_y()
            .border_sides([0., 0., 1., 0.], c.line)
            .hover(c.hover)
            .press(c.press)
            .hover_group()
            .child(cover(face, &w.title, art_w, art_h))
            .child(words)
            .children(wide.then(|| el().w(places).child(self.places_line(w, places))))
            .child(
                row()
                    .w(if width > 560. { 112. } else { touch(34., 48.) })
                    .justify_end()
                    .child(state),
            );
        faces::opened(line, open)
            .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                let (new_tab, twice) = (tx.mods().cmd, tx.press_clicks() >= 2);
                screen(ui, |s, ui| {
                    s.settled = true;
                    if new_tab || twice {
                        if let Some(w) = s.work(key) {
                            s.open_page(ui, w, new_tab);
                        }
                    } else if s.open == Some(key) {
                        s.open = None;
                        s.side = None;
                    } else {
                        s.show_work(ui, key);
                    }
                });
            })
            .on_secondary_press(move |ui: &mut Ui, at, _| {
                on_work(ui, key, |s, ui, w| s.menu(ui, w, (at.x, at.y)));
            })
    }
    /// The sources that have it, as many as fit, each with its language.
    fn places_line(&self, w: &Work, width: f32) -> El {
        let c = p();
        let mut line = row().w_full().gap(6.).center_y().pt(1.);
        let mut left = width.max(120.) - 60.;
        let mut names: Vec<(String, String)> = Vec::new();
        for o in &w.offers {
            if !names
                .iter()
                .any(|(n, l)| *n == o.source_name && *l == o.language)
            {
                names.push((o.source_name.clone(), o.language.clone()));
            }
        }
        for m in &w.kept {
            let name = tiles::source(m);
            let language = m.language.clone().unwrap_or_default();
            if !names.iter().any(|(n, _)| *n == name) {
                names.insert(0, (name, language));
            }
        }
        let total = names.len();
        for (n, (name, code)) in names.into_iter().enumerate() {
            let own = 7. * name.chars().count() as f32 + if code.is_empty() { 14. } else { 44. };
            if n > 0 && left < own {
                line = line.child(label(format!("+{}", total - n), figures(13., 600.), c.ink3));
                break;
            }
            left -= own;
            let mut place = row().gap(5.).center_y().mr(6.).child(
                label(name, body(12., 520.), c.ink2)
                    .nowrap()
                    .max_w(220.)
                    .truncate(),
            );
            if !code.is_empty() {
                place = place.child(language(&code));
            }
            line = line.child(place);
        }
        line
    }
    fn menu(&self, ui: &mut Ui, w: &Work, at: (f32, f32)) {
        let kept: Vec<MangaId> = w.kept.iter().map(|m| m.id).collect();
        if !kept.is_empty() {
            act::menu(ui, kept, at, act::From::Anywhere);
            return;
        }
        let key = w.key;
        let open = move |ui: &mut Ui, tab| on_work(ui, key, |s, ui, w| s.open_page(ui, w, tab));
        let items = vec![
            Item::new("work-open", t("open"), move |ui, _| open(ui, false)).glyph(&icons::OPEN),
            Item::new("work-tab", t("open-in-new-tab"), move |ui, _| {
                open(ui, true)
            })
            .in_tab(),
            Item::rule(),
            Item::new("work-add", t("library-add"), move |ui, _| {
                on_work(ui, key, Self::keep)
            })
            .glyph(&icons::PLUS),
        ];
        ui.overlays().context_menu(at.0, at.1, items);
    }
    fn side_panel(&self, ui: &Ui, side: Side, width: f32) -> El {
        let c = p();
        let close = tool("search-side-close", &icons::CLOSE, t("close"), |ui, _| {
            screen(ui, |s, _| {
                s.side = None;
                s.open = None;
            });
        });
        let (title, content) = match side {
            Side::Status => (
                t("search-sources-title"),
                scroller("search-status", self.status_panel()),
            ),
            Side::Preview => match self.open.and_then(|key| self.work(key)) {
                Some(w) => (
                    Cow::Borrowed(""),
                    scroller(
                        format!("search-preview-{}", w.key),
                        self.preview(ui, w, width),
                    ),
                ),
                None => (Cow::Borrowed(""), el()),
            },
        };
        if frame().mobile {
            return Sheet::new(
                if side == Side::Status {
                    title
                } else {
                    t("search-preview")
                },
                content,
            )
            .back(|ui, _| {
                screen(ui, |s, _| {
                    s.side = None;
                    s.open = None;
                })
            })
            .build()
            .key("search-side");
        }
        let head = row()
            .w_full()
            .pl(18.)
            .pr(10.)
            .py(10.)
            .gap(8.)
            .center_y()
            .child(
                label(title, display(17., 620.), c.ink)
                    .grow(1.)
                    .shrink()
                    .truncate(),
            )
            .child(close);
        col()
            .key("search-side")
            .role("region")
            .label(t(if side == Side::Status {
                "search-sources-title"
            } else {
                "search-preview"
            }))
            .w(width)
            .h_full()
            .fill(c.bg)
            .border_sides([0., 0., 0., 1.], c.line)
            .child(head)
            .child(content)
    }
}

pub(super) fn read_hit(ui: &mut Ui, chapter: sumiya_core::ChapterId, at: At, new_tab: bool) {
    let to = Route::Read(Reading { chapter, at });
    if new_tab {
        ui.open_tab(to, false)
    } else {
        ui.go(to)
    }
}
fn chapter_row(ui: &Ui, h: &ChapterHit) -> El {
    let c = p();
    let chapter = h.chapter;
    line(format!("chapter-hit-{chapter}"))
        .role("button")
        .label(format!("{}, {}", h.title, h.chapter_title))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .child(cover(
            ui.covers.get(h.manga, h.cover_revision, 30.),
            &h.title,
            30.,
            45.,
        ))
        .child(words(h.chapter_title.clone(), h.title.clone()))
        .children(h.offline.then(|| {
            icon(&icons::DOWNLOAD, 14.)
                .color(c.ink3)
                .help(t("filter-saved"))
        }))
        .children(h.finished.then(|| {
            icon(&icons::CHECK, 14.)
                .color(c.ink3)
                .help(t("chapter-read"))
        }))
        .child(chevron())
        .on_press(move |ui: &mut Ui, tx: &mut Tx| {
            read_hit(ui, chapter, At::Resume, tx.mods().cmd);
        })
}
/// Words found on a page, with those that match marked.
fn page_row(i: usize, h: &PageHit) -> El {
    let c = p();
    let (chapter, page) = (h.chapter, h.page);
    let spans: Vec<Span> = h
        .marks
        .iter()
        .map(|r| Span::new(r.start, r.end).weight(660.).color(c.accent_ink))
        .collect();
    let place = format!(
        "{} · {} · {} {}",
        h.title,
        h.chapter_title,
        t("page"),
        h.page + 1
    );
    row()
        .key(format!("page-hit-{i}"))
        .role("button")
        .label(format!("{}. {place}", h.snippet))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .px(10.)
        .py(12.)
        .gap(14.)
        .items_start()
        .border_sides([0., 0., 1., 0.], c.line)
        .hover(c.hover)
        .child(icon(&icons::TEXT, 16.).color(c.ink3).mt(2.))
        .child(
            col()
                .grow(1.)
                .shrink()
                .min_w(0.)
                .gap(5.)
                .child(
                    label(
                        h.snippet.clone(),
                        body(14., 460.).lh((21. * frame().text).round()),
                        c.ink,
                    )
                    .w_full()
                    .wrap()
                    .max_lines(3)
                    .spans(spans),
                )
                .child(label(place, body(12., 480.), c.ink3).w_full().truncate()),
        )
        .on_press(move |ui: &mut Ui, tx: &mut Tx| {
            read_hit(ui, chapter, At::Page(page), tx.mods().cmd);
        })
}

impl SearchScreen {
    /// Put a work into the library, from the source chosen for it or the best one.
    pub(super) fn keep(&self, ui: &mut Ui, w: &Work) {
        let Some(offer) = self.chosen_offer(w).cloned() else {
            return;
        };
        let others: Vec<MangaId> = w
            .kept
            .iter()
            .map(|m| m.id)
            .chain(
                w.offers
                    .iter()
                    .filter_map(|o| o.known.as_ref())
                    .filter(|k| k.favorite)
                    .map(|k| k.id),
            )
            .collect();
        let app = ui.app.clone();
        let known = self.identity(&offer);
        ui.act(
            async move {
                let (id, title) = match known {
                    Some(id) => (id, offer.manga.title),
                    None => {
                        let met = app.identify(vec![(offer.source, offer.manga)]).await?.pop();
                        let (_, _, m) = met.ok_or_else(super::missing_source)?;
                        (m.id, m.title)
                    }
                };
                let undo = app
                    .keep_edition(id, others.into_iter().filter(|o| *o != id).collect())
                    .await?;
                Ok((id, title, undo))
            },
            |ui, (id, title, undo), _| {
                act::done(ui, t_args("notice-title-added", &[("title", &title)]), undo);
                // Its chapters come in the background, so that it is ready to be read.
                let app = ui.app.clone();
                let ctl = sumiya_core::Ctl::new(sumiya_core::Priority::Adjacent);
                ui.app.exec().spawn(async move {
                    if let Err(e) = app.peek(id, &ctl).await {
                        tracing::debug!("chapters of a new title: {e}");
                    }
                });
            },
        );
    }
    pub(super) fn open_page(&self, ui: &mut Ui, w: &Work, new_tab: bool) {
        let go = move |ui: &mut Ui, id: MangaId| {
            if new_tab {
                ui.open_tab(Route::Manga(id), false)
            } else {
                ui.go(Route::Manga(id))
            }
        };
        let chosen = self.chosen_offer(w);
        let known = match (chosen, w.kept.first()) {
            // The one of the library, unless another source was chosen on purpose.
            (_, Some(m)) if !self.chosen.contains_key(&w.key) => Some(m.id),
            (Some(offer), _) => self.identity(offer),
            (None, kept) => kept.map(|m| m.id),
        };
        if let Some(id) = known {
            go(ui, id);
            return;
        }
        let Some(offer) = chosen else { return };
        let title = (offer.source, offer.manga.clone());
        let (app, page) = (ui.app.clone(), self.ctx.page);
        let request = self.details.clone();
        ui.work(
            &self.details,
            async move { app.identify(vec![title]).await },
            move |ui, result, _| {
                // A late identity must not navigate a different tab or a newer query.
                if request.is_cancelled() || ui.page().key != page {
                    return;
                }
                match result.and_then(|mut found| found.pop().ok_or_else(super::missing_source)) {
                    Ok((_, _, m)) => go(ui, m.id),
                    Err(e) => ui.report(&e),
                }
            },
        );
    }
}
