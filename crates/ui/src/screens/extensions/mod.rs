//! Repositories, what they offer, and what is installed.
mod detail;
mod remove;
mod repos;

pub use repos::AddRepository;

use super::{
    Ctx,
    library::trouble,
    online::{
        Barrier, Split,
        art::{Art, HasArt},
        barrier, barrier_note, change_view, faces, language_choices, start,
    },
    sources::emblem,
};
use crate::{Route, Ui, kit::*, state::Screen};
use rune::{Key, KeyEvent, TextEdit};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Mutex, PoisonError},
};
use sumiya_core::{Error, Event, NoticeLevel, PackageName, RepoId, Repository, Result};
use sumiya_extensions::{Available, CatalogQuery, ContentWarning};
use sumiya_i18n::{language_name, t, t_args};
use sumiya_services::online::{Extension, Footing, Installing, SourcesView};

const PANEL: f32 = 420.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Installed,
    Available,
    Repositories,
}

/// An offer belongs to the repository whose certificate the reader is inspecting.
/// Only an installed extension can be addressed just by its package.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Open {
    Installed(PackageName),
    Offer(RepoId, PackageName),
}
impl Open {
    fn offer<'a>(&self, offers: &'a [Available]) -> Option<&'a Available> {
        let Self::Offer(repo, package) = self else {
            return None;
        };
        offers
            .iter()
            .find(|a| a.repo == *repo && a.package == *package)
    }
}
pub struct ExtensionsScreen {
    ctx: Ctx,
    tab: Tab,
    installed: Vec<Extension>,
    repos: Vec<Repository>,
    /// Everything the repositories offer that the filters leave.
    offers: Vec<Available>,
    /// Languages of the whole catalogue, the most frequent first.
    languages: Vec<(String, usize)>,
    view: SourcesView,
    repo: Option<RepoId>,
    fresh_only: bool,
    search: TextEdit,
    loaded: bool,
    failed: Option<Error>,
    /// Places in `installed` that match the text.
    shown: Vec<usize>,
    version: u64,
    asked: u64,
    /// The extension whose details are open.
    open: Option<Open>,
    measured: bool,
    stale: bool,
    busy: bool,
    /// Repositories being asked for news.
    refreshing: bool,
    places: [Place; 3],
    art: Art,
}

/// The extension the next page opens on.
static PRESET: Mutex<Option<PackageName>> = Mutex::new(None);
/// Go to an extension, wherever one is.
pub fn show(ui: &mut Ui, package: PackageName) {
    if *ui.route() == Route::Extensions {
        screen(ui, |s, ui| {
            s.tab = Tab::Installed;
            if !s.search.text.is_empty() {
                s.search = TextEdit::new("");
                s.narrow(ui);
            }
            s.open = Some(Open::Installed(package));
            s.measure(ui);
        });
        return;
    }
    *PRESET.lock().unwrap_or_else(PoisonError::into_inner) = Some(package);
    ui.go(Route::Extensions);
}
fn screen(ui: &mut Ui, f: impl FnOnce(&mut ExtensionsScreen, &mut Ui)) {
    ui.with::<ExtensionsScreen, _>(f);
}

