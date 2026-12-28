//! Collections, categories and tags: seeing them, making them, putting them in order.
pub mod editor;
mod manage;
pub mod rules;

use super::{
    Ctx,
    library::{act, trouble},
};
use crate::{
    Route, Ui,
    kit::*,
    overlay::{self, Item},
    state::Screen,
};
use manage::Naming;
use rune::{DragPayload, Key, KeyEvent, TextEdit};
use std::rc::Rc;
use sumiya_core::{Collection, CollectionId, Error, Event, MangaSummary};
use sumiya_i18n::{t, t_args};
use sumiya_services::lists::{Gathered, Shelves};

const MAX: f32 = 1720.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Collections,
    Categories,
    Tags,
}
const TABS: [Tab; 3] = [Tab::Collections, Tab::Categories, Tab::Tags];

/// A collection being dragged to another place.
struct Moved(CollectionId);

pub struct CollectionsScreen {
    ctx: Ctx,
    tab: Tab,
    found: Option<Rc<Vec<Gathered>>>,
    shelves: Option<Shelves>,
    failed: Option<Error>,
    stale: bool,
    busy: bool,
    /// The name of a new category or tag.
    fresh: TextEdit,
    creating: bool,
    last_load: std::time::Instant,
    /// The entry whose name is being changed.
    naming: Option<Naming>,
    /// What a dragged entry would land before.
    landing: Option<usize>,
    place: Place,
    version: u64,
}

/// Forget a collection; its titles stay. `leave` goes back from its own page.
pub fn delete(ui: &mut Ui, collection: &Collection, leave: bool) {
    let (app, id) = (ui.app.clone(), collection.id);
    let text = t_args("notice-deleted", &[("name", &collection.name)]);
    ui.act(
        async move { app.delete_collection(id).await },
        move |ui, undo, _| {
            if leave && *ui.route() == Route::Collection(id) {
                ui.replace(Route::Collections);
            }
            act::done(ui, text, undo);
        },
    );
}

fn screen(ui: &mut Ui, f: impl FnOnce(&mut CollectionsScreen, &mut Ui)) {
    ui.with::<CollectionsScreen, _>(f);
}

impl CollectionsScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx) -> Self {
        let mut s = Self {
            ctx,
            tab: Tab::default(),
            found: None,
            shelves: None,
            failed: None,
            stale: false,
            busy: false,
            fresh: TextEdit::new(""),
            creating: false,
            last_load: std::time::Instant::now(),
            naming: None,
            landing: None,
            place: Place::default(),
            version: 0,
        };
        s.load(ui);
        s
    }
    fn load(&mut self, ui: &mut Ui) {
        self.last_load = std::time::Instant::now();
        self.stale = false;
        self.busy = true;
        let app = ui.app.clone();
        let page = self.ctx.page;
        let work = async move { Ok((app.gathered(3).await?, app.shelves().await?)) };
        ui.work(
            &self.ctx.scope,
            work,
            move |ui, result: sumiya_core::Result<_>, _| {
                ui.with_page::<Self, _>(page, |s, _| {
                    s.busy = false;
                    s.version += 1;
                    match result {
                        Ok((found, shelves)) => {
                            s.failed = None;
                            s.found = Some(Rc::new(found));
                            s.shelves = Some(shelves);
                        }
                        Err(e) => s.failed = Some(e),
                    }
                });
            },
        );
    }
    /// Move a collection before the one at `to`, or to the end.
    fn arrange(&mut self, ui: &mut Ui, id: CollectionId, to: usize) {
        self.landing = None;
        let Some(found) = &self.found else { return };
        let before: Vec<CollectionId> = found.iter().map(|g| g.collection.id).collect();
        let order = moved(&before, id, to);
        if order == before {
            return;
        }
        let app = ui.app.clone();
        ui.act(
            async move {
                app.query(move |library| library.reorder_collections(&order))
                    .await
            },
            |_, (), _| {},
        );
    }

    fn overview(&self, width: f32, g: f32) -> El {
        let Some(found) = &self.found else {
            return col().w_full().px(g).child(skeleton());
        };
        if found.is_empty() {
            return el().w_full().h_full().grow(1.).px(g).pb(32.).child(empty(
                t("empty-collections"),
                t("empty-collections-hint"),
                vec![
                    button("collection-new", t("collection-new"))
                        .primary()
                        .glyph(&icons::PLUS)
                        .on(|ui, tx| editor::open(ui, tx, None, None)),
                    button("collection-new-smart", t("collection-new-smart"))
                        .glyph(&icons::SPARK)
                        .on(editor::open_smart),
                ],
                false,
            ));
        }
        let gap = dense(28., 24., 18.);
        let (cols, w) = columns(width, 236.0_f32.min((width - gap) / 2.), gap);
        let h = mosaic_height(w) + 8. + (44. * frame().text).round();
        let list = found.clone();
        let cards = wall(
            found.len(),
            (cols, w),
            h,
            gap,
            self.version,
            move |ui: &Ui, i, w| {
                let landing = ui.screen::<Self>().is_some_and(|s| s.landing == Some(i));
                list.get(i).map_or_else(el, |g| card(ui, g, i, w, landing))
            },
            |_, _| false,
        );
        scroller_at(
            "collections-scroll",
            &self.place,
            col().w_full().px(g).pt(2.).pb(40.).child(cards),
        )
    }
}

