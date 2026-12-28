//! The frame around every screen: the band with the tabs, which is also the title bar of
//! the window, and the sidebar.
use crate::{Route, Ui, kit::*, overlay, state::MAIN};
use rune::{DragPayload, WindowBackdrop};
use std::cell::Cell;
use sumiya_core::{Appearance, Settings, Theme};
use sumiya_i18n::{number, t, t_args};

/// Destinations of the sidebar, in groups.
const PLACES: &[&[(&str, &str, &Icon, Route)]] = &[
    &[
        ("home", "nav-home", &icons::HOME, Route::Home),
        ("library", "nav-library", &icons::LIBRARY, Route::Library),
        (
            "collections",
            "nav-collections",
            &icons::SHELVES,
            Route::Collections,
        ),
        ("updates", "nav-updates", &icons::UPDATES, Route::Updates),
        ("history", "nav-history", &icons::HISTORY, Route::History),
    ],
    &[
        ("discover", "nav-discover", &icons::EXPLORE, Route::Discover),
        ("sources", "nav-sources", &icons::SOURCES, Route::Sources),
        (
            "extensions",
            "nav-extensions",
            &icons::EXTENSIONS,
            Route::Extensions,
        ),
    ],
    &[
        (
            "downloads",
            "nav-downloads",
            &icons::DOWNLOAD,
            Route::Downloads,
        ),
        (
            "statistics",
            "nav-statistics",
            &icons::STATISTICS,
            Route::Statistics,
        ),
    ],
];
/// Names of the places that can be hidden, for the settings.
pub fn places() -> impl Iterator<Item = (&'static str, &'static str)> {
    PLACES
        .iter()
        .flat_map(|g| g.iter())
        .map(|(key, title, _, _)| (*key, *title))
}
/// The places that are not hidden, by group.
fn groups(
    ui: &Ui,
) -> impl Iterator<Item = Vec<&'static (&'static str, &'static str, &'static Icon, Route)>> {
    let hidden = &ui.settings().appearance.sidebar_hidden;
    PLACES
        .iter()
        .map(move |group| {
            let shown = |key: &str| !hidden.iter().any(|h| h == key);
            group.iter().filter(|(key, ..)| shown(key)).collect()
        })
        .filter(|group: &Vec<_>| !group.is_empty())
}
/// What waits to be looked at in a place.
fn news(ui: &Ui, key: &str) -> u32 {
    let status = ui.app.status();
    match key {
        "updates" => status.new_releases,
        "extensions" => status.extension_updates,
        "downloads" => status.queued_downloads,
        _ => 0,
    }
}

fn item_height() -> f32 {
    (touch(36., 46.) * frame().text).round().max(touch(0., 48.))
}

fn place(
    ui: &Ui,
    key: &str,
    title: Cow<'static, str>,
    glyph: &'static Icon,
    route: Route,
    count: u32,
) -> El {
    let c = p();
    let slim = compact_sidebar();
    let active = ui.route().section() == key;
    let mut item = row()
        .key(format!("nav-{key}"))
        .role("link")
        .label(title.clone())
        .a11y_selected(active)
        .focusable(true)
        .no_window_drag()
        .w_full()
        .h(item_height())
        .px(if slim { 0. } else { 10. })
        .gap(11.)
        .center_y()
        .radius(4.)
        .fill(if active { c.raised } else { Color::TRANSPARENT })
        .hover(c.hover)
        .press(c.press)
        .cursor(Cursor::Pointer)
        .child(icon(glyph, 18.).color(if active { c.accent_ink } else { c.ink2 }));
    if active {
        // One stroke for the whole sidebar: it glides from place to place.
        item = item.child(
            el().absolute(
                if slim { -touch(10., 6.) } else { -12. },
                (item_height() - 20.) / 2.,
            )
            .size(3., 20.)
            .fill(c.accent)
            .matched("nav-marker")
            .a11y_hidden(),
        );
    }
    if slim {
        item = item.justify_center().help(title).help_side(Side::Right);
        if count > 0 {
            item = item.child(
                el().absolute(25., item_height() / 2. - 12.)
                    .size(7., 7.)
                    .radius(3.5)
                    .fill(c.accent)
                    .a11y_hidden(),
            );
        }
    } else {
        item = item.child(
            label(
                title,
                body(13.5, if active { 620. } else { 520. }),
                if active { c.ink } else { c.ink2 },
            )
            .grow(1.)
            .shrink()
            .truncate(),
        );
        if count > 0 {
            item = item.child(label(
                sumiya_i18n::number(f64::from(count)),
                figures(13., 600.),
                c.accent_ink,
            ));
        }
    }
    let other = route.clone();
    item.on_press(move |ui: &mut Ui, tx: &mut Tx| {
        if frame().phone() || frame().landscape() {
            ui.go(route.clone());
        } else if tx.mods().cmd {
            ui.open_tab(route.clone(), false);
        } else {
            ui.start(route.clone());
        }
    })
    .on_middle_press(move |ui: &mut Ui| ui.open_tab(other.clone(), false))
}