impl ExtensionsScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx) -> Self {
        let mut s = Self {
            ctx,
            tab: Tab::default(),
            installed: Vec::new(),
            repos: Vec::new(),
            offers: Vec::new(),
            languages: Vec::new(),
            view: SourcesView::default(),
            repo: None,
            fresh_only: false,
            search: TextEdit::new(""),
            loaded: false,
            failed: None,
            shown: Vec::new(),
            version: 0,
            asked: 0,
            open: PRESET
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .map(Open::Installed),
            measured: false,
            stale: false,
            busy: false,
            refreshing: false,
            places: Default::default(),
            art: Art::default(),
        };
        s.load(ui);
        s
    }
    fn load(&mut self, ui: &mut Ui) {
        self.stale = false;
        self.busy = true;
        let (app, page) = (ui.app.clone(), self.ctx.page);
        let extensions = app.extensions().clone();
        let work = async move {
            let installed = app.installed_extensions().await?;
            let view = app.sources_view().await?;
            let (repos, languages) = app
                .query(move |_| {
                    Ok((
                        extensions.repositories()?,
                        languages(&extensions.available(&CatalogQuery::default())?),
                    ))
                })
                .await?;
            Ok((installed, view, repos, languages))
        };
        ui.work(&self.ctx.scope, work, move |ui, result: Result<_>, _| {
            ui.with_page::<Self, _>(page, |s, ui| {
                s.busy = false;
                match result {
                    Ok((installed, view, repos, languages)) => {
                        s.failed = None;
                        s.installed = installed;
                        s.languages = languages;
                        s.repos = repos;
                        s.repo = s.repo.filter(|id| s.repos.iter().any(|r| r.id == *id));
                        if !s.loaded {
                            s.view = view;
                            // Nothing installed yet: what can be is more use.
                            if s.installed.is_empty() && !s.repos.is_empty() {
                                s.tab = Tab::Available;
                            }
                        }
                        s.loaded = true;
                        s.narrow(ui);
                        s.measure(ui);
                    }
                    Err(e) => s.failed = Some(e),
                }
            });
        });
    }
    /// Apply the text and the filters to both lists.
    fn narrow(&mut self, ui: &mut Ui) {
        let needle = sumiya_core::text::fold(self.search.text.trim());
        self.shown = (0..self.installed.len())
            .filter(|i| {
                let e = &self.installed[*i].installed;
                needle.is_empty()
                    || sumiya_core::text::fold(&e.name).contains(&needle)
                    || e.sources
                        .iter()
                        .any(|s| sumiya_core::text::fold(&s.name).contains(&needle))
            })
            .collect();
        // Those with news first.
        self.shown.sort_by_key(|i| !waits(&self.installed[*i]));
        if let Some(Open::Installed(package)) = &self.open
            && !self
                .shown
                .iter()
                .any(|&i| self.installed[i].installed.package == *package)
        {
            self.open = None;
        }
        self.version += 1;
        self.asked += 1;
        let (asked, page) = (self.asked, self.ctx.page);
        let query = CatalogQuery {
            text: self.search.text.trim().to_owned(),
            languages: self.view.offered_languages.clone(),
            repo: self.repo,
            hide_adult: self.view.hide_adult,
            only_updates: false,
        };
        let fresh = self.fresh_only;
        let installed = (fresh && self.repos.len() > 1).then(|| {
            self.installed
                .iter()
                .map(|e| e.installed.package.clone())
                .collect::<std::collections::HashSet<_>>()
        });
        let (app, extensions) = (ui.app.clone(), ui.app.extensions().clone());
        let work = async move {
            app.query(move |_| {
                let mut list = extensions.available(&query)?;
                if fresh {
                    list.retain(|a| {
                        a.installed.is_none()
                            && installed
                                .as_ref()
                                .is_none_or(|own| !own.contains(&a.package))
                    });
                }
                Ok(list)
            })
            .await
        };
        ui.work(&self.ctx.scope, work, move |ui, result, _| {
            ui.with_page::<Self, _>(page, |s, ui| {
                if s.asked != asked {
                    return;
                }
                match result {
                    Ok(list) => {
                        s.offers = list;
                        if let Some(open @ Open::Offer(..)) = &s.open
                            && open.offer(&s.offers).is_none()
                        {
                            s.open = None;
                        }
                        s.version += 1;
                    }
                    Err(e) => ui.report(&e),
                }
            });
        });
    }
    fn updates(&self) -> Vec<(RepoId, PackageName)> {
        self.installed
            .iter()
            .filter(|e| waits(e))
            .map(|e| (e.installed.repo, e.installed.package.clone()))
            .collect()
    }
    fn repository(&self, id: RepoId) -> Option<&Repository> {
        self.repos.iter().find(|r| r.id == id)
    }

    // ── Drawing ──────────────────────────────────────────────────────────────────────
    fn list(&self, ui: &Ui, width: f32, (left, right): (f32, f32)) -> El {
        let mut content = col().w_full().pl(left).pr(right).pb(40.);
        if let Some(banner) = barrier_note(ui) {
            content = content.child(el().w_full().pb(14.).child(banner));
        }
        let place = &self.places[self.tab as usize];
        content = match self.tab {
            Tab::Installed => {
                if self.installed.is_empty() {
                    let go = button("to-available", t("extensions-browse"))
                        .primary()
                        .glyph(&icons::EXTENSIONS)
                        .on(|ui, _| screen(ui, |s, _| s.tab = Tab::Available));
                    content.child(el().w_full().pt(60.).child(empty(
                        t("extensions-none"),
                        t("extensions-none-hint"),
                        vec![go],
                        false,
                    )))
                } else if self.shown.is_empty() {
                    content.child(el().w_full().pt(60.).child(empty(
                        t("empty-extensions-filter"),
                        "",
                        Vec::new(),
                        false,
                    )))
                } else {
                    content.children(self.news(ui)).child(rows(
                        self.shown.len(),
                        line_height(),
                        (0, self.version, self.shown.len()),
                        |ui, n| {
                            ui.screen::<Self>()
                                .and_then(|s| s.installed.get(*s.shown.get(n)?))
                                .map_or_else(
                                    || n.to_string(),
                                    |e| format!("extension-{}", e.installed.package),
                                )
                        },
                        move |ui, n| {
                            ui.screen::<Self>()
                                .and_then(|s| {
                                    Some(s.installed_line(
                                        ui,
                                        s.installed.get(*s.shown.get(n)?)?,
                                        width,
                                    ))
                                })
                                .unwrap_or_else(el)
                        },
                    ))
                }
            }
            Tab::Available => {
                if self.offers.is_empty() {
                    let filtered = !self.search.text.trim().is_empty()
                        || !self.view.offered_languages.is_empty()
                        || self.repo.is_some()
                        || self.fresh_only
                        || self.view.hide_adult;
                    let reset = filtered.then(|| {
                        button("offers-reset", t("filter-clear")).on(|ui, _| {
                            screen(ui, |s, ui| {
                                s.search = TextEdit::new("");
                                s.view.offered_languages.clear();
                                s.view.hide_adult = false;
                                s.repo = None;
                                s.fresh_only = false;
                                change_view(ui, |view| {
                                    view.offered_languages.clear();
                                    view.hide_adult = false;
                                    true
                                });
                                s.narrow(ui);
                            });
                        })
                    });
                    content.child(el().w_full().pt(60.).child(empty(
                        t("empty-extensions-filter"),
                        "",
                        reset.into_iter().collect(),
                        false,
                    )))
                } else {
                    content.child(rows(
                        self.offers.len(),
                        line_height(),
                        (1, self.version, self.offers.len()),
                        |ui, n| {
                            ui.screen::<Self>()
                                .and_then(|s| s.offers.get(n))
                                .map_or_else(
                                    || n.to_string(),
                                    |a| format!("offer-{}-{}", a.repo, a.package),
                                )
                        },
                        move |ui, n| {
                            ui.screen::<Self>()
                                .and_then(|s| Some(s.offer_line(ui, s.offers.get(n)?, width)))
                                .unwrap_or_else(el)
                        },
                    ))
                }
            }
            Tab::Repositories => content.child(self.repositories(width)),
        };
        scroller_at(format!("extensions-{}", self.tab as usize), place, content)
    }
    /// What is new, and whether it comes by itself.
    fn news(&self, ui: &Ui) -> Vec<El> {
        let mut out = Vec::new();
        let list = self.updates();
        if !list.is_empty() && barrier(ui).is_none() {
            let running = list.iter().any(|(_, p)| ui.app.installing(p).is_some());
            let text = t_args("extensions-waiting", &[("count", &list.len().to_string())]);
            let action = button("update-all", t("extensions-update-all"))
                .primary()
                .glyph(&icons::REFRESH)
                .busy(running)
                .disabled(running)
                .on(move |ui, _| update_all(ui, list.clone()));
            out.push(el().w_full().pb(6.).child(note(
                "extension-news",
                &icons::UPDATES,
                text,
                Some(action),
            )));
        }
        out.push(
            option(
                t("extensions-automatic"),
                t("extensions-automatic-hint"),
                switch(
                    "extensions-automatic",
                    t("extensions-automatic"),
                    ui.settings().updates.extensions,
                    |ui, on| ui.change(|s| s.updates.extensions = on),
                ),
            )
            .border_sides([0., 0., 1., 0.], p().line),
        );
        out
    }

    fn row(
        &self,
        key: String,
        target: Open,
        icon_url: Option<&str>,
        name: &str,
        detail: String,
        dim: bool,
    ) -> El {
        let open = self.open.as_ref() == Some(&target);
        let face = line(key)
            .role("button")
            .label(format!("{name}, {detail}"))
            .focusable(true)
            .a11y_selected(open)
            .cursor(Cursor::Pointer)
            .child(emblem(&self.art, icon_url, name, 38.).opacity(if dim { 0.45 } else { 1. }))
            .child(words(name.to_owned(), detail).opacity(if dim { 0.6 } else { 1. }));
        faces::opened(face, open).on_press(move |ui: &mut Ui| {
            screen(ui, |s, ui| {
                s.open = (s.open.as_ref() != Some(&target)).then(|| target.clone());
                s.measure(ui);
            });
        })
    }
    fn installed_line(&self, ui: &Ui, e: &Extension, width: f32) -> El {
        let c = p();
        let i = &e.installed;
        let mut detail = vec![speech(i.sources.iter().map(|s| s.language.as_str()))];
        if !i.enabled {
            detail.insert(0, t("extension-off").into_owned());
        }
        if i.pinned {
            detail.push(t_args(
                "extension-pinned-at",
                &[("version", &i.version_name)],
            ));
        } else {
            detail.push(i.version_name.clone());
        }
        if !e.offered {
            detail.push(t("extensions-obsolete").into_owned());
        }
        let mut face = self.row(
            format!("extension-{}", i.package),
            Open::Installed(i.package.clone()),
            e.icon.as_deref(),
            &i.name,
            detail.join(" · "),
            !i.enabled,
        );
        if width > 560. {
            face = face.children(warning_tag(i.warning));
        }
        let tail = match ui.app.installing(&i.package) {
            Some(now) => progress(now, &i.package, width),
            None => match i.update.as_ref().filter(|_| waits(e)) {
                Some(new) => {
                    let (repo, package) = (i.repo, i.package.clone());
                    button(format!("update-{package}"), t("update"))
                        .disabled(barrier(ui).is_some())
                        .on(move |ui, _| install(ui, repo, package.clone(), Install::Update))
                        .help(t_args(
                            "extension-update-to",
                            &[("version", &new.version_name)],
                        ))
                }
                None => chevron(),
            },
        };
        face.child(tail)
            .pr(if width > 560. { 8. } else { 2. })
            .border_sides([0., 0., 1., 0.], c.line)
    }
    fn offer_line(&self, ui: &Ui, a: &Available, width: f32) -> El {
        let mut detail = vec![speech(a.sources.iter().map(|s| s.language.as_str()))];
        if a.sources.len() > 1 {
            detail.push(t_args(
                "sources-count",
                &[("count", &a.sources.len().to_string())],
            ));
        }
        detail.push(a.version_name.clone());
        if self.repos.len() > 1
            && let Some(repo) = self.repository(a.repo)
        {
            detail.push(repo.name.clone());
        }
        let mut face = self.row(
            format!("offer-{}-{}", a.repo, a.package),
            Open::Offer(a.repo, a.package.clone()),
            a.icon.as_deref(),
            &a.name,
            detail.join(" · "),
            !a.supported,
        );
        if width > 560. {
            face = face.children(warning_tag(a.warning));
        }
        face.child(self.offer_action(ui, a, width)).pr(8.)
    }
    /// The one thing to do with an offer, or how far it is.
    fn offer_action(&self, ui: &Ui, a: &Available, width: f32) -> El {
        let c = p();
        if let Some(now) = ui.app.installing(&a.package) {
            return progress(now, &a.package, width);
        }
        if a.installed.is_none()
            && self.repos.len() > 1
            && self
                .installed
                .iter()
                .any(|e| e.installed.package == a.package && e.installed.repo != a.repo)
        {
            return label(t("extensions-installed-one"), body(12.5, 500.), c.ink3)
                .nowrap()
                .help(t("error-extension-owner"));
        }
        let (repo, package) = (a.repo, a.package.clone());
        let blocked = barrier(ui).is_some();
        match a.installed {
            Some(_)
                if a.update
                    && self.installed.iter().any(|e| {
                        e.installed.repo == repo && e.installed.package == package && waits(e)
                    }) =>
            {
                button(format!("update-{package}"), t("update"))
                    .disabled(blocked)
                    .on(move |ui, _| install(ui, repo, package.clone(), Install::Update))
            }
            Some(_) => row()
                .gap(6.)
                .center_y()
                .pr(5.)
                .child(icon(&icons::CHECK, 14.).color(c.accent_ink))
                .child(
                    label(
                        t("extensions-installed-one"),
                        body(12.5, 600.),
                        c.accent_ink,
                    )
                    .nowrap(),
                ),
            None if !a.supported => label(t("extension-too-new"), body(12.5, 500.), c.ink3)
                .nowrap()
                .help(t("extensions-unsupported")),
            None => button(format!("install-{package}"), t("install"))
                .disabled(blocked)
                .on(move |ui, _| install(ui, repo, package.clone(), Install::New)),
        }
    }

    fn bar(&self, ui: &Ui) -> Vec<El> {
        let count = |key: &str, n: usize| -> Cow<'static, str> {
            if n == 0 || frame().phone() {
                t(key)
            } else {
                Cow::Owned(format!("{} · {}", t(key), sumiya_i18n::number(n as f64)))
            }
        };
        let offered: usize = self.repos.iter().map(|r| r.extensions as usize).sum();
        let names = [
            count("extensions-installed", self.installed.len()),
            count("extensions-available", offered),
            count("repository-title", self.repos.len()),
        ];
        let narrow = room() < 700.;
        let mut out = vec![segmented(
            "extensions-tab",
            &names,
            Some(self.tab as usize),
            if narrow { 122. } else { 140. },
            |ui, i| {
                screen(ui, |s, _| {
                    s.tab = [Tab::Installed, Tab::Available, Tab::Repositories][i];
                    s.open = None;
                });
            },
        )];
        if self.tab == Tab::Repositories {
            return out;
        }
        out.push(
            field(
                Field {
                    key: "extensions-search",
                    glyph: Some(&icons::SEARCH),
                    hint: t("extensions-search"),
                    edit: &self.search,
                }
                .search(),
                |ui: &mut Ui| ui.edit::<Self>(|s| &mut s.search),
                |ui, _| screen(ui, |s, ui| s.narrow(ui)),
                |_, _| {},
            )
            .min_w(180.)
            .max_w(touch(360., 4000.)),
        );
        if self.tab == Tab::Available {
            if frame().phone() {
                out.push(crate::overlay::options(
                    "extensions-filter",
                    "filters",
                    self.repo.is_some() || !self.view.offered_languages.is_empty(),
                    |ui| ui.screen::<Self>().map_or_else(Vec::new, |s| s.filters(ui)),
                ));
            } else {
                out.extend(self.filters(ui));
            }
        }
        out
    }
    fn filters(&self, ui: &Ui) -> Vec<El> {
        let mut out = Vec::new();
        let wanted = &self.view.offered_languages;
        let caption = match wanted.as_slice() {
            [] => t("sources-all-languages").into_owned(),
            [one] => language_name(one),
            many => t_args("languages-count", &[("count", &many.len().to_string())]),
        };
        let choices = language_choices(self.languages.iter().cloned(), wanted);
        out.push(pick_many(
            ui,
            "offer-languages",
            caption,
            choices,
            !wanted.is_empty(),
            220.,
            |ui, code| {
                let code = code.to_owned();
                screen(ui, |s, ui| {
                    let list = &mut s.view.offered_languages;
                    match list.iter().position(|l| *l == code) {
                        Some(i) => drop(list.remove(i)),
                        None => list.push(code),
                    }
                    let languages = list.clone();
                    change_view(ui, move |view| {
                        view.offered_languages = languages;
                        true
                    });
                    s.narrow(ui);
                });
            },
        ));
        if self.repos.len() > 1 {
            let names = std::iter::once(t("repository-all"))
                .chain(self.repos.iter().map(|r| Cow::Owned(r.name.clone())))
                .collect();
            let ids: Vec<RepoId> = self.repos.iter().map(|r| r.id).collect();
            let now = self
                .repo
                .and_then(|id| ids.iter().position(|i| *i == id))
                .map_or(0, |i| i + 1);
            out.push(select(
                ui,
                "offer-repository",
                t("repository-title"),
                names,
                Some(now),
                170.,
                move |ui, i| {
                    let repo = i.checked_sub(1).map(|i| ids[i]);
                    screen(ui, |s, ui| {
                        s.repo = repo;
                        s.narrow(ui);
                    });
                },
            ));
        }
        out.push(chip(
            "offers-fresh",
            t("extensions-not-installed"),
            self.fresh_only,
            |ui, _| {
                screen(ui, |s, ui| {
                    s.fresh_only ^= true;
                    s.narrow(ui);
                });
            },
        ));
        out.push(chip(
            "offers-adult",
            t("extensions-hide-adult"),
            self.view.hide_adult,
            |ui, _| {
                screen(ui, |s, ui| {
                    s.view.hide_adult ^= true;
                    let hide = s.view.hide_adult;
                    change_view(ui, move |view| {
                        view.hide_adult = hide;
                        true
                    });
                    s.narrow(ui);
                });
            },
        ));
        out
    }
}