/// `list` with `id` before the item that is at `to` now.
pub fn moved<T: PartialEq + Copy>(list: &[T], id: T, to: usize) -> Vec<T> {
    let target = list.get(to).copied();
    if target == Some(id) {
        return list.to_vec();
    }
    let mut out: Vec<T> = list.iter().copied().filter(|x| *x != id).collect();
    let at = target
        .and_then(|t| out.iter().position(|x| *x == t))
        .unwrap_or(out.len());
    out.insert(at, id);
    out
}

fn mosaic_height(w: f32) -> f32 {
    (w * 0.62 * 1.5).round()
}
/// One cover, large, and two more beside it.
pub fn mosaic(ui: &Ui, titles: &[MangaSummary], w: f32) -> El {
    let c = p();
    let h = mosaic_height(w);
    let big = (w * 0.62).round();
    let small = w - big - 3.;
    let half = ((h - 3.) / 2.).floor();
    let part = |m: Option<&MangaSummary>, w: f32, h: f32| match m {
        Some(m) => {
            let face = el().size(w, h).clip_rounded(0.).fill(c.surface);
            match ui.covers.get(m.id, m.cover_revision, w.max(h / 1.5)) {
                Some(art) => face.child(
                    el().key("art")
                        .absolute(0., 0.)
                        .size(w, h)
                        .pixels_fit(art, rune::SurfaceFit::Fill)
                        .transition(transition(false)),
                ),
                None => face.center().child(
                    label(
                        m.title
                            .chars()
                            .find(|c| c.is_alphanumeric())
                            .map_or_else(String::new, |c| c.to_uppercase().collect()),
                        display(w * 0.4, 650.),
                        c.ink3,
                    )
                    .a11y_hidden(),
                ),
            }
        }
        None => el().size(w, h).fill(c.surface),
    };
    row()
        .size(w, h)
        .gap(3.)
        .radius(4.)
        .clip_rounded(4.)
        .child(part(titles.first(), big, h))
        .child(
            col()
                .gap(3.)
                .child(part(titles.get(1), small, half))
                .child(part(titles.get(2), small, h - half - 3.)),
        )
}
/// What is under a mosaic.
pub fn legend(c: &Collection) -> El {
    let ink = p();
    let mut line = row().w_full().gap(6.).center_y();
    if c.rule.is_some() {
        line = line.child(
            icon(&icons::SPARK, 13.)
                .color(ink.accent_ink)
                .role("img")
                .label(t("collection-smart")),
        );
    }
    col()
        .w_full()
        .gap(3.)
        .child(
            line.child(
                label(c.name.clone(), body(14., 600.), ink.ink)
                    .truncate()
                    .shrink()
                    .group_color(ink.accent_ink),
            ),
        )
        .child(label(
            t_args("titles-count", &[("count", &c.count.to_string())]),
            body(12., 450.),
            ink.ink3,
        ))
}