fn sidebar(ui: &Ui, mica: bool) -> El {
    let c = p();
    let slim = compact_sidebar();
    let width = frame().sidebar;
    // The viewport reaches the edge of the window, where the marker is drawn.
    let inset = if slim { touch(10., 6.) } else { 12. };
    let mut nav = col().key("nav").w_full().gap(2.);
    for (i, shown) in groups(ui).enumerate() {
        if i > 0 {
            nav = nav.child(el().w_full().h(1.).my(9.).fill(c.line).a11y_hidden());
        }
        for (key, title, glyph, route) in shown {
            let mut entry = place(ui, key, t(title), glyph, route.clone(), news(ui, key));
            if let Some((done, total)) = ui.updating.filter(|_| *key == "updates") {
                let words = t_args(
                    "of-total",
                    &[
                        ("done", &number(done.into())),
                        ("total", &number(total.into())),
                    ],
                );
                entry = entry.help(words).child(
                    el().absolute(0., item_height() - 2.)
                        .size((width - inset * 2.) * done as f32 / total.max(1) as f32, 2.)
                        .fill(c.accent)
                        .a11y_hidden(),
                );
            }
            nav = nav.child(entry);
        }
    }
    let mut foot = col().w_full().gap(2.);
    for (on, key, glyph, tip) in [
        (
            ui.settings().network.offline,
            "offline",
            &icons::CLOUD_OFF,
            "offline-mode-on",
        ),
        (
            ui.settings().privacy.incognito,
            "incognito",
            &icons::INCOGNITO,
            "incognito-on",
        ),
    ] {
        if on {
            let mut note = row()
                .key(format!("state-{key}"))
                .role("button")
                .label(t(tip))
                .focusable(true)
                .w_full()
                .h(32.)
                .px(if slim { 0. } else { 10. })
                .gap(11.)
                .center_y()
                .radius(4.)
                .fill(c.accent_soft)
                .cursor(Cursor::Pointer)
                .help(t("press-to-turn-off"))
                .child(icon(glyph, 17.).color(c.accent_ink));
            note = if slim {
                note.justify_center()
            } else {
                note.child(label(t(tip), body(12.5, 560.), c.accent_ink).truncate())
            };
            foot = foot.child(note.on_press(move |ui: &mut Ui| {
                ui.change(|s| match key {
                    "offline" => s.network.offline = false,
                    _ => s.privacy.incognito = false,
                });
            }));
        }
    }
    foot = foot.child(place(
        ui,
        "settings",
        t("nav-settings"),
        &icons::SETTINGS,
        Route::Settings(None),
        0,
    ));
    let mut side = col()
        .key("sidebar")
        .role("navigation")
        .w(width)
        .h_full()
        .pt(10.)
        .pb(12.)
        .fill(if mica { c.rail.alpha(0.80) } else { c.rail })
        .border_sides([0., 1., 0., 0.], c.line)
        .motion(rune::tok::motion::SNAP)
        .child(
            scrolling(
                col()
                    .key("nav-list")
                    .w_full()
                    .grow(1.)
                    .shrink()
                    .min_h(0.)
                    .scroll(Default::default())
                    .child(nav.px(inset)),
            )
            .grow(1.)
            .shrink()
            .min_h(0.),
        )
        .child(foot.px(inset));
    if !ui.settings().appearance.sidebar_collapsed && !frame().mobile {
        side = side.child(handle(width));
    }
    side
}