/// A newer version is there and the reader wants it.
fn waits(e: &Extension) -> bool {
    e.installed.update.is_some() && !e.installed.pinned
}
fn languages(all: &[Available]) -> Vec<(String, usize)> {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for a in all {
        let mut own: Vec<&str> = a.sources.iter().map(|s| s.language.as_str()).collect();
        own.sort_unstable();
        own.dedup();
        for l in own {
            *count.entry(l).or_default() += 1;
        }
    }
    let mut list: Vec<(String, usize)> =
        count.into_iter().map(|(l, n)| (l.to_owned(), n)).collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}
/// The languages of an extension, by name while they are few.
fn speech<'a>(codes: impl Iterator<Item = &'a str>) -> String {
    let mut codes: Vec<&str> = codes.collect();
    codes.sort_unstable();
    codes.dedup();
    match codes.as_slice() {
        [] => String::new(),
        few if few.len() <= 2 => few
            .iter()
            .map(|l| language_name(l))
            .collect::<Vec<_>>()
            .join(", "),
        many => t_args("languages-count", &[("count", &many.len().to_string())]),
    }
}
/// What the repository says about adult material. Says nothing when there is nothing.
fn warning_tag(w: ContentWarning) -> Option<El> {
    let (short, long) = match w {
        ContentWarning::Adult => (Cow::Borrowed("18+"), "extension-adult"),
        ContentWarning::Mixed => (t("extension-partly-adult"), "extensions-mixed"),
        _ => return None,
    };
    Some(tag(short).help(t(long)).label(t(long)))
}
/// The step an installation is at, with the way to stop it.
fn progress(now: Installing, package: &PackageName, width: f32) -> El {
    let c = p();
    let (words, fraction) = match now {
        Installing::Waiting => (t("downloads-waiting").into_owned(), None),
        Installing::Downloading { bytes, total } => {
            let words = match total {
                Some(total) => t_args(
                    "component-downloading",
                    &[
                        ("done", &sumiya_i18n::bytes(bytes)),
                        ("total", &sumiya_i18n::bytes(total)),
                    ],
                ),
                None => t("extension-downloading").into_owned(),
            };
            (words, total.map(|t| bytes as f32 / t.max(1) as f32))
        }
        Installing::Verifying => (t("extension-verifying").into_owned(), Some(1.)),
        Installing::Loading => (t("extension-loading").into_owned(), Some(1.)),
    };
    let own = package.clone();
    let wide = width > 560.;
    row()
        .key(format!("installing-{package}"))
        .role("status")
        .label(words.clone())
        .live_region(rune::LiveRegion::Polite)
        .gap(10.)
        .center_y()
        .children(wide.then(|| {
            col()
                .w(210.)
                .gap(6.)
                .child(label(words, body(12., 520.), c.ink2).w_full().truncate())
                .child(meter(fraction.unwrap_or(0.)))
        }))
        .children((!wide).then(|| spinner(16., c.accent_ink)))
        .child(tool(
            format!("stop-{package}"),
            &icons::CLOSE,
            t("cancel"),
            move |ui, _| ui.app.stop_install(&own),
        ))
}

