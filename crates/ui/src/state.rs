//! The one value every window draws from.
//!
//! A window holds tabs, a tab holds the pages visited in it, a page holds a screen.
//! Screens live in their own modules and never see each other: they talk to the rest
//! through [`Ui`]. Work happens in services. Replies run on the interface thread.
//! [`Ui::work`] stops when its scope is cancelled. [`Ui::act`] goes on when the page closes.
use crate::{brand::Brand, covers::Covers, desktop::Desktop, overlay::Overlays};
use rune::{Cx, El, KeyEvent, TextEdit, Tx, Waker};
use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    future::Future,
    sync::{Arc, OnceLock, mpsc},
    time::{Duration, Instant},
};
use sumiya_core::{
    CancellationToken, ChapterId, CollectionId, Error, Event, MangaId, Settings, SourceId,
};
use sumiya_exec::Subscription;
use sumiya_services::App;

/// Somewhere the reader can go. Equal routes are the same place.
#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    Home,
    Library,
    Collections,
    Collection(CollectionId),
    Marks,
    Updates,
    History,
    Discover,
    /// Search across sources and library; empty before anything is typed.
    Search(String),
    Sources,
    Source(SourceId),
    Manga(MangaId),
    Extensions,
    Downloads,
    Statistics,
    Settings(Option<&'static str>),
    Read(Reading),
}
/// What to open in the reader, and where.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub chapter: ChapterId,
    pub at: At,
}
impl From<sumiya_services::Opened> for Reading {
    fn from(o: sumiya_services::Opened) -> Self {
        Self {
            chapter: o.chapter,
            at: At::Resume,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum At {
    /// Where the reader left it, or the beginning.
    #[default]
    Resume,
    /// Counted from zero.
    Page(u32),
    End,
}

impl Route {
    /// The sidebar entry that stays lit while this page is open.
    pub fn section(&self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Library | Self::Manga(_) | Self::Read(_) => "library",
            Self::Collections | Self::Collection(_) | Self::Marks => "collections",
            Self::Updates => "updates",
            Self::History => "history",
            Self::Discover | Self::Search(_) => "discover",
            Self::Sources | Self::Source(_) => "sources",
            Self::Extensions => "extensions",
            Self::Downloads => "downloads",
            Self::Statistics => "statistics",
            Self::Settings(_) => "settings",
        }
    }
}

/// One screen. The whole interface of a module towards the shell.
#[allow(unused_variables)]
pub trait Screen: Any {
    /// The name on the tab and in the band at the top.
    fn title(&self, ui: &Ui) -> String;
    fn view(&self, ui: &Ui, cx: &mut Cx<Ui>) -> El;
    /// Something happened somewhere. Ask for fresh data if it concerns this screen.
    fn event(&mut self, ui: &mut Ui, event: &Event) {}
    /// Back must first leave a local mode even if this is the root page.
    fn takes_back(&self) -> bool {
        false
    }
    /// Keys nobody else took. True when used.
    fn key(&mut self, ui: &mut Ui, key: &KeyEvent, tx: &mut Tx) -> bool {
        false
    }
    /// A key was let go. True when that meant something.
    fn key_up(&mut self, ui: &mut Ui, key: &KeyEvent, tx: &mut Tx) -> bool {
        false
    }
    /// Nothing but the page is on show: the bars of the system are in the way as well.
    fn is_bare(&self, ui: &Ui) -> bool {
        false
    }
    /// The ground under the phone's system bars, when it differs from the theme.
    fn bar_scheme(&self) -> Option<rune::ColorScheme> {
        None
    }
    /// The screen should not go dark while this page is on show.
    fn keeps_awake(&self, ui: &Ui) -> bool {
        false
    }
    /// Runs once per frame while the screen is on show. True to draw again.
    fn tick(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        false
    }
    /// The page is on show again after another one, or after a change of tab.
    fn shown(&mut self, ui: &mut Ui) {}
    /// The page is about to close or to be covered.
    fn hidden(&mut self, ui: &mut Ui) {}
    #[cfg(target_os = "android")]
    fn spare_memory(&mut self) {}
    /// The window has received the focus, or lost it. Said at once: a window that is not
    /// drawn any more has no ticks.
    fn focus(&mut self, ui: &mut Ui, on: bool) {}
    /// The window is out of sight and may never come back: say now what can wait otherwise.
    fn put_away(&mut self, ui: &mut Ui) {}
    /// What it shows has arrived: the first frame after this is the end of the start.
    fn is_loaded(&self) -> bool {
        true
    }
    /// The cover for the dynamic accent, before the first frame is drawn.
    fn cover_tint(&self) -> Option<u32> {
        None
    }
    /// Covers the whole window, sidebar and tabs included.
    fn immersive(&self) -> bool {
        false
    }
}

pub type PageKey = u64;
pub struct Page {
    pub key: PageKey,
    pub route: Route,
    /// Cancelled when the page closes. Work started for it stops.
    pub scope: CancellationToken,
    // Taken out while the screen's own code runs, so it can use the rest of the state.
    screen: Option<Box<dyn Screen>>,
}
pub struct Tab {
    pub key: u64,
    pub back: Vec<Page>,
    pub page: Page,
    pub forward: Vec<Page>,
}
/// The browser can still be open when the reader visits a different page.
pub(crate) struct SignIn {
    pub service: sumiya_tracking::Service,
    pub page: PageKey,
    pub stop: CancellationToken,
    pub pasting: bool,
}
impl Drop for SignIn {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

pub struct Window {
    /// The allocation belongs to one opening, even when a later window reuses its name.
    key: Arc<str>,
    pending: VecDeque<Reply>,
    /// A closed main window is kept for later. Quit and close can arrive in either order.
    pub(crate) open: bool,
    #[cfg(target_os = "android")]
    pub(crate) opening_file: Option<CancellationToken>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub overlays: Overlays,
    pub(crate) heading: crate::kit::Heading,
    pub(crate) sign_in: Option<SignIn>,
    /// The display is being kept on for this window.
    awake: bool,
    /// The reader has a wake pending for the clock or battery.
    reader_clock: bool,
    /// The bars of the system are away.
    bare: bool,
    /// Files are being dragged over the window.
    pub dropping: bool,
    pub focused: bool,
}

impl Window {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        self.tabs
            .iter()
            .flat_map(|t| t.back.iter().chain(Some(&t.page)).chain(&t.forward))
    }
}

pub const MAIN: &str = "main";
const HISTORY: usize = 40;

type Reply = Box<dyn FnOnce(&mut Ui, &mut Tx) + Send>;
type Delivery = (Option<Arc<str>>, Reply);

pub struct Ui {
    pub app: App,
    settings: Arc<Settings>,
    pub windows: BTreeMap<String, Window>,
    /// The window whose view or handler is running.
    current: RefCell<String>,
    serial: Cell<u64>,
    replies: (mpsc::Sender<Delivery>, mpsc::Receiver<Delivery>),
    waker: Arc<OnceLock<Waker>>,
    events: Subscription,
    pub covers: Covers,
    /// Navigating from a handler lends the page to that handler until it returns.
    pending_hidden: Vec<PageKey>,
    online: bool,
    pub(crate) picture_epoch: u64,
    /// Titles looked at, and in all, while the library is being updated.
    pub updating: Option<(u32, u32)>,
    brand: Brand,
    /// What the system was told of the colours, for what it draws around the window.
    scheme: rune::ColorScheme,
    /// The title opened last, as the shelf showed it: its page starts from here, and its
    /// cover flies there and back.
    pub opening: Option<sumiya_core::MangaSummary>,
    /// Rendering to a file, without a window.
    pub headless: bool,
    /// When the key was pressed for a page that is drawn in this frame.
    pub turned: Cell<Option<Instant>>,
    /// Where the measuring mode is.
    pub course: Cell<crate::reader::measure::Course>,
    pub desktop: Desktop,
    /// The first frame, and the first with content, have been drawn.
    begun: Cell<(bool, bool)>,
    started: Instant,
}

impl Ui {
    pub fn new(app: App, first: Route, headless: bool) -> Self {
        let waker: Arc<OnceLock<Waker>> = Arc::default();
        let bell = waker.clone();
        let ring = Arc::new(move || {
            if let Some(wake) = bell.get() {
                wake();
            }
        });
        let events = app.exec().bus().subscribe(Some(ring.clone()));
        let mut ui = Self {
            settings: app.settings(),
            covers: Covers::new(&app, ring),
            pending_hidden: Vec::new(),
            online: app.conditions().connection.online && !app.settings().network.offline,
            picture_epoch: 0,
            updating: None,
            brand: Brand::default(),
            app,
            windows: BTreeMap::new(),
            current: RefCell::new(MAIN.to_owned()),
            serial: Cell::new(1),
            replies: mpsc::channel(),
            waker,
            events,
            scheme: rune::ColorScheme::System,
            opening: None,
            headless,
            turned: Cell::new(None),
            course: Cell::default(),
            desktop: Desktop::default(),
            begun: Cell::new((false, false)),
            started: Instant::now(),
        };
        ui.add_window(MAIN, first);
        ui
    }
    #[cfg(target_os = "android")]
    pub fn put_away(&mut self) {
        self.with_current(|screen, ui| screen.put_away(ui));
        self.app.put_away();
    }
    /// The system is short of memory: let go of what can be made again.
    #[cfg(target_os = "android")]
    pub fn spare_memory(&mut self) {
        self.covers.clear();
        for tab in self.windows.values_mut().flat_map(|w| &mut w.tabs) {
            for page in tab
                .back
                .iter_mut()
                .chain([&mut tab.page])
                .chain(&mut tab.forward)
            {
                if let Some(screen) = &mut page.screen {
                    screen.spare_memory();
                }
            }
        }
        if !self.immersive() {
            self.app.close_books();
        }
        self.app.spare_memory();
    }
    pub fn setup(&mut self, wake: Waker) {
        let _ = self.waker.set(wake.clone());
        wake();
    }
    fn next(&self) -> u64 {
        self.serial.set(self.serial.get() + 1);
        self.serial.get()
    }
    pub fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    // ── Settings ─────────────────────────────────────────────────────────────────────
    pub fn settings(&self) -> &Settings {
        &self.settings
    }
    pub fn change(&mut self, edit: impl FnOnce(&mut Settings)) {
        self.app.change_settings(edit);
        self.refresh_settings();
    }
    fn refresh_settings(&mut self) {
        let latest = self.app.settings();
        if !Arc::ptr_eq(&latest, &self.settings) {
            let before = std::mem::replace(&mut self.settings, latest);
            crate::screens::settings_applied(self, &before);
        }
    }
    /// The icon of the application in a square `size` points wide.
    pub fn brand(&self, size: f32) -> El {
        self.brand.draw(&self.covers, size)
    }
    pub fn cover_tint(&self) -> Option<u32> {
        self.page().screen.as_deref().and_then(Screen::cover_tint)
    }

    // ── Windows ──────────────────────────────────────────────────────────────────────
    /// Rune says which window runs before every handler and every view.
    pub fn enter(&self, key: Option<&str>) {
        let key = key.unwrap_or(MAIN);
        if *self.current.borrow() != key {
            key.clone_into(&mut self.current.borrow_mut());
        }
    }
    pub fn window_key(&self) -> String {
        self.current.borrow().clone()
    }
    pub fn add_window(&mut self, key: &str, route: Route) {
        self.windows.insert(
            key.to_owned(),
            Window {
                key: key.into(),
                pending: VecDeque::new(),
                open: true,
                #[cfg(target_os = "android")]
                opening_file: None,
                tabs: Vec::new(),
                active: 0,
                overlays: Overlays::default(),
                heading: Default::default(),
                sign_in: None,
                awake: false,
                reader_clock: false,
                bare: false,
                dropping: false,
                focused: true,
            },
        );
        // A screen can already ask for work in its constructor.
        let previous = std::mem::replace(self.current.get_mut(), key.to_owned());
        let tab = self.make_tab(route);
        self.window_mut().tabs.push(tab);
        *self.current.get_mut() = previous;
    }
    pub(crate) fn hide_window(&mut self) {
        if std::mem::take(&mut self.window_mut().open) {
            self.hide_current();
        }
    }
    pub(crate) fn quitting(&mut self) {
        let previous = self.window().key.clone();
        let keys: Vec<_> = self.windows.values().map(|w| w.key.clone()).collect();
        for key in keys {
            self.enter(Some(&key));
            self.hide_window();
        }
        self.enter(Some(&previous));
    }
    pub fn close_window(&mut self, key: &str) {
        if !self.windows.contains_key(key) {
            return;
        }
        let previous = self.window().key.clone();
        self.enter(Some(key));
        self.hide_window();
        self.enter((previous.as_ref() != key).then_some(previous.as_ref()));
        if let Some(window) = self.windows.remove(key) {
            for tab in window.tabs {
                close(tab);
            }
        }
    }
    pub fn window(&self) -> &Window {
        let key = self.current.borrow();
        self.windows
            .get(key.as_str())
            .or_else(|| self.windows.values().next())
            .expect("the main window outlives the interface")
    }
    pub fn window_mut(&mut self) -> &mut Window {
        let key = self.current.get_mut().as_str();
        let key = if self.windows.contains_key(key) {
            key
        } else {
            MAIN
        };
        self.windows
            .get_mut(key)
            .expect("the main window outlives the interface")
    }
    pub fn overlays(&mut self) -> &mut Overlays {
        &mut self.window_mut().overlays
    }

    // ── Tabs and pages ───────────────────────────────────────────────────────────────
    fn make_page(&mut self, route: Route) -> Page {
        let key = self.next();
        let scope = self.app.exec().stopping().child_token();
        let screen = crate::screens::open(self, &route, key, &scope);
        Page {
            key,
            route,
            scope,
            screen: Some(screen),
        }
    }
    fn make_tab(&mut self, route: Route) -> Tab {
        Tab {
            key: self.next(),
            back: Vec::new(),
            page: self.make_page(route),
            forward: Vec::new(),
        }
    }
    pub fn tab(&self) -> &Tab {
        let window = self.window();
        &window.tabs[window.active.min(window.tabs.len() - 1)]
    }
    fn tab_mut(&mut self) -> &mut Tab {
        let window = self.window_mut();
        let i = window.active.min(window.tabs.len() - 1);
        &mut window.tabs[i]
    }
    pub fn page(&self) -> &Page {
        &self.tab().page
    }
    pub fn route(&self) -> &Route {
        &self.page().route
    }

    /// Go somewhere in this tab. Going where one already is does nothing.
    pub fn go(&mut self, route: Route) {
        if *self.route() == route {
            self.overlays().dismiss_all();
            return;
        }
        self.leaving();
        let page = self.make_page(route);
        let tab = self.tab_mut();
        for old in tab.forward.drain(..) {
            old.scope.cancel();
        }
        let old = std::mem::replace(&mut tab.page, page);
        tab.back.push(old);
        if tab.back.len() > HISTORY {
            tab.back.remove(0).scope.cancel();
        }
    }
    /// Go somewhere as a fresh start: the sidebar does this.
    pub fn start(&mut self, route: Route) {
        if *self.route() == route {
            self.overlays().dismiss_all();
            return;
        }
        self.go(route);
        if crate::theme::is_mobile() {
            // As everywhere on Android: from a place the way back is the first one.
            let start = crate::usual_route(self.settings());
            let first = |page: &Page| page.route == start;
            let tab = self.tab_mut();
            let kept = !first(&tab.page) && tab.back.first().is_some_and(first);
            for page in tab.back.drain(usize::from(kept)..) {
                page.scope.cancel();
            }
        }
    }
    /// Swap the page for another without leaving a trace in the history.
    pub fn replace(&mut self, route: Route) {
        self.leaving();
        let page = self.make_page(route);
        let old = std::mem::replace(&mut self.tab_mut().page, page);
        old.scope.cancel();
    }
    /// The page is about something else now, though the reader has not moved: a search
    /// was typed over another. Copies of the tab and the way back follow.
    pub fn reroute(&mut self, page: PageKey, route: Route) {
        if let Some(page) = self.find(page) {
            page.route = route;
        }
    }
    pub fn can_go(&self, forward: bool) -> bool {
        let tab = self.tab();
        !if forward { &tab.forward } else { &tab.back }.is_empty()
    }
    pub fn step(&mut self, forward: bool) {
        if !self.can_go(forward) {
            return;
        }
        self.leaving();
        let tab = self.tab_mut();
        let (from, to) = if forward {
            (&mut tab.forward, &mut tab.back)
        } else {
            (&mut tab.back, &mut tab.forward)
        };
        if let Some(page) = from.pop() {
            to.push(std::mem::replace(&mut tab.page, page));
        }
        self.arrived();
    }
    pub fn open_tab(&mut self, route: Route, front: bool) {
        // Navigation on Android stays in a single stack, even after rotation.
        if crate::theme::is_mobile() {
            return self.go(route);
        }
        let tab = self.make_tab(route);
        if front {
            self.leaving();
        }
        let window = self.window_mut();
        let at = window.active + 1;
        window.tabs.insert(at.min(window.tabs.len()), tab);
        if front {
            window.active = at;
        }
    }
    pub fn select_tab(&mut self, i: usize) {
        if i == self.window().active || i >= self.window().tabs.len() {
            return;
        }
        self.leaving();
        self.window_mut().active = i;
        self.arrived();
    }
    /// The last tab of a window goes home instead of closing.
    pub fn close_tab(&mut self, i: usize) {
        if self.window().tabs.len() == 1 {
            self.start(Route::Home);
            return;
        }
        let current = i == self.window().active;
        if current {
            self.leaving();
        }
        let window = self.window_mut();
        if i >= window.tabs.len() {
            return;
        }
        close(window.tabs.remove(i));
        if i < window.active || window.active >= window.tabs.len() {
            window.active = window.active.saturating_sub(1);
        }
        if current {
            self.arrived();
        }
    }
    pub fn move_tab(&mut self, from: usize, to: usize) {
        let window = self.window_mut();
        if from >= window.tabs.len() || to >= window.tabs.len() || from == to {
            return;
        }
        let active = window.tabs[window.active].key;
        let tab = window.tabs.remove(from);
        window.tabs.insert(to, tab);
        window.active = window
            .tabs
            .iter()
            .position(|t| t.key == active)
            .unwrap_or(0);
    }
    fn leaving(&mut self) {
        let window = self.window_mut();
        window.heading.reset();
        window.overlays.dismiss_all();
        self.hide_current();
    }
    fn hide_current(&mut self) {
        #[cfg(target_os = "android")]
        if let Some(cancel) = self.window_mut().opening_file.take() {
            cancel.cancel();
        }
        let key = self.page().key;
        if self
            .with_screen(key, |screen, ui| screen.hidden(ui))
            .is_none()
            && !self.pending_hidden.contains(&key)
        {
            self.pending_hidden.push(key);
        }
    }
    fn arrived(&mut self) {
        self.with_current(|screen, ui| screen.shown(ui));
    }

    // ── Screens ──────────────────────────────────────────────────────────────────────
    fn find(&mut self, key: PageKey) -> Option<&mut Page> {
        self.windows
            .values_mut()
            .flat_map(|w| &mut w.tabs)
            .flat_map(|t| {
                t.back
                    .iter_mut()
                    .chain(Some(&mut t.page))
                    .chain(&mut t.forward)
            })
            .find(|p| p.key == key)
    }
    pub(crate) fn with_current<R>(
        &mut self,
        f: impl FnOnce(&mut dyn Screen, &mut Self) -> R,
    ) -> Option<R> {
        let key = self.page().key;
        self.with_screen(key, f)
    }
    fn with_screen<R>(
        &mut self,
        key: PageKey,
        f: impl FnOnce(&mut dyn Screen, &mut Self) -> R,
    ) -> Option<R> {
        let mut screen = self.find(key)?.screen.take()?;
        let result = f(screen.as_mut(), self);
        if let Some(i) = self.pending_hidden.iter().position(|k| *k == key) {
            self.pending_hidden.swap_remove(i);
            screen.hidden(self);
        }
        // The page may have been closed by its own code.
        if let Some(page) = self.find(key) {
            page.screen = Some(screen);
        }
        Some(result)
    }
    /// The screen on show, if it is a `T`. For views and row builders.
    pub fn screen<T: Screen>(&self) -> Option<&T> {
        let screen: &dyn Any = self.page().screen.as_deref()?;
        screen.downcast_ref()
    }
    /// For handlers: the screen on show, if it is a `T`, together with everything else.
    pub fn with<T: Screen, R>(&mut self, f: impl FnOnce(&mut T, &mut Self) -> R) -> Option<R> {
        let key = self.page().key;
        self.with_page(key, f)
    }
    /// For answers: the screen of a given page, shown or not.
    pub fn with_page<T: Screen, R>(
        &mut self,
        key: PageKey,
        f: impl FnOnce(&mut T, &mut Self) -> R,
    ) -> Option<R> {
        self.with_screen(key, |screen, ui| {
            let screen: &mut dyn Any = screen;
            screen.downcast_mut::<T>().map(|s| f(s, ui))
        })?
    }
    /// For text fields, which need a plain reference into the screen.
    pub fn edit<T: Screen>(
        &mut self,
        pick: impl FnOnce(&mut T) -> &mut TextEdit,
    ) -> Option<&mut TextEdit> {
        let screen: &mut dyn Any = self.tab_mut().page.screen.as_deref_mut()?;
        screen.downcast_mut::<T>().map(pick)
    }
    /// The screen on show, to change it in place. [`Self::with`] gives the rest as well.
    pub fn screen_mut<T: Screen>(&mut self) -> Option<&mut T> {
        let screen: &mut dyn Any = self.tab_mut().page.screen.as_deref_mut()?;
        screen.downcast_mut()
    }
    /// The same for a field that is not always there.
    pub fn edit_opt<T: Screen>(
        &mut self,
        pick: impl FnOnce(&mut T) -> Option<&mut TextEdit>,
    ) -> Option<&mut TextEdit> {
        let screen: &mut dyn Any = self.tab_mut().page.screen.as_deref_mut()?;
        screen.downcast_mut::<T>().and_then(pick)
    }
    pub fn screen_view(&self, cx: &mut Cx<Self>) -> El {
        self.page()
            .screen
            .as_deref()
            .map_or_else(rune::el, |s| s.view(self, cx))
    }
    pub fn page_title(&self, page: &Page) -> String {
        page.screen
            .as_deref()
            .map(|s| s.title(self))
            .unwrap_or_default()
    }
    pub fn takes_back(&self) -> bool {
        self.page()
            .screen
            .as_deref()
            .is_some_and(Screen::takes_back)
    }
    pub fn immersive(&self) -> bool {
        self.page().screen.as_deref().is_some_and(Screen::immersive)
    }

    // ── Background work ──────────────────────────────────────────────────────────────
    /// Answers to this window need its transaction, for focus, scrolling and dialogs.
    pub fn desk(&self) -> Desk {
        Desk {
            window: Some(self.window().key.clone()),
            ..self.application_desk()
        }
    }
    /// For work outside the windows, such as the taskbar. No view reads the result.
    pub(crate) fn application_desk(&self) -> Desk {
        Desk {
            window: None,
            replies: self.replies.0.clone(),
            waker: self.waker.clone(),
        }
    }
    /// Do something in the background for the page on show; `done` runs here with the
    /// result, unless the page was closed in the meantime.
    pub fn work<T: Send + 'static>(
        &self,
        scope: &CancellationToken,
        work: impl Future<Output = T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Tx) + Send + 'static,
    ) {
        let (desk, scope) = (self.desk(), scope.clone());
        self.app.exec().spawn(async move {
            tokio_select(&scope, work, |value| {
                desk.put(move |ui, tx| done(ui, value, tx))
            })
            .await;
        });
    }
    /// Work that goes on when the page closes. The answer or a message about a failure
    /// goes to the window that asked, if it is still open.
    pub fn act<T: Send + 'static>(
        &self,
        work: impl Future<Output = sumiya_core::Result<T>> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Tx) + Send + 'static,
    ) {
        let desk = self.desk();
        self.app.exec().spawn(async move {
            match work.await {
                Ok(value) => desk.put(move |ui, tx| done(ui, value, tx)),
                Err(e) if !e.is_cancelled() => {
                    tracing::warn!("{e:#}");
                    desk.put(move |ui, _| ui.overlays().fail(&e));
                }
                Err(_) => {}
            }
        });
    }
    /// Tell the reader about a failure, unless it is only something they cancelled.
    pub fn report(&mut self, e: &Error) {
        if e.is_cancelled() {
            return;
        }
        tracing::warn!("{e:#}");
        self.overlays().fail(e);
    }

    /// Take note of how long the start took, once for each half of it. True when the
    /// window has just shown its content for the first time.
    pub(crate) fn drawn(&self) -> bool {
        let (first, content) = self.begun.get();
        if content {
            return false;
        }
        let (age, now) = (sumiya_platform::uptime(), std::time::Instant::now());
        let ms = age.as_millis() as u64;
        if !first {
            // When each step on the way here was reached, for whoever finds it slow.
            let steps = rune::marks::marks().into_iter().map(|(name, at)| {
                let ago = now.saturating_duration_since(at);
                format!("{name} {}", age.saturating_sub(ago).as_millis())
            });
            let steps = steps.collect::<Vec<_>>().join(", ");
            tracing::info!(ms, steps, "first frame");
        }
        let loaded = self.page().screen.as_deref().is_some_and(Screen::is_loaded);
        if loaded {
            tracing::info!(ms, "content on screen");
        }
        self.begun.set((true, loaded));
        loaded
    }

    /// Runs at the start of every frame.
    pub fn poll(&mut self, tx: &mut Tx) -> bool {
        self.enter(tx.window_key());
        let events = self.events.drain();
        let mut dirty = !events.is_empty() && self.dispatch(&events);
        // Answers can pile up while the window is busy; leave some for the next frame
        // rather than miss this one.
        let start = Instant::now();
        loop {
            if start.elapsed() >= Duration::from_millis(3) {
                tx.wake_after(Duration::ZERO);
                break;
            }
            let reply = if let Some(reply) = self.window_mut().pending.pop_front() {
                dirty = true;
                reply
            } else {
                let Ok((target, reply)) = self.replies.1.try_recv() else {
                    break;
                };
                if let Some(key) = target {
                    if !Arc::ptr_eq(&key, &self.window().key) {
                        if let Some(window) = self.windows.get_mut(key.as_ref())
                            && Arc::ptr_eq(&window.key, &key)
                        {
                            // Returning a change wakes the other windows sharing this state.
                            window.pending.push_back(reply);
                            dirty = true;
                        }
                        continue;
                    }
                    dirty = true;
                }
                reply
            };
            reply(self, tx);
            self.enter(tx.window_key());
        }
        // Android polls the inbox while stopped. Only visible screens need ticks.
        let visible = tx.window_visible();
        if visible {
            dirty |= self.covers.poll(self.windows.len() > 1);
            dirty |= self.overlays().tick(tx);
            dirty |= self
                .with_current(|screen, ui| screen.tick(ui, tx))
                .unwrap_or(false);
        }
        let clock = visible
            && self
                .screen::<crate::reader::Reader>()
                .is_some_and(|reader| reader.wants_clock(self));
        if clock != self.window().reader_clock {
            self.window_mut().reader_clock = clock;
            if !clock {
                crate::reader::cancel_clock(tx);
                if !visible && let Some(reader) = self.screen_mut::<crate::reader::Reader>() {
                    reader.reset_clock();
                }
            }
        }
        if !visible {
            return dirty;
        }
        let screen = self.page().screen.as_deref();
        let awake = screen.is_some_and(|s| s.keeps_awake(self));
        let bare = screen.is_some_and(|s| s.is_bare(self));
        let scheme = screen
            // What opens on top has the colours of the theme.
            .filter(|_| crate::theme::is_mobile() && !self.window().overlays.busy())
            .and_then(Screen::bar_scheme)
            .unwrap_or_else(|| crate::system::scheme(self.settings.appearance.theme));
        if awake != self.window().awake {
            self.window_mut().awake = awake;
            crate::system::keep_awake(tx, awake);
        }
        if scheme != self.scheme {
            self.scheme = scheme;
            tx.set_color_scheme(scheme);
        }
        if bare != self.window().bare {
            self.window_mut().bare = bare;
            crate::system::hide_bars(bare);
        }
        dirty
    }
    fn dispatch(&mut self, events: &[Event]) -> bool {
        let mut dirty = false;
        for event in events {
            match event {
                Event::Settings | Event::Library => self.refresh_settings(),
                Event::Notice(notice) => self.overlays().notice(notice),
                Event::LibraryUpdate { done, total, .. } => {
                    self.updating = (done < total).then_some((*done, *total));
                    let frame = crate::theme::frame();
                    dirty |= !frame.phone() && !frame.landscape();
                }
                Event::Manga(ids) => self.covers.refresh(ids),
                _ => {}
            }
            self.desktop_event(event);
        }
        let online = !self.settings.network.offline && self.app.conditions().connection.online;
        if (online && !self.online) || events.contains(&Event::Library) {
            self.covers.retry_missing();
            self.picture_epoch += 1;
        }
        self.online = online;
        // Installing extensions, or what they run on, shows how far it is on all of these.
        let installs = |route: &Route| {
            matches!(
                route,
                Route::Discover
                    | Route::Search(_)
                    | Route::Sources
                    | Route::Source(_)
                    | Route::Extensions
            )
        };
        // Keep progress current in history too. Only a page on show needs a commit.
        let interested = |route: &Route| {
            events.iter().any(|event| match event {
                Event::Download(d) => {
                    matches!(route, Route::Downloads) || *route == Route::Manga(d.manga)
                }
                Event::Queue => {
                    matches!(route, Route::Downloads | Route::Updates | Route::Manga(_))
                }
                Event::LibraryUpdate { .. } => matches!(route, Route::Updates),
                Event::Scan { .. } => matches!(route, Route::Settings(_)),
                Event::Component { .. } => matches!(route, Route::Settings(_)) || installs(route),
                Event::Task => {
                    matches!(route, Route::Downloads | Route::Settings(_)) || installs(route)
                }
                _ => true,
            })
        };
        let previous = self.window().key.clone();
        let mut keys = Vec::new();
        for window in self.windows.values() {
            for page in window.pages().filter(|p| interested(&p.route)) {
                dirty |= window.open && window.tabs[window.active].page.key == page.key;
                keys.push((window.key.clone(), page.key));
            }
        }
        for (window, key) in keys {
            self.enter(Some(&window));
            self.with_screen(key, |screen, ui| {
                for event in events {
                    screen.event(ui, event);
                }
            });
        }
        self.enter(Some(&previous));
        dirty
    }
}

