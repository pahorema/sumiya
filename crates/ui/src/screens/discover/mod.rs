//! What to read next: rows of titles from the sources the reader chose, from the public
//! catalogue if they want it, and from what they have read. A row is asked for only when
//! it is about to be seen.
mod entry;

use super::{
    Ctx,
    library::{act, tiles, trouble},
    online::{
        art::{Art, HasArt},
        barrier, barrier_note,
        faces::{self, HasSlides, Slides, strip},
        start,
    },
};
use crate::{Route, Ui, kit::*, state::Screen};
use std::{collections::HashSet, ops::Range};
use sumiya_core::{
    Ctl, Error, Event, Feed, MangaId, MangaSummary, Priority, Publication, SourceId, SourceInfo,
    text::title_key,
};
use sumiya_i18n::{language_name, t, t_args};
use sumiya_metadata::{Asked, Brief, Discover, Entry};
use sumiya_services::online::{DiscoverChoice, Footing, Mixed, Related, Row};

const MAX: f32 = 2800.;
/// Titles read lately that bring a row of their own.
const BECAUSE: usize = 3;
const CHIPS: usize = 18;

/// One row of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum What {
    /// Of the library, not opened yet, like what was read.
    ForYou,
    Popular,
    Latest,
    /// What readers of a title read lately also like.
    Because(usize),
    List(Discover),
    Completed,
    Genre,
    Author,
    /// The catalogue is not asked: say what it would add.
    Invitation,
}
enum Content {
    /// Nobody has looked at it yet.
    Idle,
    Loading(u64, sumiya_core::CancellationToken),
    Titles(Row),
    Suggested(Vec<(MangaSummary, String)>),
    Entries(Vec<Entry>),
    Briefs(Box<Related>),
    Failed(Error),
}
struct Section {
    what: What,
    content: Content,
}
impl Drop for Section {
    fn drop(&mut self) {
        self.cancel();
    }
}
impl What {
    fn needs_sources(self, catalogue: bool) -> bool {
        matches!(self, Self::Popular | Self::Latest | Self::Author)
            || self == Self::Genre && !catalogue
    }
}
impl Section {
    fn cancel(&self) {
        if let Content::Loading(_, scope) = &self.content {
            scope.cancel();
        }
    }
    fn reset(&mut self) {
        self.cancel();
        self.content = Content::Idle;
    }
    fn problem(&self) -> Option<&Error> {
        match &self.content {
            Content::Failed(error) => Some(error),
            Content::Titles(row) if row.titles.is_empty() => row.failed.first().map(|(_, e)| e),
            _ => None,
        }
    }

    /// Resetting a row also retires its outstanding request, even if the
    /// replacement cannot run yet (for example while offline).
    fn answer(&mut self, turn: u64, result: sumiya_core::Result<Content>) {
        if matches!(self.content, Content::Loading(n, _) if n == turn) {
            self.content = result.unwrap_or_else(Content::Failed);
        }
    }
}

pub struct DiscoverScreen {
    ctx: Ctx,
    footing: Option<Footing>,
    failed: Option<Error>,
    installed: Vec<SourceInfo>,
    choice: DiscoverChoice,
    /// The sources that feed the page now.
    feeding: Vec<SourceInfo>,
    /// The reader asked for the catalogue, for this visit.
    asked: bool,
    sections: Vec<Section>,
    /// Catalogue rows still to refresh, including those below the fold.
    fresh: HashSet<What>,
    visible: Range<usize>,
    turn: u64,
    loading: u64,
    genre_request: u64,
    from_catalogue: bool,
    blocked: bool,
    /// Library preferences are independent of what the previous sources offered.
    tastes: Vec<String>,
    genres: Vec<String>,
    genre: Option<String>,
    authors: Vec<String>,
    author: Option<String>,
    stale: bool,
    own: Kept,
    /// How many titles read lately the catalogue may know.
    because: usize,
    slides: Slides,
    art: Art,
    place: Place,
}
fn screen(ui: &mut Ui, f: impl FnOnce(&mut DiscoverScreen, &mut Ui)) {
    ui.with::<DiscoverScreen, _>(f);
}

/// Names also recognise a work in another source or in the public catalogue.
#[derive(Default)]
struct Kept {
    ids: HashSet<MangaId>,
    names: HashSet<String>,
}
impl Kept {
    fn read(library: &sumiya_library::Library) -> sumiya_core::Result<Self> {
        let titles = library.summaries(&Default::default())?;
        let ids: HashSet<_> = titles.iter().map(|m| m.id).collect();
        let mut names: HashSet<_> = titles.iter().map(|m| title_key(&m.title)).collect();
        for (id, aliases) in library.all_aliases()? {
            if ids.contains(&id) {
                names.extend(aliases.iter().map(|a| title_key(a)));
            }
        }
        Ok(Self { ids, names })
    }
    fn mark(&self, row: &mut Row) {
        for m in &mut row.titles {
            m.title.favorite = self.ids.contains(&m.title.id);
            m.kept = m.title.favorite || self.names.contains(&title_key(&m.title.title));
        }
    }
}