enum Install {
    New,
    /// Never reinstall an extension removed while the request was waiting.
    Update,
}
/// Install an extension or bring it up to date, and say how it went.
fn install(ui: &mut Ui, repo: RepoId, package: PackageName, how: Install) {
    let app = ui.app.clone();
    ui.act(
        async move {
            match how {
                Install::New => app.install_extension(repo, &package).await,
                Install::Update => app.update_extension(repo, &package).await,
            }
        },
        |ui, done, _| {
            let source = done.sources.first().map(|s| s.id);
            let text = t_args("notice-extension-installed", &[("name", &done.name)]);
            match source {
                Some(id) => ui.overlays().toast_with(
                    NoticeLevel::Success,
                    text,
                    t("sources-browse"),
                    move |ui, _| ui.go(Route::Source(id)),
                ),
                None => ui.overlays().toast(NoticeLevel::Success, text),
            }
        },
    );
}
fn update_all(ui: &mut Ui, list: Vec<(RepoId, PackageName)>) {
    let app = ui.app.clone();
    let names: HashMap<PackageName, String> = ui
        .screen::<ExtensionsScreen>()
        .map(|s| {
            s.installed
                .iter()
                .map(|e| (e.installed.package.clone(), e.installed.name.clone()))
                .collect()
        })
        .unwrap_or_default();
    ui.act(
        async move { Ok(app.update_extensions(list).await) },
        move |ui, done, _| {
            let good = done.iter().filter(|(_, r)| r.is_ok()).count();
            if good > 0 {
                ui.overlays().toast(
                    NoticeLevel::Success,
                    t_args("notice-extensions-updated", &[("count", &good.to_string())]),
                );
            }
            for (package, result) in done {
                if let Err(e) = result
                    && !e.is_cancelled()
                {
                    tracing::warn!(%package, "not updated: {e:#}");
                    let name = names
                        .get(&package)
                        .cloned()
                        .unwrap_or_else(|| package.to_string());
                    ui.overlays().toast(
                        NoticeLevel::Error,
                        format!("{name}: {}", sumiya_i18n::error(&e)),
                    );
                }
            }
        },
    );
}