fn card(ui: &Ui, g: &Gathered, i: usize, w: f32, landing: bool) -> El {
    let c = p();
    let (id, about) = (g.collection.id, g.collection.clone());
    let name = about.name.clone();
    let mut face = col()
        .key(format!("collection-{id}"))
        .role("button")
        .label(format!(
            "{}, {}",
            about.name,
            t_args("titles-count", &[("count", &about.count.to_string())])
        ))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w(w)
        .gap(8.)
        .hover_group()
        .press_scale(0.985)
        .child(mosaic(ui, &g.titles, w))
        .child(legend(&about));
    if landing {
        face = face.child(
            el().absolute(-13., 0.)
                .size(3., mosaic_height(w))
                .radius(1.5)
                .fill(c.accent)
                .inert(),
        );
    }
    let menu = move |ui: &mut Ui, x, y| {
        let (edit, gone) = (about.clone(), about.clone());
        let last = ui
            .screen::<CollectionsScreen>()
            .and_then(|s| s.found.as_ref())
            .map_or(0, |f| f.len());
        let title = if about.rule.is_some() {
            "collection-edit-rules"
        } else {
            "collection-edit"
        };
        let items = vec![
            Item::new("open", t("open"), move |ui, _| ui.go(Route::Collection(id)))
                .glyph(&icons::OPEN),
            Item::new("open-tab", t("open-in-new-tab"), move |ui, _| {
                ui.open_tab(Route::Collection(id), false)
            })
            .in_tab(),
            Item::rule(),
            Item::new("edit", t(title), move |ui, tx| {
                editor::open(ui, tx, Some(edit.clone()), None)
            })
            .glyph(&icons::EDIT),
            Item::new("up", t("move-up"), move |ui, _| {
                screen(ui, |s, ui| s.arrange(ui, id, i.saturating_sub(1)))
            })
            .glyph(&icons::UP)
            .enabled(i > 0),
            Item::new("down", t("move-down"), move |ui, _| {
                screen(ui, |s, ui| s.arrange(ui, id, i + 2))
            })
            .glyph(&icons::DOWN)
            .enabled(i + 1 < last),
            Item::rule(),
            Item::new("delete", t("collection-delete"), move |ui, _| {
                delete(ui, &gone, false)
            })
            .glyph(&icons::TRASH)
            .danger(),
        ];
        ui.overlays().context_menu(x, y, items);
    };
    // A hold lifts the card for reordering, so the menu needs its own entrance.
    if frame().mobile {
        let open = menu.clone();
        face = face.child(
            tool(
                format!("collection-{id}-more"),
                &icons::MORE,
                t("more"),
                move |ui, _| open(ui, 0., 0.),
            )
            .absolute(w - 52., 4.)
            .fill(c.surface),
        );
    }
    face.on_press(move |ui: &mut Ui, tx: &mut Tx| {
        if tx.mods().cmd {
            ui.open_tab(Route::Collection(id), false);
        } else {
            ui.go(Route::Collection(id));
        }
    })
    .on_middle_press(move |ui: &mut Ui| ui.open_tab(Route::Collection(id), false))
    .on_secondary_press(move |ui: &mut Ui, at, _| menu(ui, at.x, at.y))
    .draggable(move |_: &Ui| Some(DragPayload::new(Moved(id))))
    .drag_preview_label(name)
    .accepts_payload(|_: &Ui, payload| payload.is::<Moved>())
    .on_payload_hover(move |ui: &mut Ui, hover, _| {
        screen(ui, |s, _| {
            s.landing = (hover.phase() != rune::PayloadHoverPhase::Leave).then_some(i)
        });
    })
    .on_payload_drop_as(move |ui: &mut Ui, moved: &Moved, _, _| {
        screen(ui, |s, ui| s.arrange(ui, moved.0, i))
    })
}