struct Facts {
    footing: Footing,
    installed: Vec<SourceInfo>,
    choice: Option<DiscoverChoice>,
    genres: Vec<String>,
    authors: Vec<String>,
    own: Kept,
    because: usize,
}

impl DiscoverScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx) -> Self {
        let mut s = Self {
            ctx,
            footing: None,
            failed: None,
            installed: Vec::new(),
            choice: DiscoverChoice::default(),
            feeding: Vec::new(),
            asked: false,
            sections: Vec::new(),
            fresh: HashSet::new(),
            visible: 0..0,
            turn: 0,
            loading: 0,
            genre_request: 0,
            from_catalogue: false,
            blocked: false,
            tastes: Vec::new(),
            genres: Vec::new(),
            genre: None,
            authors: Vec::new(),
            author: None,
            stale: false,
            own: Kept::default(),
            because: 0,
            slides: Slides::default(),
            art: Art::default(),
            place: Place::default(),
        };
        s.load(ui);
        s
    }
    fn load(&mut self, ui: &mut Ui) {
        self.loading += 1;
        let (app, page, loading) = (ui.app.clone(), self.ctx.page, self.loading);
        let first = self.footing.is_none();
        let work = async move {
            let (footing, installed, choice) = (
                app.footing().await?,
                app.sources().await?,
                if first {
                    Some(app.discover_choice().await?)
                } else {
                    None
                },
            );
            let (genres, authors, own, because) = app
                .query(|library| {
                    let facets = library.facets()?;
                    let own = Kept::read(library)?;
                    let names = |list: Vec<sumiya_library::Facet>, n: usize| {
                        list.into_iter()
                            .take(n)
                            .map(|f| f.value)
                            .collect::<Vec<_>>()
                    };
                    Ok((
                        names(facets.genres, 60),
                        names(facets.authors, CHIPS),
                        own,
                        library.continue_reading(BECAUSE)?.len(),
                    ))
                })
                .await?;
            Ok(Facts {
                footing,
                installed,
                choice,
                genres,
                authors,
                own,
                because,
            })
        };
        ui.work(
            &self.ctx.scope,
            work,
            move |ui, result: sumiya_core::Result<Facts>, _| {
                ui.with_page::<Self, _>(page, |s, ui| {
                    if loading != s.loading {
                        return;
                    }
                    let f = match result {
                        Ok(f) => f,
                        Err(e) => {
                            s.failed = Some(e);
                            return;
                        }
                    };
                    s.failed = None;
                    s.footing = Some(f.footing);
                    s.installed = f.installed;
                    if let Some(choice) = f.choice {
                        s.choice = choice;
                    }
                    s.tastes = f.genres;
                    s.authors = f.authors;
                    if !s.author.as_ref().is_some_and(|a| s.authors.contains(a)) {
                        s.author = s.authors.first().cloned();
                        s.reset(What::Author);
                    }
                    s.own = f.own;
                    for section in &mut s.sections {
                        if let Content::Titles(row) = &mut section.content {
                            s.own.mark(row);
                        }
                    }
                    s.because = f.because;
                    s.compose(ui);
                });
            },
        );
    }
    fn catalogue(&self, ui: &Ui) -> bool {
        self.asked || ui.settings().network.catalogues
    }
    fn who(&self) -> Asked {
        if self.asked {
            Asked::ByReader
        } else {
            Asked::InBackground
        }
    }
    /// Which rows the page has, keeping those already answered.
    fn compose(&mut self, ui: &mut Ui) {
        if self.footing.is_none() {
            return;
        }
        let feeding = ui.app.discover_sources(&self.choice, &self.installed);
        let changed = !same_feeds(&self.feeding, &feeding);
        self.feeding = feeding;
        let catalogue = self.catalogue(ui);
        let blocked = barrier(ui).is_some();
        let resumed = self.blocked && !blocked;
        self.blocked = blocked;
        if changed || catalogue != self.from_catalogue || resumed {
            self.from_catalogue = catalogue;
            if !catalogue {
                self.fresh.clear();
            }
            self.genres.clear();
            self.meet_genres(ui, self.who());
        }
        let mut old = std::mem::take(&mut self.sections);
        for what in plan(
            !self.feeding.is_empty(),
            catalogue,
            self.because,
            !self.authors.is_empty(),
        ) {
            if what == What::Genre && self.genres.is_empty()
                || what == What::Latest && !self.feeding.iter().any(|s| s.latest)
            {
                continue;
            }
            let kept = old.iter().position(|s| {
                s.what == what
                    && !(changed && matches!(what, What::Popular | What::Latest | What::Author))
                    && !(resumed && s.problem().is_some())
            });
            self.sections.push(match kept {
                Some(at) => old.swap_remove(at),
                None => Section {
                    what,
                    content: Content::Idle,
                },
            });
        }
        self.fill_seen(ui);
    }
    /// The genres to choose from: those the sources can filter by, or the catalogue has,
    /// with the reader's own first.
    fn meet_genres(&mut self, ui: &mut Ui, asked: Asked) {
        self.genre_request += 1;
        let request = self.genre_request;
        let catalogue = self.catalogue(ui);
        if !catalogue && (self.blocked || self.feeding.is_empty()) {
            return;
        }
        let (app, page, feeding) = (ui.app.clone(), self.ctx.page, self.feeding.clone());
        let ctl = Ctl::new(Priority::Visible).cancel_with(self.ctx.scope.clone());
        let work = async move {
            if catalogue && let Ok(list) = app.catalogue().genres(asked, &ctl).await {
                return list;
            }
            app.genres_of(feeding, &ctl).await
        };
        ui.work(&self.ctx.scope, work, move |ui, offered, _| {
            ui.with_page::<Self, _>(page, |s, ui| {
                if s.genre_request != request {
                    return;
                }
                s.genres = by_taste(&s.tastes, offered);
                s.genres.truncate(CHIPS);
                if !s.genre.as_ref().is_some_and(|g| s.genres.contains(g)) {
                    s.genre = s.genres.first().cloned();
                    s.reset(What::Genre);
                    if asked == Asked::Refresh {
                        s.fresh.insert(What::Genre);
                    }
                }
                s.compose(ui);
            });
        });
    }
    fn reset(&mut self, what: What) {
        for s in self.sections.iter_mut().filter(|s| s.what == what) {
            s.reset();
        }
    }
    fn choose(&mut self, ui: &mut Ui, what: What) {
        self.reset(what);
        if let Some(at) = self.sections.iter().position(|s| s.what == what) {
            self.fill(ui, at);
        }
    }

    fn request(&mut self, what: What) -> Asked {
        if self.fresh.remove(&what) {
            Asked::Refresh
        } else {
            self.who()
        }
    }
    /// Ask for a row that is about to be seen.
    fn fill(&mut self, ui: &mut Ui, at: usize) {
        let Some(section) = self
            .sections
            .get(at)
            .filter(|s| matches!(s.content, Content::Idle))
        else {
            return;
        };
        let what = section.what;
        let from_catalogue = self.catalogue(ui);
        if what == What::Invitation || (what.needs_sources(from_catalogue) && self.blocked) {
            return;
        }
        let (app, page, asked) = (ui.app.clone(), self.ctx.page, self.request(what));
        let scope = self.ctx.scope.child_token();
        let ctl = Ctl::new(Priority::Visible).cancel_with(scope.clone());
        let (sources, genre, author) = (
            self.feeding.clone(),
            self.genre.clone(),
            self.author.clone(),
        );
        self.turn += 1;
        let turn = self.turn;
        self.sections[at].content = Content::Loading(turn, scope.clone());
        let work = async move {
            Ok(match what {
                What::Popular => Content::Titles(app.mixed(sources, Feed::Popular, &ctl).await?),
                What::Latest => {
                    let fresh = sources.into_iter().filter(|s| s.latest).collect();
                    Content::Titles(app.mixed(fresh, Feed::Latest, &ctl).await?)
                }
                What::Author => Content::Titles(
                    app.mixed_author(sources, author.unwrap_or_default(), &ctl)
                        .await?,
                ),
                What::Genre if !from_catalogue => Content::Titles(
                    app.mixed_genre(sources, genre.unwrap_or_default(), &ctl)
                        .await?,
                ),
                What::Genre => Content::Entries(
                    app.catalogue()
                        .discover(Discover::Popular, genre.as_deref(), 1, asked, &ctl)
                        .await?
                        .items,
                ),
                What::List(list) => Content::Entries(
                    app.catalogue()
                        .discover(list, None, 1, asked, &ctl)
                        .await?
                        .items,
                ),
                What::Completed => {
                    // The catalogue has no such list: the best ones that have ended.
                    let mut out: Vec<Entry> = Vec::new();
                    for (list, page) in [
                        (Discover::Top, 1),
                        (Discover::Popular, 1),
                        (Discover::Top, 2),
                    ] {
                        let found = app
                            .catalogue()
                            .discover(list, None, page, asked, &ctl)
                            .await?
                            .items;
                        out.extend(found.into_iter().filter(|e| {
                            matches!(
                                e.brief.publication,
                                Publication::Completed | Publication::Finished
                            )
                        }));
                        if out.len() >= 24 {
                            break;
                        }
                    }
                    let mut seen = HashSet::new();
                    out.retain(|e| seen.insert(e.brief.id));
                    Content::Entries(out)
                }
                What::Because(n) => match app.related(asked, n + 1, &ctl).await?.into_iter().nth(n)
                {
                    Some(related) => Content::Briefs(Box::new(related)),
                    None => Content::Entries(Vec::new()),
                },
                What::ForYou => Content::Suggested(app.query(suggestions).await?),
                What::Invitation => Content::Idle,
            })
        };
        ui.work(
            &scope,
            work,
            move |ui, result: sumiya_core::Result<Content>, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    if let Some(section) = s.sections.iter_mut().find(|x| x.what == what) {
                        section.answer(turn, result);
                        if let Content::Titles(row) = &mut section.content {
                            s.own.mark(row);
                        }
                    }
                });
            },
        );
    }
    /// Rows on screen that were emptied while they were there.
    fn fill_seen(&mut self, ui: &mut Ui) {
        for at in self.visible.clone() {
            self.fill(ui, at);
        }
    }
    /// Everything again, from the network.
    fn refresh(&mut self, ui: &mut Ui) {
        self.art.retry_missing();
        for s in &self.feeding {
            ui.app.extensions().forget_answers(Some(s.id));
        }
        let catalogue = self.catalogue(ui);
        for s in &mut self.sections {
            s.reset();
            if catalogue
                && matches!(
                    s.what,
                    What::List(_) | What::Completed | What::Because(_) | What::Genre
                )
            {
                self.fresh.insert(s.what);
            }
        }
        self.meet_genres(ui, Asked::Refresh);
        self.fill_seen(ui);
    }
    fn feed_from(&mut self, ui: &mut Ui, id: SourceId) {
        let mut list: Vec<SourceId> = self.feeding.iter().map(|s| s.id).collect();
        match list.iter().position(|s| *s == id) {
            Some(at) => drop(list.remove(at)),
            None => list.push(id),
        }
        // Nothing chosen is the usual choice again.
        self.choice.sources = (!list.is_empty()).then_some(list);
        self.compose(ui);
        let (app, choice) = (ui.app.clone(), self.choice.clone());
        ui.act(
            async move { app.save_discover_choice(choice).await },
            |_, (), _| {},
        );
    }

    // ── Drawing ──────────────────────────────────────────────────────────────────────
    fn name(what: What, content: &Content) -> Cow<'static, str> {
        match (what, content) {
            (What::Because(_), Content::Briefs(r)) => {
                t_args("discover-because", &[("title", &r.because.title)]).into()
            }
            (What::Because(_), _) => t("discover-related"),
            (What::ForYou, _) => t("discover-in-library"),
            (What::Popular, _) => t("discover-in-sources"),
            (What::Latest, _) => t("sources-latest"),
            (What::List(Discover::Trending), _) => t("discover-trending"),
            (What::List(Discover::Popular), _) => t("discover-popular"),
            (What::List(Discover::Top), _) => t("discover-top"),
            (What::List(Discover::New), _) => t("discover-new"),
            (What::Completed, _) => t("discover-completed"),
            (What::Genre, _) => t("discover-by-genre"),
            (What::Author, _) => t("discover-by-author"),
            (What::Invitation, _) => Cow::Borrowed(""),
        }
    }
    /// The values a row can be asked for, over its titles.
    fn head(&self, what: What) -> Option<El> {
        match what {
            What::Genre if !self.genres.is_empty() => Some(chips(
                "genre",
                &self.genres,
                self.genre.as_deref(),
                |s, ui, value| {
                    s.genre = Some(value);
                    s.choose(ui, What::Genre);
                },
            )),
            What::Author => Some(chips(
                "author",
                &self.authors,
                self.author.as_deref(),
                |s, ui, value| {
                    s.author = Some(value);
                    s.choose(ui, What::Author);
                },
            )),
            _ => None,
        }
    }
    fn section(&self, ui: &Ui, at: usize, width: f32, g: f32) -> El {
        let Some(s) = self.sections.get(at) else {
            return el();
        };
        let c = p();
        let gap = dense(40., 34., 24.);
        let w = tile_width(ui, width);
        let what = s.what;
        let key = format!("discover-{what:?}");
        if what == What::Invitation {
            return invitation(g).pb(gap);
        }
        let title = Self::name(what, &s.content);
        if frame().mobile
            && matches!(what, What::Popular | What::Latest)
            && let Some(error) = s.problem()
        {
            let both = self.sections.iter().any(|other| {
                matches!(other.what, What::Popular | What::Latest)
                    && other.what != what
                    && other.problem().is_some()
            });
            if both && what == What::Latest {
                return el();
            }
            let reason = sumiya_i18n::error(error);
            let title = if both {
                t("discover-unavailable").into_owned()
            } else {
                title.into()
            };
            return col().w_full().px(g).pb(22.).child(note(
                "discover-problem",
                &icons::WARNING,
                format!("{title} · {reason}"),
                Some(button("discover-retry", t("retry")).on(move |ui, _| {
                    screen(ui, |s, ui| {
                        s.choose(ui, what);
                        if both {
                            s.choose(ui, What::Latest);
                        }
                    });
                })),
            ));
        }
        let from_catalogue = matches!(s.content, Content::Entries(_) | Content::Briefs(_));
        let tail = || {
            from_catalogue
                .then(|| label("AniList", body(12., 500.), c.ink3).mr(8.))
                .into_iter()
                .collect::<Vec<_>>()
        };
        // A row without titles still says what it would hold.
        let line = |text: String, again: bool| {
            let again = again.then(|| {
                button(format!("{key}-again"), t("retry"))
                    .glyph(&icons::REFRESH)
                    .on(move |ui, _| screen(ui, |s, ui| s.choose(ui, what)))
            });
            col()
                .w_full()
                .px(g)
                .gap(12.)
                .child(crate::kit::section(title.clone(), None))
                .children(self.head(what))
                .child(
                    row()
                        .w_full()
                        .gap(12.)
                        .center_y()
                        .child(label(text, body(13., 450.), c.ink3).shrink().wrap())
                        .children(again),
                )
        };
        let block = match &s.content {
            // The banner already explains why this row cannot be requested.
            Content::Idle if self.blocked && what.needs_sources(self.from_catalogue) => {
                return el();
            }
            Content::Idle | Content::Loading(..) => {
                faces::ghost_strip(key.clone(), title.clone(), self.head(what), w, width, g)
            }
            Content::Failed(e) => line(sumiya_i18n::error(e), true),
            Content::Suggested(list) if list.is_empty() => return el(),
            Content::Entries(list) if list.is_empty() && matches!(what, What::Because(_)) => {
                return el();
            }
            Content::Entries(list) if list.is_empty() => {
                line(t("discover-nothing").into_owned(), false)
            }
            Content::Titles(row) if row.titles.is_empty() => match row.failed.first() {
                Some((_, e)) => line(sumiya_i18n::error(e), true),
                None => line(t("discover-nothing").into_owned(), false),
            },
            Content::Titles(row) => {
                let mut note = self.head(what);
                if !row.failed.is_empty() {
                    let names: Vec<&str> =
                        row.failed.iter().map(|(s, _)| s.name.as_str()).collect();
                    let words = t_args(
                        "discover-missing",
                        &[("sources", &sumiya_i18n::list(&names))],
                    );
                    note = Some(
                        col()
                            .w_full()
                            .gap(8.)
                            .children(note)
                            .child(label(words, body(12., 460.), c.ink3).w_full().wrap()),
                    );
                }
                let tiles = row
                    .titles
                    .iter()
                    .map(|m| title_tile(ui, at, m, w))
                    .collect();
                strip::<Self>(&self.slides, key, title, note, tail(), tiles, g)
            }
            Content::Suggested(list) => {
                let tiles = list
                    .iter()
                    .map(|(m, why)| plain_tile(ui, at, m, w, why.clone(), false))
                    .collect();
                strip::<Self>(&self.slides, key, title, None, tail(), tiles, g)
            }
            Content::Entries(list) => {
                let tiles = list
                    .iter()
                    .map(|e| self.entry_tile(at, &e.brief, w))
                    .collect();
                strip::<Self>(&self.slides, key, title, self.head(what), tail(), tiles, g)
            }
            Content::Briefs(r) => {
                let tiles = r
                    .entries
                    .iter()
                    .map(|b| self.entry_tile(at, b, w))
                    .collect();
                strip::<Self>(&self.slides, key, title, None, tail(), tiles, g)
            }
        };
        block.pb(gap)
    }
    fn is_own(&self, b: &Brief) -> bool {
        [&b.titles.english, &b.titles.romaji, &b.titles.native]
            .into_iter()
            .flatten()
            .any(|t| self.own.names.contains(&title_key(t)))
    }
    fn entry_tile(&self, at: usize, b: &Brief, w: f32) -> El {
        let kept = self.is_own(b);
        let (first, second) = (b.clone(), b.titles.best().to_owned());
        let third = second.clone();
        faces::entry_tile(
            &self.art,
            format!("entry-{at}-{}", b.id),
            b,
            w,
            facts(b),
            kept,
        )
        .on_press(move |ui: &mut Ui, tx: &mut Tx| {
            if tx.mods().cmd {
                ui.open_tab(Route::Search(second.clone()), false);
            } else {
                entry::open(ui, first.clone());
            }
        })
        .on_middle_press(move |ui: &mut Ui| ui.open_tab(Route::Search(third.clone()), false))
    }
    fn sources(&self, ui: &Ui) -> Vec<El> {
        let mut out = Vec::new();
        // The last chosen source may have been removed, leaving one unchosen.
        if self.installed.len() > 1 || self.feeding.is_empty() && !self.installed.is_empty() {
            let caption = t_args(
                "discover-from",
                &[("count", &self.feeding.len().to_string())],
            );
            let choices = self
                .installed
                .iter()
                .map(|s| Choice {
                    value: s.id.to_string(),
                    name: format!("{} · {}", s.name, language_name(&s.language)),
                    on: self.feeding.iter().any(|f| f.id == s.id),
                    count: None,
                })
                .collect();
            out.push(pick_many(
                ui,
                "discover-sources",
                caption,
                choices,
                false,
                230.,
                |ui, id| {
                    if let Ok(id) = id.parse() {
                        screen(ui, |s, ui| s.feed_from(ui, id));
                    }
                },
            ));
        }
        out
    }
    fn tools(&self, ui: &Ui) -> Vec<El> {
        if frame().mobile {
            return vec![
                tool("search-everywhere", &icons::SEARCH, t("search"), |ui, _| {
                    ui.go(Route::Search(String::new()))
                }),
                crate::overlay::options(
                    "discover-options",
                    "discover-options",
                    self.choice.sources.is_some(),
                    |ui| {
                        let mut out = ui.screen::<Self>().map_or_else(Vec::new, |s| s.sources(ui));
                        out.push(
                            button("discover-refresh", t("refresh"))
                                .glyph(&icons::REFRESH)
                                .on(|ui, _| {
                                    ui.overlays().close_dialog();
                                    screen(ui, |s, ui| s.refresh(ui));
                                }),
                        );
                        out.push(
                            button("to-sources", t("nav-sources"))
                                .glyph(&icons::SOURCES)
                                .on(|ui, _| ui.go(Route::Sources)),
                        );
                        out
                    },
                ),
            ];
        }
        let mut out = self.sources(ui);
        out.push(tool(
            "discover-refresh",
            &icons::REFRESH,
            t("refresh"),
            |ui, _| screen(ui, |s, ui| s.refresh(ui)),
        ));
        out.push(
            button("search-everywhere", t("search"))
                .primary()
                .glyph(&icons::SEARCH)
                .on(|ui, _| ui.go(Route::Search(String::new()))),
        );
        out
    }
}
/// Titles of the library not opened yet, each with the reason it is suggested.
fn suggestions(
    library: &sumiya_library::Library,
) -> sumiya_core::Result<Vec<(MangaSummary, String)>> {
    let list = library.suggestions(24)?;
    let first: Vec<_> = list
        .iter()
        .filter_map(|s| s.because.first().copied())
        .collect();
    let names = library.summaries_of(&first)?;
    Ok(list
        .into_iter()
        .map(|s| {
            let because = s
                .because
                .first()
                .and_then(|id| names.iter().find(|m| m.id == *id));
            let why = match because {
                Some(m) => t_args("home-because", &[("title", &m.title)]),
                None => s.shared.join(", "),
            };
            (s.title, why)
        })
        .collect())
}
/// Order affects the mixed rows, but a new health reading does not.
fn same_feeds(before: &[SourceInfo], after: &[SourceInfo]) -> bool {
    let identity = |s: &SourceInfo| (s.id, s.version, s.latest);
    before.iter().map(identity).eq(after.iter().map(identity))
}
/// The rows a page has, for what it can ask.
fn plan(sources: bool, catalogue: bool, because: usize, authors: bool) -> Vec<What> {
    let mut out = Vec::new();
    if sources {
        out.extend([What::Popular, What::Latest]);
    }
    out.push(What::ForYou);
    if catalogue {
        // What one reads says more than what everyone reads.
        out.extend((0..because.min(BECAUSE)).map(What::Because));
        out.extend([Discover::Trending, Discover::New, Discover::Top].map(What::List));
        out.extend([What::Completed, What::List(Discover::Popular)]);
    }
    if sources || catalogue {
        out.push(What::Genre);
    }
    if sources && authors {
        out.push(What::Author);
    }
    if !catalogue {
        out.push(What::Invitation);
    }
    out
}
/// What is offered, with the genres read most first.
fn by_taste(own: &[String], offered: Vec<String>) -> Vec<String> {
    let mut list = offered;
    list.sort_by_cached_key(|g| {
        own.iter()
            .position(|o| title_key(o) == title_key(g))
            .unwrap_or(usize::MAX)
    });
    list
}
fn tile_width(ui: &Ui, width: f32) -> f32 {
    faces::wanted_width(ui, width)
        .clamp(110., 200.)
        .min(width * 0.4)
}
fn facts(b: &Brief) -> String {
    let mut out: Vec<String> = b.year.iter().map(ToString::to_string).collect();
    out.extend(
        b.score
            .map(|s| t_args("discover-score", &[("score", &s.to_string())])),
    );
    out.join(" · ")
}
/// Values of which one is chosen, in a line that slides.
fn chips(
    name: &'static str,
    values: &[String],
    now: Option<&str>,
    pick: fn(&mut DiscoverScreen, &mut Ui, String),
) -> El {
    row().w_full().scroll_x().scroll_mouse_drag(true).child(
        row()
            .gap(6.)
            .py(3.)
            .focus_group()
            .children(values.iter().take(CHIPS).map(|v| {
                let value = v.clone();
                chip(
                    format!("{name}-{v}"),
                    v.clone(),
                    now == Some(v.as_str()),
                    move |ui, _| {
                        let value = value.clone();
                        screen(ui, |s, ui| pick(s, ui, value));
                    },
                )
            })),
    )
}
fn title_tile(ui: &Ui, at: usize, m: &Mixed, w: f32) -> El {
    let line = match m.sources.as_slice() {
        [one] => one.clone(),
        many => t_args("sources-count", &[("count", &many.len().to_string())]),
    };
    plain_tile(ui, at, &m.title, w, line, m.kept)
}
fn plain_tile(ui: &Ui, at: usize, m: &MangaSummary, w: f32, line: String, kept: bool) -> El {
    let (press, id) = (m.clone(), m.id);
    tiles::ready(
        faces::tile(ui, format!("found-{at}-{id}"), m, w, line, kept, None),
        m,
    )
    .on_press(move |ui: &mut Ui, tx: &mut Tx| tiles::press(ui, tx, &press))
    .on_middle_press(move |ui: &mut Ui| ui.open_tab(Route::Manga(id), false))
    .on_secondary_press(move |ui: &mut Ui, at, _| {
        act::menu(ui, vec![id], (at.x, at.y), act::From::Anywhere)
    })
}
/// The public catalogue is a choice: what it gives, and what it learns.
fn invitation(g: f32) -> El {
    let c = p();
    fn begin(ui: &mut Ui) {
        screen(ui, DiscoverScreen::compose);
    }
    let words = col()
        .grow(1.)
        .shrink()
        .min_w(260.)
        .gap(6.)
        .child(
            label(t("discover-catalogue-title"), display(19., 620.), c.ink)
                .role("heading")
                .level(2)
                .w_full()
                .wrap(),
        )
        .child(
            label(
                t("discover-catalogue-text"),
                body(13.5, 450.).lh((20. * frame().text).round()),
                c.ink2,
            )
            .w_full()
            .max_w(680.)
            .wrap(),
        );
    let actions = row()
        .max_w_full()
        .gaps(8., 8.)
        .flex_wrap()
        .child(
            button("catalogue-now", t("discover-catalogue-now"))
                .glyph(&icons::GLOBE)
                .on(|ui, _| {
                    screen(ui, |s, _| s.asked = true);
                    begin(ui);
                }),
        )
        .child(
            button("catalogue-always", t("discover-catalogue-always"))
                .quiet()
                .on(|ui, _| {
                    ui.change(|s| s.network.catalogues = true);
                    begin(ui);
                }),
        );
    el().w_full().px(g).child(
        row()
            .key("catalogue-invitation")
            .w_full()
            .py(22.)
            .gaps(16., 32.)
            .center_y()
            .flex_wrap()
            .border_sides([1., 0., 1., 0.], c.line)
            .child(words)
            .child(actions),
    )
}