impl HasArt for ExtensionsScreen {
    fn art(&mut self) -> &mut Art {
        &mut self.art
    }
}
impl Screen for ExtensionsScreen {
    fn title(&self, _: &Ui) -> String {
        t("nav-extensions").into_owned()
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        const MAX: f32 = 1500.;
        let split = Split::of(MAX, PANEL, self.open.is_some());
        let g = split.left;
        let sheet = |body: El| Sheet::new(t("nav-extensions"), body).max(MAX);
        if let Some(e) = &self.failed {
            return sheet(trouble(e, g, |ui, _| screen(ui, |s, ui| s.load(ui)))).build();
        }
        if !self.loaded {
            return sheet(col().w_full().px(g).child(skeleton())).build();
        }
        if self.repos.is_empty() && self.installed.is_empty() {
            let page = el()
                .w_full()
                .px(g)
                .pt(20.)
                .pb(40.)
                .child(start::begin(ui, Footing::default()));
            return sheet(scroller("extensions-start", page)).build();
        }
        if frame().mobile
            && let Some(target) = &self.open
            && let Some(view) = self.detail(ui, target, room())
        {
            return view;
        }
        let main = col()
            .key("extensions-main")
            .w(split.main)
            .h_full()
            .min_h(0.)
            .child(self.list(ui, split.list, (g, split.right)));
        let mut content = row().w_full().grow(1.).shrink().min_h(0.).child(main);
        if !frame().mobile
            && let Some(target) = &self.open
            && let Some(view) = self.detail(ui, target, split.panel)
        {
            content = content.child(split.place(view));
        }
        let refreshing = self.refreshing;
        let offline = matches!(barrier(ui), Some(Barrier::OfflineMode | Barrier::NoNetwork));
        let refresh = if frame().mobile {
            tool_state(
                "repositories-refresh",
                &icons::REFRESH,
                t("repository-refresh"),
                refreshing,
                |ui, _| repos::refresh_all(ui),
            )
        } else {
            button(
                "repositories-refresh",
                if room() < 620. {
                    t("refresh")
                } else {
                    t("repository-refresh")
                },
            )
            .glyph(&icons::REFRESH)
            .busy(refreshing)
            .disabled(refreshing || offline || self.repos.is_empty())
            .on(|ui, _| repos::refresh_all(ui))
        };
        sheet(content)
            .tool(refresh.disabled(refreshing || offline || self.repos.is_empty()))
            .bar(self.bar(ui))
            .build()
    }
    fn event(&mut self, _: &mut Ui, event: &Event) {
        if *event == Event::Extensions {
            self.stale = true;
        }
    }
    fn takes_back(&self) -> bool {
        self.open.is_some()
    }
    fn key(&mut self, _: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        let find = matches!(e.key, Key::Command('f')) && !e.mods.shift;
        if self.tab != Tab::Repositories
            && (find || (!tx.text_focused() && matches!(&e.key, Key::Text(s) if s == "/")))
        {
            if frame().mobile && self.open.take().is_some() {
                tx.focus_when_shown("extensions-search", true);
            } else {
                tx.focus("extensions-search", true);
                tx.select_all_text("extensions-search");
            }
            return true;
        }
        if e.key == Key::Escape {
            if tx.text_focused() {
                tx.blur();
                return true;
            }
            return self.open.take().is_some();
        }
        false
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
    use sumiya_core::SourceId;
    use sumiya_extensions::CatalogSource;

    fn offer(codes: &[&str]) -> Available {
        Available {
            repo: RepoId(1),
            package: PackageName("p".into()),
            name: "P".into(),
            version: 1,
            version_name: "1".into(),
            library: "1.6".into(),
            supported: true,
            warning: ContentWarning::Safe,
            icon: None,
            sources: codes
                .iter()
                .map(|l| CatalogSource {
                    id: SourceId(1),
                    name: "P".into(),
                    language: (*l).into(),
                    url: String::new(),
                })
                .collect(),
            installed: None,
            update: false,
        }
    }

    #[test]
    fn same_package_does_not_redirect_details_to_another_repository() {
        let first = offer(&["en"]);
        let second = Available {
            repo: RepoId(2),
            name: "Other".into(),
            ..first.clone()
        };
        let selected = Open::Offer(second.repo, second.package.clone());
        let list = [first, second];
        assert_eq!(selected.offer(&list).unwrap().name, "Other");
        assert!(selected.offer(&list[..1]).is_none());
    }

    #[test]
    fn languages_are_counted_once_for_each_extension() {
        let all = [offer(&["en", "en", "it"]), offer(&["it"]), offer(&["ja"])];
        assert_eq!(
            languages(&all),
            [
                ("it".to_owned(), 2),
                ("en".to_owned(), 1),
                ("ja".to_owned(), 1)
            ]
        );
    }
}
