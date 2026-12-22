//! The one value every window draws from.
//!
//! A window holds tabs, a tab holds the pages visited in it, a page holds a screen.
//! Screens live in their own modules and never see each other: they talk to the rest
//! through [`Ui`]. Work happens in services; what comes back is a closure that runs here,
//! on the interface thread, if the page that asked is still open.
use crate::{brand::Brand, covers::Covers, desktop::Desktop, overlay::Overlays};
use rune::{Cx, El, KeyEvent, TextEdit, Tx, Waker};
use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::BTreeMap,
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
    /// Keys nobody else took. True when used.
    fn key(&mut self, ui: &mut Ui, key: &KeyEvent, tx: &mut Tx) -> bool {
        false
    }
    /// A key was let go. True when that meant something.
    fn key_up(&mut self, ui: &mut Ui, key: &KeyEvent, tx: &mut Tx) -> bool {
        false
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
    /// What it shows has arrived: the first frame after this is the end of the start.
    fn is_loaded(&self) -> bool {
        true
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
pub struct Window {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub overlays: Overlays,
    pub full_screen: bool,
    /// The display is being kept on for this window.
    awake: bool,
    /// Files are being dragged over the window.
    pub dropping: bool,
    pub focused: bool,
}

pub const MAIN: &str = "main";
const HISTORY: usize = 40;

type Reply = Box<dyn FnOnce(&mut Ui, &mut Tx) + Send>;

pub struct Ui {
    pub app: App,
    settings: Arc<Settings>,
    pub windows: BTreeMap<String, Window>,
    /// The window whose view or handler is running.
    current: RefCell<String>,
    serial: Cell<u64>,
    replies: (mpsc::Sender<Reply>, mpsc::Receiver<Reply>),
    waker: Arc<OnceLock<Waker>>,
    events: Subscription,
    pub covers: Covers,
    /// Titles looked at, and in all, while the library is being updated.
    pub updating: Option<(u32, u32)>,
    brand: Brand,
    /// Colour of the cover the current page is about, for the dynamic accent.
    tint: Cell<Option<u32>>,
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
            updating: None,
            brand: Brand::default(),
            app,
            windows: BTreeMap::new(),
            current: RefCell::new(MAIN.to_owned()),
            serial: Cell::new(1),
            replies: mpsc::channel(),
            waker,
            events,
            tint: Cell::new(None),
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
        let before = self.settings.clone();
        self.app.change_settings(edit);
        self.settings = self.app.settings();
        crate::screens::settings_applied(self, &before);
    }
    /// The icon of the application in a square `size` points wide.
    pub fn brand(&self, size: f32) -> El {
        self.brand.draw(&self.covers, size)
    }
    pub fn cover_tint(&self) -> Option<u32> {
        self.tint.get()
    }
    /// Called while a page builds, by pages that are about one title.
    pub fn use_tint(&self, tint: Option<u32>) {
        self.tint.set(tint);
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
        let tab = self.make_tab(route);
        self.windows.insert(
            key.to_owned(),
            Window {
                tabs: vec![tab],
                active: 0,
                overlays: Overlays::default(),
                full_screen: false,
                awake: false,
                dropping: false,
                focused: true,
            },
        );
    }
    pub fn close_window(&mut self, key: &str) {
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
        let key = self.window_key();
        let key = if self.windows.contains_key(&key) {
            key
        } else {
            MAIN.to_owned()
        };
        self.windows
            .get_mut(&key)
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
        self.overlays().dismiss_all();
        self.with_current(|screen, ui| screen.hidden(ui));
        self.tint.set(None);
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
    pub fn immersive(&self) -> bool {
        self.page().screen.as_deref().is_some_and(Screen::immersive)
    }

    // ── Background work ──────────────────────────────────────────────────────────────
    /// A hand for other threads to put something on the interface's desk.
    pub fn desk(&self) -> Desk {
        Desk {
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
    /// Work that belongs to the application rather than to a page: it goes on when the
    /// page closes, and a failure is shown as a message.
    pub fn act<T: Send + 'static>(
        &self,
        work: impl Future<Output = sumiya_core::Result<T>> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Tx) + Send + 'static,
    ) {
        let desk = self.desk();
        self.app.exec().spawn(async move {
            let result = work.await;
            desk.put(move |ui, tx| match result {
                Ok(value) => done(ui, value, tx),
                Err(e) => ui.report(&e),
            });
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
        let mut dirty = false;
        let events = self.events.drain();
        if !events.is_empty() {
            dirty = true;
            self.dispatch(&events);
        }
        // Answers can pile up while the window is busy; leave some for the next frame
        // rather than miss this one.
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(3) {
            let Ok(reply) = self.replies.1.try_recv() else {
                break;
            };
            reply(self, tx);
            dirty = true;
        }
        if dirty {
            tx.request_poll();
        }
        dirty |= self.covers.poll();
        dirty |= self.overlays().tick(tx);
        dirty |= self
            .with_current(|screen, ui| screen.tick(ui, tx))
            .unwrap_or(false);
        let awake = self
            .page()
            .screen
            .as_deref()
            .is_some_and(|s| s.keeps_awake(self));
        if awake != self.window().awake {
            self.window_mut().awake = awake;
            tx.set_keep_awake(awake);
        }
        dirty
    }
    fn dispatch(&mut self, events: &[Event]) {
        for event in events {
            match event {
                Event::Settings => self.settings = self.app.settings(),
                Event::Notice(notice) => self.overlays().notice(notice),
                Event::LibraryUpdate { done, total, .. } => {
                    self.updating = (done < total).then_some((*done, *total));
                }
                Event::Manga(ids) => self.covers.refresh(ids),
                _ => {}
            }
            self.desktop_event(event);
        }
        let keys: Vec<PageKey> = self
            .windows
            .values()
            .flat_map(|w| &w.tabs)
            .flat_map(|t| t.back.iter().chain(Some(&t.page)).chain(&t.forward))
            .map(|p| p.key)
            .collect();
        for key in keys {
            self.with_screen(key, |screen, ui| {
                for event in events {
                    screen.event(ui, event);
                }
            });
        }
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
    replies: mpsc::Sender<Reply>,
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
        if self.replies.send(Box::new(reply)).is_ok()
            && let Some(wake) = self.waker.get()
        {
            wake();
        }
    }
}
