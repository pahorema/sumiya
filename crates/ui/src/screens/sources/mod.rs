//! Every source the reader can ask, by extension: which to ask first, which to leave out,
//! and how each is doing.
mod diagnose;

pub use diagnose::{diagnose, facts_table, isolation_words};

use super::{
    Ctx,
    library::trouble,
    online::{
        art::{Art, HasArt},
        barrier_note, change_view, health,
        health::Verdict,
        language_choices, remember, start,
        web::{Check, Preferences},
    },
};
use crate::{Route, Ui, kit::*, overlay::Item, state::Screen};
use rune::{DragPayload, Key, KeyEvent, TextEdit};
use std::collections::BTreeMap;
use sumiya_core::{Error, Event, PackageName, SourceId, SourceInfo, text::fold};
use sumiya_i18n::{language_name, t, t_args};
use sumiya_services::online::{Extension, Footing, SourcesView};

/// The sources of one extension that share a name: one site in several languages.
#[derive(Clone, Debug, PartialEq)]
struct Group {
    package: PackageName,
    name: String,
    members: Vec<SourceInfo>,
    icon: Option<String>,
    /// The whole extension is turned off.
    off: bool,
}
impl Group {
    fn is_favourite(&self) -> bool {
        self.members.iter().any(|s| s.favorite)
    }
    fn key(&self) -> String {
        format!("source-{}", self.members[0].id)
    }
    /// All active filters must describe one and the same source. The language
    /// picker, the health line and the action on the row use these members too.
    fn matching<'a>(
        &'a self,
        languages: &'a [String],
        needle: &'a str,
        only: Only,
    ) -> impl Iterator<Item = &'a SourceInfo> + Clone {
        let by_name = needle.is_empty() || fold(&self.name).contains(needle);
        self.members.iter().filter(move |s| {
            speaks(s, languages)
                && (by_name || fold(&language_name(&s.language)).starts_with(needle))
                && match only {
                    Only::All => true,
                    Only::Favourites => s.favorite,
                    Only::Trouble => Verdict::of(&s.health).is_trouble(),
                }
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    Head(bool),
    Group(usize),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Only {
    #[default]
    All,
    Favourites,
    Trouble,
}

pub struct SourcesScreen {
    ctx: Ctx,
    groups: Vec<Group>,
    footing: Option<Footing>,
    failed: Option<Error>,
    view: SourcesView,
    search: TextEdit,
    only: Only,
    lines: Vec<Line>,
    version: u64,
    landing: Option<usize>,
    cursor: Option<usize>,
    stale: bool,
    busy: bool,
    place: Place,
    art: Art,
}
struct Moved(usize);

fn screen(ui: &mut Ui, f: impl FnOnce(&mut SourcesScreen, &mut Ui)) {
    ui.with::<SourcesScreen, _>(f);
}

/// Sources of every extension as the list shows them: favourites first, then the order of
/// the reader.
fn group(extensions: Vec<Extension>) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for e in extensions {
        let from = out.len();
        for s in e.installed.sources {
            match out[from..].iter_mut().find(|g| g.name == s.name) {
                Some(g) => g.members.push(s),
                None => out.push(Group {
                    package: e.installed.package.clone(),
                    name: s.name.clone(),
                    members: vec![s],
                    icon: e.icon.clone(),
                    off: !e.installed.enabled,
                }),
            }
        }
    }
    for g in &mut out {
        g.members.sort_by_cached_key(|s| language_name(&s.language));
    }
    let order = |g: &Group| g.members.iter().map(|s| s.order).min().unwrap_or(0);
    out.sort_by_cached_key(|g| {
        (
            !g.is_favourite(),
            order(g),
            fold(&g.name),
            g.package.clone(),
        )
    });
    out
}
/// Languages in use, with how many groups speak each.
fn languages(groups: &[Group]) -> Vec<(String, usize)> {
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for g in groups {
        let mut own: Vec<&str> = g.members.iter().map(|s| s.language.as_str()).collect();
        own.dedup();
        for l in own {
            *count.entry(l.to_owned()).or_default() += 1;
        }
    }
    let mut list: Vec<_> = count.into_iter().collect();
    list.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| language_name(&a.0).cmp(&language_name(&b.0)))
    });
    list
}
fn speaks(s: &SourceInfo, wanted: &[String]) -> bool {
    wanted.is_empty()
        || matches!(s.language.as_str(), "all" | "multi" | "")
        || wanted.contains(&s.language)
}