impl Screen for CollectionsScreen {
    fn title(&self, _: &Ui) -> String {
        t("nav-collections").into_owned()
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let g = gutter(MAX);
        let width = (room() - 2. * g).floor();
        let body = match &self.failed {
            Some(e) => trouble(e, g, |ui, _| {
                screen(ui, |s, ui| {
                    s.failed = None;
                    s.load(ui);
                });
            }),
            None => match self.tab {
                Tab::Collections => self.overview(width, g),
                Tab::Categories => self.categories(g),
                Tab::Tags => self.tags(ui, g),
            },
        };
        let mut sheet = Sheet::new(self.title(ui), body).max(MAX);
        let count = match self.tab {
            Tab::Collections => self.found.as_ref().map(|f| f.len()),
            Tab::Categories => self.shelves.as_ref().map(|s| s.categories.len()),
            Tab::Tags => self.shelves.as_ref().map(|s| s.tags.len()),
        };
        if let Some(count) = count {
            sheet = sheet.count(count);
        }
        let slim = room() < 700.;
        sheet = sheet.tool(if slim {
            tool("to-marks", &icons::BOOKMARK, t("nav-marks"), |ui, _| {
                ui.go(Route::Marks)
            })
        } else {
            button("to-marks", t("nav-marks"))
                .quiet()
                .glyph(&icons::BOOKMARK)
                .on(|ui, _| ui.go(Route::Marks))
        });
        if self.tab == Tab::Collections && self.found.as_ref().is_some_and(|f| !f.is_empty()) {
            overlay::menu(
                ui,
                "collection-create",
                Align::End,
                vec![
                    Item::new("new-by-hand", t("collection-new"), |ui, tx| {
                        editor::open(ui, tx, None, None)
                    })
                    .glyph(&icons::SHELVES),
                    Item::new("new-smart", t("collection-new-smart"), editor::open_smart)
                        .glyph(&icons::SPARK),
                ],
            );
            sheet = sheet.tool(if frame().mobile {
                tool("collection-create", &icons::PLUS, t("create"), |ui, _| {
                    ui.overlays().toggle("collection-create")
                })
            } else {
                button("collection-create", t("create"))
                    .primary()
                    .glyph(&icons::PLUS)
                    .menu()
                    .on(|ui, _| ui.overlays().toggle("collection-create"))
            });
        }
        sheet
            .bar([segmented(
                "collections-tab",
                &[t("nav-collections"), t("rules-categories"), t("rules-tags")],
                TABS.iter().position(|tab| *tab == self.tab),
                104.,
                |ui, i| {
                    screen(ui, |s, _| {
                        s.tab = TABS[i];
                        s.fresh = TextEdit::new("");
                        s.naming = None;
                    });
                },
            )])
            .build()
    }
    fn event(&mut self, _: &mut Ui, event: &Event) {
        if matches!(
            event,
            Event::Collections | Event::Categories | Event::Library | Event::Manga(_)
        ) {
            self.stale = true;
        }
    }
    fn takes_back(&self) -> bool {
        self.naming.is_some()
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        if e.key == Key::Escape && self.naming.is_some() {
            self.naming = None;
            return true;
        }
        if tx.text_focused() {
            return false;
        }
        self.manage_keys(ui, e, tx)
    }
    fn tick(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        if self.stale && !self.busy {
            const REST: std::time::Duration = std::time::Duration::from_millis(700);
            match REST.checked_sub(self.last_load.elapsed()) {
                Some(wait) if !wait.is_zero() => tx.wake_after(wait),
                _ => self.load(ui),
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::moved;
    #[test]
    fn things_land_before_what_was_pointed_at() {
        assert_eq!(moved(&[1, 2, 3, 4], 4, 0), [4, 1, 2, 3]);
        assert_eq!(moved(&[1, 2, 3, 4], 1, 2), [2, 1, 3, 4]);
        assert_eq!(moved(&[1, 2, 3, 4], 2, 9), [1, 3, 4, 2]);
        assert_eq!(moved(&[1, 2, 3, 4], 3, 2), [1, 2, 3, 4]);
        // What the menu asks for: one place up, one place down.
        assert_eq!(moved(&[1, 2, 3], 2, 0), [2, 1, 3]);
        assert_eq!(moved(&[1, 2, 3], 2, 3), [1, 3, 2]);
        assert_eq!(moved(&[1, 2, 3, 4], 2, 3), [1, 3, 2, 4]);
    }
}