// ── The frame of a phone ─────────────────────────────────────────────────────────────
/// Places always in sight at the bottom. The others are behind the last button.
const CLOSEST: [&str; 4] = ["home", "library", "updates", "discover"];

fn is_close(key: &str) -> bool {
    CLOSEST.contains(&key)
}
pub(crate) fn primary(route: &Route) -> bool {
    matches!(
        route,
        Route::Home | Route::Library | Route::Updates | Route::Discover
    )
}

/// Only Home carries the brand. Other places supply their own title and actions.
pub(crate) fn home(ui: &Ui, content: El) -> El {
    if !frame().mobile {
        return content;
    }
    let c = p();
    let settings = ui.settings();
    let mut band = row()
        .key("header")
        .w_full()
        .h(56.)
        .pl(16.)
        .pr(6.)
        .gap(9.)
        .center_y()
        .child(ui.brand(30.))
        .child(
            label("Sumiya", display(22., 700.), c.ink)
                .shrink()
                .truncate(),
        )
        .child(el().grow(1.));
    for (on, key, glyph, tip) in [
        (
            settings.network.offline,
            "offline",
            &icons::CLOUD_OFF,
            "offline-mode-on",
        ),
        (
            settings.privacy.incognito,
            "incognito",
            &icons::INCOGNITO,
            "incognito-on",
        ),
    ] {
        if on {
            let mark = tool_state(format!("state-{key}"), glyph, t(tip), true, |ui, _| {
                ui.overlays().show(More)
            });
            band = band.child(mark);
        }
    }
    headed(
        band.child(tool("home-search", &icons::SEARCH, t("search"), |ui, _| {
            ui.go(Route::Search(String::new()))
        })),
        None,
        content.grow(1.).shrink().min_h(0.),
        false,
    )
}
fn spot(
    key: &str,
    title: Cow<'static, str>,
    glyph: &'static Icon,
    on: bool,
    news: bool,
    press: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    let c = p();
    let mut face = el().size(56., 28.).radius(5.).fill(if on {
        c.accent_soft
    } else {
        Color::TRANSPARENT
    });
    face = face.child(
        icon(glyph, 20.)
            .color(if on { c.accent_ink } else { c.ink2 })
            .absolute(18., 4.),
    );
    if news {
        face = face.child(
            el().absolute(36., 3.)
                .size(7., 7.)
                .radius(3.5)
                .fill(c.accent)
                .a11y_hidden(),
        );
    }
    col()
        .key(format!("nav-{key}"))
        .role("link")
        .label(title.clone())
        .a11y_selected(on)
        .focusable(true)
        .grow(1.)
        .shrink()
        .flex_basis(0.)
        .min_w(0.)
        .min_h(if frame().landscape() {
            48.
        } else {
            frame().nav
        })
        .gap(3.)
        .center()
        .press(c.press)
        .cursor(Cursor::Pointer)
        .child(face)
        .child(
            label(
                title,
                // The bar has one height, whatever the size of the texts.
                body(11. / frame().text, if on { 640. } else { 520. }),
                if on { c.ink } else { c.ink2 },
            )
            .truncate(),
        )
        .on_press(press)
}
/// One set of destinations, along the short edge in either orientation.
fn destinations(ui: &Ui) -> El {
    let c = p();
    let f = frame();
    let section = ui.route().section();
    let mut bar = if f.landscape() {
        col()
            .key("rail")
            .w(f.sidebar)
            .h_full()
            .scroll(Default::default())
            .border_sides([0., 1., 0., 0.], c.line)
    } else {
        row()
            .key("bottom")
            .w_full()
            .h(f.nav)
            .border_sides([1., 0., 0., 0.], c.line)
    }
    .role("navigation")
    .px(4.)
    .fill(c.rail);
    let mut others = 0;
    for (key, title, glyph, route) in groups(ui).flatten() {
        if is_close(key) {
            bar = bar.child(spot(
                key,
                t(title),
                glyph,
                section == *key,
                news(ui, key) > 0,
                |ui, _| ui.start(route.clone()),
            ));
        } else {
            others += news(ui, key);
        }
    }
    bar.child(spot(
        "more",
        t("nav-more"),
        &icons::MORE,
        !is_close(section),
        others > 0 || ui.settings().network.offline || ui.settings().privacy.incognito,
        |ui, _| ui.overlays().show(More),
    ))
}
/// Something to turn on and off, in a line like those of the places.
fn turned(title: &'static str, glyph: &'static Icon, on: bool, set: fn(&mut Settings, bool)) -> El {
    let c = p();
    let flip = move |ui: &mut Ui, on| ui.change(|s| set(s, on));
    row()
        .w_full()
        .h(item_height())
        .px(10.)
        .gap(11.)
        .center_y()
        .child(icon(glyph, 18.).color(c.ink2))
        .child(
            label(t(title), body(13.5, 520.), c.ink2)
                .grow(1.)
                .shrink()
                .truncate(),
        )
        .child(switch(format!("more-{title}"), t(title), on, flip))
}
/// The other places, and what one turns on and off on the way.
struct More;
impl overlay::Dialog for More {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let settings = ui.settings();
        let shortcut = |key: &'static str, text, glyph| {
            row()
                .key(key)
                .role("button")
                .label(t(text))
                .focusable(true)
                .w_full()
                .h(item_height())
                .px(10.)
                .gap(11.)
                .center_y()
                .press(c.press)
                .child(icon(glyph, 18.).color(c.accent_ink))
                .child(label(t(text), body(14., 600.), c.ink).shrink().truncate())
        };
        let mut list = col()
            .w_full()
            .px(12.)
            .child(
                shortcut("more-search", "search", &icons::SEARCH)
                    .on_press(|ui: &mut Ui| ui.go(Route::Search(String::new()))),
            )
            .child(
                shortcut("more-palette", "command-palette", &icons::KEYBOARD).on_press(
                    |ui: &mut Ui, tx: &mut Tx| {
                        ui.overlays().close_dialog();
                        crate::palette::open(ui, tx);
                    },
                ),
            );
        for (key, title, glyph, route) in groups(ui).flatten().filter(|x| !is_close(x.0)) {
            list = list.child(place(
                ui,
                key,
                t(title),
                glyph,
                route.clone(),
                news(ui, key),
            ));
        }
        list = list.child(place(
            ui,
            "settings",
            t("nav-settings"),
            &icons::SETTINGS,
            Route::Settings(None),
            0,
        ));
        list = list.child(el().w_full().h(1.).my(8.).fill(c.line).a11y_hidden());
        list = list
            .child(turned(
                "set-privacy-incognito",
                &icons::INCOGNITO,
                settings.privacy.incognito,
                |s, on| s.privacy.incognito = on,
            ))
            .child(turned(
                "set-network-offline",
                &icons::CLOUD_OFF,
                settings.network.offline,
                |s, on| s.network.offline = on,
            ));
        overlay::from_below("more", t("nav-more"), list)
    }
}
/// The edge of the sidebar can be dragged; dragged far enough it folds into icons.
fn handle(width: f32) -> El {
    el().key("sidebar-handle")
        .absolute(width - 4., 0.)
        .size(7., frame().h - BAR)
        .cursor(Cursor::ResizeEw)
        .no_window_drag()
        .hover_fill(p().accent.alpha(0.4))
        .a11y_hidden()
        .on_drag(move |ui: &mut Ui, d, tx| {
            tx.instant();
            if d.clicks >= 2 {
                ui.change(|s| s.appearance.sidebar_width = 212);
                return;
            }
            let wanted = width + d.x - d.start_x;
            ui.change(|s| {
                s.appearance.sidebar_width = wanted.clamp(168., 360.) as u16;
                if d.phase == rune::Phase::Up {
                    s.appearance.sidebar_collapsed = wanted < 120.;
                }
            });
        })
}