fn close(tab: Tab) {
    for page in tab.back.into_iter().chain([tab.page]).chain(tab.forward) {
        page.scope.cancel();
    }
}

async fn tokio_select<T>(
    scope: &CancellationToken,
    work: impl Future<Output = T>,
    done: impl FnOnce(T),
) {
    let mut work = std::pin::pin!(work);
    let mut gone = std::pin::pin!(scope.cancelled());
    let value = std::future::poll_fn(|cx| {
        use std::task::Poll;
        if gone.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        work.as_mut().poll(cx).map(Some)
    })
    .await;
    if let Some(value) = value {
        done(value);
    }
}

#[derive(Clone)]
pub struct Desk {
    window: Option<Arc<str>>,
    replies: mpsc::Sender<Delivery>,
    waker: Arc<OnceLock<Waker>>,
}
impl Desk {
    /// Have the interface look around, without anything to hand over.
    pub fn wake(&self) {
        if let Some(wake) = self.waker.get() {
            wake();
        }
    }
    pub fn put(&self, reply: impl FnOnce(&mut Ui, &mut Tx) + Send + 'static) {
        if self
            .replies
            .send((self.window.clone(), Box::new(reply)))
            .is_ok()
        {
            self.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_changed_outside_the_window_apply_to_its_textures() {
        crate::test_window(Route::Settings(None), |window| {
            let ui = &mut window.state;
            let original = rune::ImageCache::gpu_budget();
            rune::ImageCache::set_gpu_budget(None);
            ui.app.change_settings(|s| s.cache.texture_mib = Some(256));
            let expected = ui.app.budgets().textures;
            ui.poll(&mut Tx::default());
            let actual = sumiya_renderer::Textures::stats().budget;
            rune::ImageCache::set_gpu_budget(original);
            assert_eq!(actual, expected);
        });
    }

    #[test]
    fn download_progress_rebuilds_only_a_queue_or_the_matching_title() {
        use sumiya_core::{DownloadProgress, DownloadState};

        crate::test_window(Route::Settings(None), |window| {
            let ui = &mut window.state;
            let progress = [Event::Download(DownloadProgress {
                manga: MangaId(7),
                chapter: ChapterId(12),
                state: DownloadState::Active,
                completed: 3,
                pages: Some(11),
                bytes: 42,
                bytes_per_second: 2,
                seconds_left: None,
            })];
            assert!(!ui.dispatch(&progress));
            ui.go(Route::Downloads);
            assert!(ui.dispatch(&progress));
            ui.go(Route::Manga(MangaId(8)));
            assert!(!ui.dispatch(&progress));
            ui.go(Route::Manga(MangaId(7)));
            assert!(ui.dispatch(&progress));
            ui.go(Route::Library);
            assert!(!ui.dispatch(&progress));
            ui.add_window("queue", Route::Downloads);
            assert!(ui.dispatch(&progress));
            assert_eq!(ui.route(), &Route::Library);
        });
    }

    #[test]
    fn an_install_moves_on_every_page_that_shows_it() {
        crate::test_window(Route::Settings(None), |window| {
            let ui = &mut window.state;
            let part = Event::Component {
                id: "jre".to_owned(),
                phase: sumiya_core::ComponentPhase::Verifying,
            };
            for route in [
                Route::Discover,
                Route::Search(String::new()),
                Route::Sources,
                Route::Source(sumiya_core::SourceId(1)),
                Route::Extensions,
            ] {
                ui.go(route);
                assert!(ui.dispatch(&[Event::Task]), "{:?}", ui.route());
                assert!(ui.dispatch(std::slice::from_ref(&part)), "{:?}", ui.route());
            }
            ui.go(Route::Library);
            assert!(!ui.dispatch(&[Event::Task, part]));
        });
    }

    #[test]
    fn a_taskbar_reply_does_not_invalidate_the_page() {
        crate::test_window(Route::Settings(None), |window| {
            let ui = &mut window.state;
            ui.poll(&mut Tx::default());
            let (done, delivered) = mpsc::channel();
            ui.application_desk()
                .put(move |_, _| done.send(()).unwrap());
            assert!(!ui.poll(&mut Tx::default()));
            assert!(delivered.try_recv().is_ok());
        });
    }

    #[test]
    fn hidden_poll_delivers_messages_without_ticking_the_screen() {
        crate::test_window(Route::Settings(None), |window| {
            window.set_live_visible(false);
            window.state.desk().put(|ui, _| {
                ui.overlays().toast(sumiya_core::NoticeLevel::Info, "Saved");
            });
            assert!(window.poll_hidden());
            assert!(window.wake_deadline().is_none());
            window.set_live_visible(true);
            window.frame(0.);
            assert!(window.find("toast-1").is_some());
            assert!(window.wake_deadline().is_some());
        });
    }

    #[test]
    fn replies_navigate_only_the_window_that_asked() {
        crate::test_window(Route::Settings(None), |window| {
            let ui = &mut window.state;
            ui.add_window("other", Route::Settings(Some("home")));
            ui.enter(Some("other"));
            let desk = ui.desk();
            desk.put(|ui, tx| {
                assert_eq!(tx.window_key(), Some("other"));
                ui.go(Route::Settings(Some("library")));
            });
            ui.poll(&mut Tx::default());
            assert_eq!(ui.route(), &Route::Settings(None));
            window.set_window_key(Some("other"));
            window.update(|ui, tx| {
                ui.poll(tx);
                assert_eq!(ui.route(), &Route::Settings(Some("library")));
                ui.close_window("other");
                ui.add_window("other", Route::Settings(None));
                desk.put(|ui, _| ui.go(Route::Settings(Some("home"))));
                ui.poll(tx);
                assert_eq!(ui.route(), &Route::Settings(None));
            });
        });
    }

    #[test]
    fn an_action_that_fails_after_its_window_closes_is_logged_once() {
        use sumiya_diagnostics::{LogConfig, logs};

        // The log subscriber belongs to the whole process.
        const LOG: &str = "SUMIYA_TEST_ACTION_LOG";
        let Some(folder) = std::env::var_os(LOG) else {
            let dir = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("an_action_that_fails_after_its_window_closes_is_logged_once")
                .env(LOG, dir.path())
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let lines = logs::tail(dir.path(), 50);
            for detail in ["late action", "visible action"] {
                assert_eq!(lines.iter().filter(|l| l.contains(detail)).count(), 1);
            }
            return;
        };
        let _log = logs::init(&LogConfig {
            dir: folder.into(),
            name: "test",
            level: "warn".into(),
        })
        .unwrap();
        crate::test_window(Route::Settings(None), |window| {
            let ui = &mut window.state;
            let (wake, ready) = mpsc::channel();
            ui.setup(Arc::new(move || {
                let _ = wake.send(());
            }));
            let poll = |ui: &mut Ui| {
                ready.recv_timeout(Duration::from_secs(5)).unwrap();
                ui.poll(&mut Tx::default());
            };
            poll(ui);
            ui.add_window("other", Route::Settings(None));
            ui.enter(Some("other"));
            let closed = CancellationToken::new();
            let wait = closed.clone();
            ui.act(
                async move {
                    wait.cancelled().await;
                    Err(Error::new(sumiya_core::ErrorKind::Storage, "late action"))
                },
                |_, (), _| {},
            );
            ui.close_window("other");
            closed.cancel();
            poll(ui);
            ui.act(
                async {
                    Err(Error::new(
                        sumiya_core::ErrorKind::Storage,
                        "visible action",
                    ))
                },
                |_, (), _| {},
            );
            poll(ui);
        });
    }

    fn two_notes(leave: impl FnOnce(&mut Ui)) {
        let _turn = crate::speak("en");
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        let book = |name: &str| {
            let book = sumiya_library::LocalBook {
                path: dir.path().join(format!("{name}.cbz")),
                title: name.into(),
                ..Default::default()
            };
            app.library().open_book(&book).unwrap().manga
        };
        let (one, two) = (book("One"), book("Two"));
        let mut ui = Ui::new(app.clone(), Route::Manga(one), true);
        ui.add_window("other", Route::Manga(two));
        let mut window = rune::Runtime::new(
            ui,
            crate::shell::view,
            (1600., 1400.),
            rune::Env::new(true, 1.),
        );
        window.poll = Some(crate::poll);
        for (key, text) in [(MAIN, "Earlier"), ("other", "Next time")] {
            window.set_window_key(Some(key));
            window.frame(1. / 60.);
            let start = Instant::now();
            while window.find("title-notes").is_none() {
                assert!(start.elapsed() < Duration::from_secs(5));
                window.frame(1. / 60.);
            }
            window.click("title-notes");
            window.paste(text);
            window.frame(1. / 60.);
        }
        leave(&mut window.state);
        app.shutdown();
        assert_eq!(app.library().manga(one).unwrap().notes, "Earlier");
        assert_eq!(app.library().manga(two).unwrap().notes, "Next time");
    }

    #[test]
    fn closing_a_second_window_keeps_the_note_just_typed() {
        two_notes(|ui| {
            ui.enter(Some(MAIN));
            ui.close_window("other");
            ui.closed(&mut Tx::default());
        });
    }

    #[test]
    fn a_note_survives_navigation_inside_the_title_handler() {
        two_notes(|ui| {
            ui.with_current(|_, ui| ui.go(Route::Library));
            ui.enter(Some(MAIN));
            ui.with_current(|_, ui| ui.replace(Route::Library));
            ui.quitting();
        });
    }

    #[test]
    fn quitting_without_closing_windows_keeps_both_notes() {
        two_notes(Ui::quitting);
    }
}