impl HasArt for DiscoverScreen {
    fn art(&mut self) -> &mut Art {
        &mut self.art
    }
}
impl HasSlides for DiscoverScreen {
    fn slides(&mut self) -> &mut Slides {
        &mut self.slides
    }
}
impl Screen for DiscoverScreen {
    fn title(&self, _: &Ui) -> String {
        t("nav-discover").into_owned()
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let g = gutter(MAX);
        let width = (room() - 2. * g).floor();
        let sheet = |body: El| Sheet::new(t("nav-discover"), body).max(MAX);
        if let Some(e) = &self.failed {
            return sheet(trouble(e, g, |ui, _| {
                screen(ui, |s, ui| {
                    s.failed = None;
                    s.load(ui);
                });
            }))
            .build();
        }
        let Some(footing) = self.footing else {
            return sheet(col().w_full().px(g).child(skeleton())).build();
        };
        let mut content = col().w_full().pt(6.).pb(30.);
        if footing.sources == 0 {
            content = content.child(
                el().w_full()
                    .px(g)
                    .pt(10.)
                    .pb(40.)
                    .child(start::begin(ui, footing)),
            );
        } else if let Some(banner) = barrier_note(ui) {
            content = content.child(el().w_full().px(g).pb(24.).child(banner));
        }
        let estimate = tiles::cover_height(tile_width(ui, width)) + faces::caption_height() + 80.;
        content = content.child(
            rows(
                self.sections.len(),
                estimate,
                self.sections.len(),
                |ui, i| {
                    ui.screen::<Self>()
                        .and_then(|s| s.sections.get(i))
                        .map_or_else(String::new, |s| format!("row-{:?}", s.what))
                },
                move |ui, i| {
                    ui.screen::<Self>()
                        .map_or_else(el, |s| s.section(ui, i, width, g))
                },
            )
            .on_visible_rows(|ui: &mut Ui, range| {
                screen(ui, |s, ui| {
                    s.visible = range;
                    s.fill_seen(ui);
                });
                false
            }),
        );
        sheet(scroller_at("discover-scroll", &self.place, content))
            .tools(if footing.sources > 0 {
                self.tools(ui)
            } else {
                Vec::new()
            })
            .build()
    }
    fn event(&mut self, ui: &mut Ui, event: &Event) {
        match event {
            Event::Library => self.stale = true,
            Event::Extensions => self.load(ui),
            // The way may be free again, or the catalogue allowed.
            Event::Settings => self.compose(ui),
            _ => {}
        }
    }
    fn tick(&mut self, ui: &mut Ui, _: &mut Tx) -> bool {
        if std::mem::take(&mut self.stale) {
            self.reset(What::ForYou);
            self.load(ui);
        }
        let ctx = self.ctx.clone();
        self.art.fetch::<Self>(ui, &ctx);
        if self.footing.is_some() && self.blocked != barrier(ui).is_some() {
            self.compose(ui);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_a_title_removes_its_catalogue_mark_even_under_another_name() {
        use crate::screens::testing::{book, until};
        crate::test_window(Route::Library, |window| {
            let app = window.state.app.clone();
            let id = book(&app, "Spring");
            app.library()
                .add_aliases(
                    id,
                    &[sumiya_core::Alias {
                        title: "Primavera".into(),
                        language: None,
                    }],
                )
                .unwrap();
            window.state.replace(Route::Discover);
            let brief = Brief {
                titles: sumiya_metadata::Titles {
                    english: Some("Primavera".into()),
                    ..Default::default()
                },
                ..Default::default()
            };
            let marked = |ui: &Ui| ui.screen::<DiscoverScreen>().unwrap().is_own(&brief);
            until(window, "kept", |w| marked(&w.state));
            app.library().set_favorite(&[id], false).unwrap();
            until(window, "removed", |w| !marked(&w.state));
        });
    }

    #[test]
    fn refresh_bypasses_the_catalogue_cache_once_even_for_rows_out_of_sight() {
        crate::test_window(Route::Discover, |window| {
            window.state.change(|s| s.network.offline = true);
            window
                .state
                .with::<DiscoverScreen, _>(|s, ui| {
                    s.asked = true;
                    let rows = [
                        What::List(Discover::Top),
                        What::Because(0),
                        What::Completed,
                        What::Genre,
                    ];
                    s.sections = rows
                        .map(|what| Section {
                            what,
                            content: Content::Idle,
                        })
                        .into();
                    s.refresh(ui);
                    for what in rows {
                        assert_eq!(s.request(what), Asked::Refresh);
                        assert_eq!(s.request(what), Asked::ByReader);
                    }
                })
                .unwrap();
        });
    }

    #[test]
    fn a_late_genre_does_not_replace_a_reset_or_a_newer_result() {
        let mut row = Section {
            what: What::Genre,
            content: Content::Idle,
        };
        row.answer(1, Ok(Content::Entries(Vec::new())));
        assert!(matches!(row.content, Content::Idle));
        let obsolete = sumiya_core::CancellationToken::new();
        row.content = Content::Loading(1, obsolete.clone());
        row.reset();
        assert!(obsolete.is_cancelled());
        row.content = Content::Loading(2, sumiya_core::CancellationToken::new());
        row.answer(1, Ok(Content::Entries(Vec::new())));
        assert!(matches!(row.content, Content::Loading(2, _)));
        row.answer(2, Ok(Content::Titles(Row::default())));
        row.answer(1, Ok(Content::Entries(Vec::new())));
        assert!(matches!(row.content, Content::Titles(_)));
    }
    #[test]
    fn changing_the_feed_order_or_version_invalidates_mixed_rows() {
        let source = |id| SourceInfo {
            id: SourceId(id),
            package: sumiya_core::PackageName("site".into()),
            name: "Site".into(),
            language: "en".into(),
            version: 1,
            configurable: false,
            latest: true,
            favorite: false,
            enabled: true,
            order: id,
            health: Default::default(),
        };
        let before = [source(1), source(2)];
        assert!(!same_feeds(&before, &[source(2), source(1)]));
        assert!(!same_feeds(&before, &[source(1)]));
        let mut after = before.clone();
        after[0].health.successes += 1;
        assert!(same_feeds(&before, &after));
        after[0].version += 1;
        assert!(!same_feeds(&before, &after));
    }
    #[test]
    fn the_page_offers_only_what_it_may_ask() {
        let nothing = plan(false, false, 3, true);
        assert_eq!(
            nothing,
            [What::ForYou, What::Invitation],
            "without sources the catalogue is still a choice"
        );
        let sources = plan(true, false, 3, true);
        for what in [What::Popular, What::Genre, What::Author, What::Invitation] {
            assert!(sources.contains(&what));
        }
        assert!(
            !sources
                .iter()
                .any(|w| matches!(w, What::List(_) | What::Because(_) | What::Completed))
        );
        let all = plan(true, true, 2, false);
        assert_eq!(
            all.iter().filter(|w| matches!(w, What::Because(_))).count(),
            2
        );
        assert!(!all.contains(&What::Invitation) && !all.contains(&What::Author));
        let mut seen = HashSet::new();
        assert!(all.iter().all(|w| seen.insert(*w)));
    }
    #[test]
    fn genres_read_most_come_first() {
        let own = ["samurai".to_owned(), "Drama".to_owned()];
        let offered = ["Action", "Drama", "Horror", "Samurai"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(
            by_taste(&own, offered),
            ["Samurai", "Drama", "Action", "Horror"]
        );
    }
}