impl SourcesScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx) -> Self {
        let mut s = Self {
            ctx,
            groups: Vec::new(),
            footing: None,
            failed: None,
            view: SourcesView::default(),
            search: TextEdit::new(""),
            only: Only::default(),
            lines: Vec::new(),
            version: 0,
            landing: None,
            cursor: None,
            stale: false,
            busy: false,
            place: Place::default(),
            art: Art::default(),
        };
        s.load(ui);
        s
    }
    fn load(&mut self, ui: &mut Ui) {
        self.stale = false;
        self.busy = true;
        let (app, page, version) = (ui.app.clone(), self.ctx.page, self.version);
        let work = async move {
            Ok((
                app.installed_extensions().await?,
                app.sources_view().await?,
                app.footing().await?,
            ))
        };
        ui.work(
            &self.ctx.scope,
            work,
            move |ui, result: sumiya_core::Result<_>, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    s.busy = false;
                    match result {
                        Ok((list, view, footing)) => {
                            s.failed = None;
                            s.groups = group(list);
                            if s.version == version {
                                s.view = view;
                            }
                            s.footing = Some(footing);
                            s.narrow();
                        }
                        Err(e) => s.failed = Some(e),
                    }
                });
            },
        );
    }
    /// Decide which lines are on show.
    fn narrow(&mut self) {
        let needle = fold(self.search.text.trim());
        let shown: Vec<usize> = (0..self.groups.len())
            .filter(|i| {
                let g = &self.groups[*i];
                g.matching(&self.view.languages, &needle, self.only)
                    .next()
                    .is_some()
            })
            .collect();
        let favourites = shown
            .iter()
            .filter(|i| self.groups[**i].is_favourite())
            .count();
        let headed = favourites > 0 && favourites < shown.len();
        self.lines.clear();
        for (n, i) in shown.into_iter().enumerate() {
            if headed && (n == 0 || n == favourites) {
                self.lines.push(Line::Head(n == 0));
            }
            self.lines.push(Line::Group(i));
        }
        self.version += 1;
    }
    fn save_languages(&self, ui: &Ui) {
        let languages = self.view.languages.clone();
        change_view(ui, move |view| {
            view.languages = languages;
            true
        });
    }

    fn movable(&self) -> bool {
        self.only == Only::All
            && self.search.text.trim().is_empty()
            && self.view.languages.is_empty()
    }
    /// Put a group before another one, or at the end of its part of the list.
    fn move_group(&mut self, ui: &mut Ui, from: usize, to: usize) {
        if !self.movable() {
            return;
        }
        self.landing = None;
        let Some(next) = reorder(&self.groups, from, to) else {
            return;
        };
        self.groups = next;
        self.narrow();
        let order: Vec<SourceId> = self
            .groups
            .iter()
            .flat_map(|g| &g.members)
            .map(|s| s.id)
            .collect();
        let extensions = ui.app.extensions().clone();
        let app = ui.app.clone();
        ui.act(
            async move { app.query(move |_| extensions.set_order(&order)).await },
            |_, (), _| {},
        );
    }

    fn focus(&mut self, tx: &mut Tx, line: usize) {
        let Some(Line::Group(i)) = self.lines.get(line) else {
            return;
        };
        self.cursor = Some(line);
        let key = self.groups[*i].key();
        tx.scroll_into_view(key.clone());
        tx.focus_when_shown(key, true);
    }
    fn keys(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let here = tx
            .focused()
            .and_then(|k| k.rsplit('/').next())
            .and_then(|k| {
                self.lines
                    .iter()
                    .position(|l| matches!(l, Line::Group(i) if self.groups[*i].key() == k))
            });
        let at = here.or(self.cursor);
        let is_group = |n: &usize| matches!(self.lines.get(*n), Some(Line::Group(_)));
        let up = |from: usize| (0..from).rev().find(is_group);
        let down = |from: usize| (from..self.lines.len()).find(is_group);
        let to = match e.key {
            Key::Up => at.map_or_else(|| down(0), up),
            Key::Down => at.map_or_else(|| down(0), |n| down(n + 1)),
            Key::Home => down(0),
            Key::End => up(self.lines.len()),
            _ => return false,
        };
        if e.mods.alt {
            // Carry the line along.
            if let (Some(Line::Group(from)), Some(Line::Group(to))) = (
                here.and_then(|n| self.lines.get(n)),
                to.and_then(|n| self.lines.get(n)),
            ) {
                let (from, to) = (*from, *to);
                let key = self.groups[from].key();
                self.move_group(ui, from, if to > from { to + 1 } else { to });
                tx.scroll_into_view(key.clone());
                tx.focus_when_shown(key, true);
            }
            return true;
        }
        if let Some(to) = to {
            self.focus(tx, to);
        }
        true
    }

    // ── Drawing ──────────────────────────────────────────────────────────────────────
    fn line(&self, ui: &Ui, n: usize, columns: Columns) -> El {
        match self.lines.get(n) {
            Some(Line::Head(favourites)) => {
                let title = t(if *favourites {
                    "sources-favourites"
                } else {
                    "sources-others"
                });
                el().w_full()
                    .pt(if n == 0 { 4. } else { 26. })
                    .pb(8.)
                    .child(
                        label(title, display(16., 620.), p().ink2)
                            .role("heading")
                            .level(2),
                    )
            }
            Some(Line::Group(i)) => self.group_line(ui, n, *i, columns),
            None => el(),
        }
    }
    fn group_line(&self, ui: &Ui, n: usize, i: usize, columns: Columns) -> El {
        let c = p();
        let g = &self.groups[i];
        let needle = fold(self.search.text.trim());
        let shown = g.matching(&self.view.languages, &needle, self.only);
        let Some(s) = member(shown.clone(), self.view.picked.get(&g.package).copied()) else {
            return el();
        };
        let id = s.id;
        let key = g.key();
        let verdict = Verdict::of(&s.health);
        let on = s.enabled && !g.off;
        let count = shown.clone().count();
        let languages = if count > 1 && columns.language {
            t_args("languages-count", &[("count", &count.to_string())])
        } else {
            language_name(&s.language)
        };
        let state = if on {
            health::line(&s.health)
        } else {
            t("sources-off").into_owned()
        };
        let detail = if columns.health {
            languages
        } else {
            format!("{languages} · {state}")
        };
        let mut face = line(key.clone())
            .role("button")
            .label(format!("{}, {detail}, {}", g.name, verdict.name()))
            .focusable(true)
            .cursor(Cursor::Pointer)
            .child(
                emblem(&self.art, g.icon.as_deref(), &g.name, 36.).opacity(if on {
                    1.
                } else {
                    0.45
                }),
            )
            .child(words(g.name.clone(), detail).opacity(if on { 1. } else { 0.55 }));
        if columns.health {
            face = face.child(
                row()
                    .w(columns.health_width)
                    .gap(9.)
                    .center_y()
                    .child(health::dot(verdict))
                    .child(
                        label(
                            state.clone(),
                            body(12.5, 480.),
                            if verdict.is_trouble() && on {
                                c.ink
                            } else {
                                c.ink2
                            },
                        )
                        .shrink()
                        .truncate()
                        .help_when_truncated(state),
                    ),
            );
        }
        if count > 1 && columns.language {
            let ids: Vec<SourceId> = shown.clone().map(|s| s.id).collect();
            let names = shown
                .map(|s| Cow::Owned(language_name(&s.language)))
                .collect();
            let now = ids.iter().position(|x| *x == id);
            let package = g.package.clone();
            face = face.child(select(
                ui,
                &format!("language-{id}"),
                t("language"),
                names,
                now,
                170.,
                move |ui, k| {
                    let (package, id) = (package.clone(), ids[k]);
                    screen(ui, |s, ui| {
                        s.view.picked.insert(package.clone(), id);
                        s.version += 1;
                        remember(ui, package, id);
                    });
                },
            ));
        } else if columns.language {
            face = face.child(el().w(170.));
        }
        let star = if s.favorite {
            (&icons::STAR_ON, "sources-unfavourite")
        } else {
            (&icons::STAR, "sources-favourite")
        };
        let favourite = s.favorite;
        face = face.child(tool_state(
            format!("{key}-star"),
            star.0,
            t(star.1),
            favourite,
            move |ui, _| set(ui, id, move |x, id| x.set_favorite(id, !favourite)),
        ));
        if columns.switch {
            let enabled = s.enabled;
            // One at rest for each line would shout louder than the names.
            let rest = if on && frame().hover { 0. } else { 1. };
            face = face.child(
                row()
                    .w(48.)
                    .center()
                    .group_opacity(rest, 1.)
                    .group_focus_within(key.clone())
                    .child(
                        switch(
                            format!("{key}-on"),
                            t(if enabled {
                                "sources-disable"
                            } else {
                                "sources-enable"
                            }),
                            on,
                            move |ui, on| {
                                set(ui, id, move |x, id| x.set_source_enabled(id, on));
                            },
                        )
                        .disabled(g.off)
                        .opacity(if g.off { 0.4 } else { 1. }),
                    ),
            );
        }
        let own = s.clone();
        face = face.child(tool(
            format!("{key}-more"),
            &icons::MORE,
            t("more"),
            move |ui, tx| {
                let at = tx.press_point().map_or((0., 0.), |e| (e.x, e.y));
                menu(ui, own.clone(), i, at);
            },
        ));
        if self.landing == Some(i) {
            face = face.child(
                el().pin(Some(0.), Some(-1.5), Some(0.), None)
                    .h(3.)
                    .fill(c.accent)
                    .inert(),
            );
        }
        let own = s.clone();
        let part = g.is_favourite();
        let movable = self.movable();
        face = face
            .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                screen(ui, |s, _| s.cursor = Some(n));
                if tx.mods().cmd {
                    ui.open_tab(Route::Source(id), false)
                } else {
                    ui.go(Route::Source(id))
                }
            })
            .on_middle_press(move |ui: &mut Ui| ui.open_tab(Route::Source(id), false))
            .on_secondary_press(move |ui: &mut Ui, at, _| menu(ui, own.clone(), i, (at.x, at.y)));
        if movable {
            face = face
                .draggable(move |_: &Ui| Some(DragPayload::new(Moved(i))))
                .drag_preview_label(g.name.clone())
                .accepts_payload(move |ui: &Ui, payload| {
                    // Favourites stay among favourites.
                    let from = payload.downcast_ref::<Moved>().map(|m| m.0);
                    from.and_then(|f| ui.screen::<Self>()?.groups.get(f))
                        .is_some_and(|g| g.is_favourite() == part)
                })
                .on_payload_hover(move |ui: &mut Ui, hover, _| {
                    screen(ui, |s, _| {
                        s.landing = (hover.phase() != rune::PayloadHoverPhase::Leave).then_some(i)
                    });
                })
                .on_payload_drop_as(move |ui: &mut Ui, moved: &Moved, _, _| {
                    let from = moved.0;
                    screen(ui, |s, ui| {
                        s.move_group(ui, from, if from < i { i + 1 } else { i })
                    });
                });
        }
        face
    }
    fn bar(&self, ui: &Ui) -> Vec<El> {
        let mut out = vec![
            field(
                Field {
                    key: "sources-search",
                    glyph: Some(&icons::SEARCH),
                    hint: t("sources-search"),
                    edit: &self.search,
                }
                .search(),
                |ui: &mut Ui| ui.edit::<Self>(|s| &mut s.search),
                |ui, _| screen(ui, |s, _| s.narrow()),
                |ui, tx| {
                    screen(ui, |s, _| {
                        let first = s.lines.iter().position(|l| matches!(l, Line::Group(_)));
                        if let Some(first) = first {
                            s.focus(tx, first);
                        }
                    })
                },
            )
            .min_w(180.)
            .max_w(380.),
        ];
        if frame().phone() {
            let active = self.only != Only::All || !self.view.languages.is_empty();
            out.push(crate::overlay::options(
                "sources-filter",
                "filters",
                active,
                |ui| ui.screen::<Self>().map_or_else(Vec::new, |s| s.filters(ui)),
            ));
        } else {
            out.extend(self.filters(ui));
        }
        out
    }
    fn filters(&self, ui: &Ui) -> Vec<El> {
        let mut out = Vec::new();
        let all = languages(&self.groups);
        if all.len() > 1 || !self.view.languages.is_empty() {
            let wanted = &self.view.languages;
            let caption = match wanted.as_slice() {
                [] => t("sources-all-languages").into_owned(),
                [one] => language_name(one),
                many => t_args("languages-count", &[("count", &many.len().to_string())]),
            };
            let choices = language_choices(all, wanted);
            out.push(pick_many(
                ui,
                "sources-languages",
                caption,
                choices,
                !wanted.is_empty(),
                220.,
                |ui, code| {
                    let code = code.to_owned();
                    screen(ui, |s, ui| {
                        let list = &mut s.view.languages;
                        match list.iter().position(|l| *l == code) {
                            Some(i) => drop(list.remove(i)),
                            None => list.push(code),
                        }
                        s.narrow();
                        s.save_languages(ui);
                    });
                },
            ));
        }
        let only = self.only;
        let pick = |key: &'static str, title: &'static str, what: Only| {
            chip(key, t(title), only == what, move |ui, _| {
                screen(ui, |s, _| {
                    s.only = if s.only == what { Only::All } else { what };
                    s.narrow();
                });
            })
        };
        out.push(pick(
            "only-favourites",
            "sources-favourites",
            Only::Favourites,
        ));
        out.push(pick("only-trouble", "sources-trouble", Only::Trouble));
        out
    }
}
/// Prefer the last selection, then a favourite, the interface language or English.
fn member<'a>(
    shown: impl Iterator<Item = &'a SourceInfo>,
    picked: Option<SourceId>,
) -> Option<&'a SourceInfo> {
    let own = sumiya_i18n::current().tag();
    shown.min_by_key(|s| {
        if Some(s.id) == picked {
            0
        } else if s.favorite {
            1
        } else if s.language == own {
            2
        } else if s.language == "en" {
            3
        } else {
            4
        }
    })
}
/// The groups with one of them moved before another. Nothing when that changes nothing,
/// or when it would leave its part of the list.
fn reorder(groups: &[Group], from: usize, to: usize) -> Option<Vec<Group>> {
    let moving = groups.get(from)?;
    let first = groups
        .iter()
        .position(|g| g.is_favourite() == moving.is_favourite())?;
    let end = groups
        .iter()
        .rposition(|g| g.is_favourite() == moving.is_favourite())?
        + 1;
    let to = to.clamp(first, end);
    if to == from || to == from + 1 {
        return None;
    }
    let mut out = groups.to_vec();
    let one = out.remove(from);
    out.insert(if to > from { to - 1 } else { to }, one);
    Some(out)
}
/// What a line has room for, from the most to the least useful.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Columns {
    health: bool,
    health_width: f32,
    language: bool,
    switch: bool,
}
impl Columns {
    fn of(width: f32) -> Self {
        Self {
            switch: width > 420.,
            language: width > 540.,
            health: width > 820.,
            health_width: (width * 0.27).clamp(210., 340.),
        }
    }
}
fn set(
    ui: &mut Ui,
    id: SourceId,
    change: impl FnOnce(&sumiya_extensions::Extensions, SourceId) -> sumiya_core::Result<()>
    + Send
    + 'static,
) {
    let extensions = ui.app.extensions().clone();
    let app = ui.app.clone();
    ui.act(
        async move { app.query(move |_| change(&extensions, id)).await },
        |_, (), _| {},
    );
}
fn menu(ui: &mut Ui, s: SourceInfo, i: usize, at: (f32, f32)) {
    let (id, on, favourite) = (s.id, s.enabled, s.favorite);
    let can_move = |to: usize| {
        ui.screen::<SourcesScreen>().is_some_and(|s| {
            s.movable()
                && s.groups
                    .get(to)
                    .is_some_and(|next| next.is_favourite() == s.groups[i].is_favourite())
        })
    };
    let (first, second, third) = (s.clone(), s.clone(), s.clone());
    let nudge = move |by: isize| {
        move |ui: &mut Ui, _: &mut Tx| {
            screen(ui, |s, ui| {
                s.move_group(ui, i, if by < 0 { i.saturating_sub(1) } else { i + 2 })
            });
        }
    };
    let items = vec![
        Item::new("source-open", t("sources-browse"), move |ui, _| {
            ui.go(Route::Source(id))
        })
        .glyph(&icons::OPEN),
        Item::new("source-tab", t("open-in-new-tab"), move |ui, _| {
            ui.open_tab(Route::Source(id), false)
        })
        .in_tab(),
        Item::rule(),
        Item::new(
            "source-star",
            t(if favourite {
                "sources-unfavourite"
            } else {
                "sources-favourite"
            }),
            move |ui, _| set(ui, id, move |x, id| x.set_favorite(id, !favourite)),
        )
        .glyph(&icons::STAR),
        Item::new("source-up", t("move-up"), nudge(-1))
            .glyph(&icons::UP)
            .hint("Alt+↑")
            .enabled(i > 0 && can_move(i - 1)),
        Item::new("source-down", t("move-down"), nudge(1))
            .glyph(&icons::DOWN)
            .hint("Alt+↓")
            .enabled(can_move(i + 1)),
        Item::new(
            "source-switch",
            t(if on {
                "sources-disable"
            } else {
                "sources-enable"
            }),
            move |ui, _| set(ui, id, move |x, id| x.set_source_enabled(id, !on)),
        )
        .glyph(if on { &icons::PAUSE } else { &icons::PLAY }),
        Item::rule(),
        Item::new(
            "source-preferences",
            t("sources-preferences"),
            move |ui, _| Preferences::open(ui, first.clone()),
        )
        .glyph(&icons::SETTINGS)
        .enabled(s.configurable),
        Item::new("source-check", t("sources-verify"), move |ui, _| {
            Check::open(ui, second.clone(), |_, _| {})
        })
        .glyph(&icons::GLOBE),
        Item::new("source-test", t("sources-diagnose"), move |ui, _| {
            diagnose(ui, third.clone())
        })
        .glyph(&icons::PULSE),
        Item::rule(),
        Item::new(
            "source-extension",
            t("sources-to-extension"),
            move |ui, _| super::extensions::show(ui, s.package.clone()),
        )
        .glyph(&icons::EXTENSIONS),
    ];
    ui.overlays().context_menu(at.0, at.1, items);
}
/// The mark of an extension. Without a picture, its initial.
pub fn emblem(art: &Art, url: Option<&str>, name: &str, side: f32) -> El {
    let c = p();
    let face = el()
        .size(side, side)
        .radius(4.)
        .clip_rounded(4.)
        .a11y_hidden();
    if let Some(picture) = url.and_then(|u| art.get(u, side)) {
        return face.child(
            el().key("mark")
                .absolute(0., 0.)
                .size(side, side)
                .pixels_fit(picture, rune::SurfaceFit::Fill)
                .transition(transition(false)),
        );
    }
    let initial: String = name
        .chars()
        .find(|ch| ch.is_alphanumeric())
        .map(|ch| ch.to_uppercase().collect())
        .unwrap_or_default();
    face.fill(c.raised)
        .center()
        .child(label(initial, display(side * 0.5, 650.), c.ink2))
}