struct Dragged(usize);

/// The band at the top: back and forward, the tabs, search.
fn band(ui: &Ui) -> El {
    let c = p();
    let f = frame();
    let window = ui.window();
    let mut tabs = row()
        .key("tabs")
        .role("tablist")
        .shrink()
        .min_w(0.)
        .h_full()
        .gap(2.)
        .items_end();
    let count = window.tabs.len();
    let search = if f.w < 900. { 34. } else { 190. };
    let shortcut = if f.w >= 900. && !f.mobile {
        crate::commands::keys(ui, "palette").into_iter().next()
    } else {
        None
    };
    // What is left between the arrows on one side and the search on the other.
    let room = f.w - f.sidebar - 72. - 60. - search - f.trailing - 8.;
    let width = (room / count as f32).clamp(84., 220.);
    for (i, tab) in window.tabs.iter().enumerate() {
        let on = i == window.active;
        let title = ui.page_title(&tab.page);
        let mut face = row()
            .key(format!("tab-{}", tab.key))
            .role("tab")
            .label(title.clone())
            .a11y_selected(on)
            .focusable(true)
            .no_window_drag()
            .w(width)
            .h(BAR - 10.)
            .pl(12.)
            .pr(5.)
            .gap(6.)
            .center_y()
            .corners([5., 5., 0., 0.])
            .fill(if on { c.bg } else { Color::TRANSPARENT })
            .hover(if on { Color::TRANSPARENT } else { c.hover })
            .hover_group()
            .cursor(Cursor::Pointer)
            .motion(rune::tok::motion::SNAP)
            .child(
                label(
                    title.clone(),
                    body(12.5, if on { 600. } else { 500. }),
                    if on { c.ink } else { c.ink2 },
                )
                .grow(1.)
                .shrink()
                .truncate()
                .help_when_truncated(title.clone()),
            )
            .on_press(move |ui: &mut Ui| ui.select_tab(i))
            .on_middle_press(move |ui: &mut Ui| ui.close_tab(i))
            .on_secondary_press(move |ui: &mut Ui, at, _| {
                let items = tab_menu(ui, i);
                ui.overlays().context_menu(at.x, at.y, items);
            })
            .draggable(move |_: &Ui| Some(DragPayload::new(Dragged(i))))
            .drag_preview_label(title)
            .accepts_payload(|_: &Ui, payload| payload.is::<Dragged>())
            .on_payload_drop_as(move |ui: &mut Ui, from: &Dragged, _, _| ui.move_tab(from.0, i));
        if count > 1 {
            face = face.child(
                row()
                    .key("close")
                    .role("button")
                    .label(t("close-tab"))
                    .size(22., 22.)
                    .center()
                    .radius(3.)
                    .hover(c.hover)
                    .group_opacity(if on { 1. } else { 0. }, 1.)
                    .cursor(Cursor::Pointer)
                    .child(icon(&icons::CLOSE, 12.).color(c.ink3))
                    .on_press(move |ui: &mut Ui| ui.close_tab(i)),
            );
        }
        tabs = tabs.child(face);
    }
    let arrow = |key: &'static str, glyph, tip: &'static str, forward: bool| {
        let on = ui.can_go(forward);
        tool(key, glyph, t(tip), move |ui, _| ui.step(forward))
            .disabled(!on)
            .opacity(if on { 1. } else { 0.35 })
    };
    let brand = row()
        .key("brand")
        .w(f.sidebar)
        .h_full()
        .px(if compact_sidebar() { 0. } else { 16. })
        .gap(8.)
        .center_y()
        .window_drag()
        .child(ui.brand(30.));
    let brand = if compact_sidebar() {
        brand.justify_center()
    } else {
        brand.child(label("Sumiya", display(20., 700.), c.ink).mt(1.))
    };
    row()
        .key("band")
        .w_full()
        .h(BAR)
        .pr(f.trailing + 8.)
        .center_y()
        .window_drag()
        .fill(c.rail.alpha(if mica_on(ui) { 0.80 } else { 1. }))
        .child(brand)
        .child(arrow("go-back", &icons::BACK, "command-back", false))
        .child(arrow("go-forward", &icons::NEXT, "command-forward", true).mr(8.))
        .child(tabs)
        .child(
            tool("tab-new", &icons::PLUS, t("command-new-tab"), |ui, _| {
                ui.open_tab(Route::Home, true)
            })
            .ml(2.),
        )
        .child(el().grow(1.).h_full().window_drag())
        .child(
            row()
                .key("palette-button")
                .role("button")
                .label(t("command-palette"))
                .focusable(true)
                .no_window_drag()
                .h(30.)
                .w(search)
                .px(9.)
                .gap(8.)
                .center_y()
                .radius(4.)
                .fill(c.surface)
                .border(1., c.line)
                .hover(c.hover)
                .cursor(Cursor::Pointer)
                .child(icon(&icons::SEARCH, 14.).color(c.ink3))
                .children((f.w >= 900.).then(|| {
                    label(t("search"), body(12.5, 480.), c.ink3)
                        .grow(1.)
                        .shrink()
                        .truncate()
                }))
                .children(shortcut.map(|key| label(key, body(11., 560.), c.ink3).nowrap()))
                .on_press(crate::palette::open),
        )
}
fn tab_menu(ui: &Ui, i: usize) -> Vec<overlay::Item> {
    use overlay::Item;
    let window = ui.window();
    let many = window.tabs.len() > 1;
    let route = window.tabs[i].page.route.clone();
    let again = route.clone();
    let mut items = vec![
        Item::new("tab-duplicate", t("duplicate-tab"), move |ui, _| {
            ui.open_tab(again.clone(), true)
        })
        .glyph(&icons::COPY),
    ];
    if crate::system::HAS_WINDOWS {
        items.push(
            Item::new("tab-window", t("move-to-new-window"), move |ui, tx| {
                open_window(ui, tx, route.clone());
                if many {
                    ui.close_tab(i);
                }
            })
            .glyph(&icons::WINDOW),
        );
    }
    items.extend([
        Item::rule(),
        Item::new("tab-close", t("close-tab"), move |ui, _| ui.close_tab(i))
            .glyph(&icons::CLOSE)
            .command(ui, "close-tab"),
        Item::new("tab-close-others", t("close-other-tabs"), move |ui, _| {
            let keep = ui.window().tabs[i].key;
            let mut n = ui.window().tabs.len();
            while n > 0 {
                n -= 1;
                if ui.window().tabs.len() > 1 && ui.window().tabs[n].key != keep {
                    ui.close_tab(n);
                }
            }
        })
        .enabled(many),
    ]);
    items
}