impl HasArt for SourcesScreen {
    fn art(&mut self) -> &mut Art {
        &mut self.art
    }
}
impl Screen for SourcesScreen {
    fn title(&self, _: &Ui) -> String {
        t("nav-sources").into_owned()
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        const MAX: f32 = 1180.;
        let g = gutter(MAX);
        let width = room() - 2. * g;
        let sheet = |body: El| Sheet::new(t("nav-sources"), body).max(MAX);
        if let Some(e) = &self.failed {
            return sheet(trouble(e, g, |ui, _| screen(ui, |s, ui| s.load(ui)))).build();
        }
        let Some(footing) = self.footing else {
            return sheet(col().w_full().px(g).child(skeleton())).build();
        };
        if footing.extensions == 0 {
            return sheet(scroller(
                "sources-start",
                el().w_full()
                    .px(g)
                    .pt(20.)
                    .pb(40.)
                    .child(start::begin(ui, footing)),
            ))
            .build();
        }
        let columns = Columns::of(width);
        let shown = self
            .lines
            .iter()
            .filter(|l| matches!(l, Line::Group(_)))
            .count();
        let mut content = col().w_full().px(g).pb(40.);
        if let Some(banner) = barrier_note(ui) {
            content = content.child(el().w_full().pb(14.).child(banner));
        }
        content = if shown == 0 {
            content.child(el().w_full().pt(60.).child(empty(
                t("sources-none-found"),
                "",
                vec![button("sources-reset", t("filter-clear")).on(|ui, _| {
                    screen(ui, |s, ui| {
                        s.search = TextEdit::new("");
                        s.only = Only::All;
                        s.view.languages.clear();
                        s.narrow();
                        s.save_languages(ui);
                    });
                })],
                false,
            )))
        } else {
            content.child(rows(
                self.lines.len(),
                line_height(),
                (self.version, self.lines.len()),
                |ui, n| {
                    let Some(s) = ui.screen::<Self>() else {
                        return n.to_string();
                    };
                    match s.lines.get(n) {
                        Some(Line::Group(i)) => s.groups[*i].key(),
                        _ => format!("head-{n}"),
                    }
                },
                move |ui, n| {
                    ui.screen::<Self>()
                        .map_or_else(el, |s| s.line(ui, n, columns))
                },
            ))
        };
        let list =
            scroller_at("sources-list", &self.place, content).on_key(|ui: &mut Ui, e, tx| {
                ui.with::<Self, _>(|s, ui| s.keys(ui, e, tx))
                    .unwrap_or(false)
            });
        if frame().mobile {
            return sheet(list)
                .count(shown)
                .tool(tool(
                    "search-everywhere",
                    &icons::SEARCH,
                    t("search-everywhere"),
                    |ui, _| ui.go(Route::Search(String::new())),
                ))
                .tool(tool(
                    "to-extensions",
                    &icons::EXTENSIONS,
                    t("nav-extensions"),
                    |ui, _| ui.go(Route::Extensions),
                ))
                .bar(self.bar(ui))
                .build();
        }
        sheet(list)
            .count(shown)
            .tool(
                button("search-everywhere", t("search-everywhere"))
                    .primary()
                    .glyph(&icons::EXPLORE)
                    .on(|ui, _| ui.go(Route::Search(String::new()))),
            )
            .tool(
                button("to-extensions", t("nav-extensions"))
                    .glyph(&icons::EXTENSIONS)
                    .on(|ui, _| ui.start(Route::Extensions)),
            )
            .bar(self.bar(ui))
            .build()
    }
    fn event(&mut self, _: &mut Ui, event: &Event) {
        // The next tick reloads the list once any current load has finished.
        if matches!(event, Event::Extensions | Event::SourceHealth(_)) {
            self.stale = true;
        }
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let find = matches!(e.key, Key::Command('f')) && !e.mods.shift;
        if find || (!tx.text_focused() && matches!(&e.key, Key::Text(s) if s == "/")) {
            tx.focus("sources-search", true);
            tx.select_all_text("sources-search");
            return true;
        }
        if tx.text_focused() {
            return match e.key {
                Key::Down => {
                    if let Some(first) = self.lines.iter().position(|l| matches!(l, Line::Group(_)))
                    {
                        self.focus(tx, first);
                    }
                    true
                }
                Key::Escape => {
                    tx.blur();
                    true
                }
                _ => false,
            };
        }
        tx.focused().is_none() && self.keys(ui, e, tx)
    }
    fn tick(&mut self, ui: &mut Ui, _: &mut Tx) -> bool {
        if self.stale && !self.busy {
            self.load(ui);
        }
        let ctx = self.ctx.clone();
        self.art.fetch::<Self>(ui, &ctx);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::SourceHealth;

    fn one(id: i64, name: &str, favorite: bool, order: i64) -> Group {
        let source = SourceInfo {
            id: SourceId(id),
            package: PackageName(name.into()),
            name: name.into(),
            language: "en".into(),
            version: 1,
            configurable: false,
            latest: true,
            favorite,
            enabled: true,
            order,
            health: SourceHealth::default(),
        };
        Group {
            package: source.package.clone(),
            name: name.into(),
            members: vec![source],
            icon: None,
            off: false,
        }
    }
    fn names(groups: &[Group]) -> Vec<&str> {
        groups.iter().map(|g| g.name.as_str()).collect()
    }

    #[test]
    fn a_group_opens_the_language_that_matched_all_filters() {
        let _turn = crate::speak("en");
        let mut group = one(1, "Site", true, 1);
        let mut italian = group.members[0].clone();
        italian.id = SourceId(2);
        italian.language = "it".into();
        italian.favorite = false;
        italian.health.last_failure = Some(sumiya_core::Timestamp(1));
        group.members.push(italian);
        let picked = Some(SourceId(1));
        assert_eq!(
            member(group.matching(&[], "", Only::Trouble), picked)
                .unwrap()
                .id,
            SourceId(2)
        );
        let query = fold(&language_name("it"));
        assert_eq!(
            member(group.matching(&[], &query, Only::All), picked)
                .unwrap()
                .id,
            SourceId(2)
        );
        assert!(
            group
                .matching(&["en".into()], "", Only::Trouble)
                .next()
                .is_none()
        );
        assert!(
            group
                .matching(&["it".into()], "", Only::Favourites)
                .next()
                .is_none()
        );
        assert!(
            group
                .matching(&["en".into()], &query, Only::All)
                .next()
                .is_none()
        );
    }
    #[test]
    fn a_line_moves_only_within_its_part() {
        let list = [
            one(1, "A", true, 1),
            one(2, "B", true, 2),
            one(3, "C", false, 3),
            one(4, "D", false, 4),
            one(5, "E", false, 5),
        ];
        assert_eq!(
            names(&reorder(&list, 4, 2).unwrap()),
            ["A", "B", "E", "C", "D"]
        );
        assert_eq!(
            names(&reorder(&list, 2, 5).unwrap()),
            ["A", "B", "D", "E", "C"]
        );
        // Towards the favourites it stops at the first of the others.
        assert_eq!(
            names(&reorder(&list, 3, 0).unwrap()),
            ["A", "B", "D", "C", "E"]
        );
        assert_eq!(
            names(&reorder(&list, 0, 4).unwrap()),
            ["B", "A", "C", "D", "E"]
        );
        assert!(
            reorder(&list, 2, 2).is_none()
                && reorder(&list, 2, 3).is_none()
                && reorder(&list, 9, 0).is_none()
        );
        assert!(
            reorder(&list, 2, 0).is_none(),
            "already the first of its part"
        );
    }
}