thread_local! {
    /// The window was opened to let the desktop through: it cannot change its mind later.
    pub static CLEAR: Cell<bool> = const { Cell::new(false) };
    static MICA: Cell<bool> = const { Cell::new(false) };
}
/// What the system puts behind a window that lets the desktop through: the colours of the
/// wallpaper, or a blurred picture of what is there.
pub const MATERIAL: WindowBackdrop = if cfg!(windows) {
    WindowBackdrop::Mica
} else {
    WindowBackdrop::Blur
};
pub fn is_clear(appearance: &Appearance) -> bool {
    appearance.mica && appearance.theme != Theme::Amoled && crate::system::HAS_WINDOWS
}
fn mica_on(ui: &Ui) -> bool {
    MICA.get() && is_clear(&ui.settings().appearance)
}

pub fn view(ui: &Ui, cx: &mut Cx<Ui>) -> El {
    ui.enter(cx.window_key());
    let immersive = ui.immersive();
    crate::theme::set(ui, cx, immersive);
    MICA.set(CLEAR.get() && cx.window_backdrop_supported(MATERIAL));
    let c = p();
    let page = ui.page();
    let f = frame();
    let content = ui
        .screen_view(cx)
        .key(format!("page-{}", page.key))
        .transition(transition(false));
    let mut root = if immersive {
        el().w_full().h_full().child(content)
    } else if f.phone() {
        col()
            .w_full()
            .h_full()
            .child(
                el().key("stage")
                    .role("main")
                    .w_full()
                    .grow(1.)
                    .shrink()
                    .min_h(0.)
                    .fill(c.bg)
                    .child(content.w_full().h_full()),
            )
            .children((f.nav > 0.).then(|| destinations(ui)))
    } else {
        col()
            .w_full()
            .h_full()
            .children((!f.mobile).then(|| band(ui)))
            .child(
                row()
                    .w_full()
                    .grow(1.)
                    .shrink()
                    .min_h(0.)
                    .child(if f.landscape() {
                        destinations(ui)
                    } else {
                        sidebar(ui, mica_on(ui))
                    })
                    .child(
                        el().key("stage")
                            .role("main")
                            .grow(1.)
                            .shrink()
                            .min_w(0.)
                            .h_full()
                            .fill(c.bg)
                            .child(content.w_full().h_full()),
                    ),
            )
    };
    for layer in overlay::layers(ui, cx) {
        root = root.child(layer);
    }
    if f.mobile {
        // Under the bars of the system and around the camera there is only the colour.
        let [x, y, ..] = f.whole;
        root = el()
            .w_full()
            .h_full()
            .fill(c.bg)
            .child(root.absolute(-x, -y).size(f.w, f.h));
        if ui.can_go(false) || ui.window().overlays.busy() || ui.takes_back() {
            // With somebody to hear it Android leaves the gesture to us, which then comes
            // as Escape. Without, it shows the way out of the application by itself.
            root = root.on_back_gesture(|_: &mut Ui, e, _| {
                !matches!(e, rune::BackGestureEvent::Committed)
            });
        }
    }
    root.on_key_up(|ui: &mut Ui, key, tx| {
        ui.with_current(|screen, ui| screen.key_up(ui, key, tx))
            .unwrap_or(false)
    })
    .on_drop_hover(|ui: &mut Ui, over, _| ui.window_mut().dropping = over)
    .on_drop_files(|ui: &mut Ui, files, _| crate::files::drop(ui, files))
}

/// Another window on the same library, for a second monitor.
pub fn open_window(ui: &mut Ui, tx: &mut Tx, route: Route) {
    let key = (1..)
        .map(|n| format!("window-{n}"))
        .find(|k| !ui.windows.contains_key(k))
        .unwrap_or_else(|| MAIN.to_owned());
    ui.add_window(&key, route);
    tx.open_shared_window(
        rune::SharedWindowSpec::new(key, "Sumiya", (1180., 820.), view)
            .min_size((640., 480.))
            .on_key(crate::key)
            .poll(crate::poll)
            .on_focus(crate::focus)
            .on_close(|ui: &mut Ui, tx: &mut Tx| {
                if let Some(key) = tx.window_key().map(str::to_owned) {
                    ui.close_window(&key);
                    ui.quit_if_alone(tx);
                }
            })
            .titlebar(crate::theme::titlebar()),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palette_shows_its_first_shortcut_or_none() {
        crate::test_window(Route::Settings(None), |window| {
            let shown = |window: &rune::Runtime<Ui>, text| {
                window
                    .elements()
                    .iter()
                    .any(|e| e.text.as_deref() == Some(text))
            };
            window.state.change(|s| {
                s.shortcuts
                    .0
                    .insert("palette".into(), vec!["F8".into(), "F9".into()]);
            });
            window.frame(1. / 60.);
            assert!(shown(window, "F8"));
            assert!(!shown(window, "F9"));
            window.update(|ui, _| {
                ui.change(|s| s.shortcuts.0.get_mut("palette").unwrap().clear());
            });
            window.frame(1. / 60.);
            // Rune keeps the outgoing label in the tree until its exit finishes.
            window.settle_all();
            window.frame(1. / 60.);
            assert!(!shown(window, "F8"));
            assert!(!shown(window, "Ctrl+K"));
        });
    }
}
