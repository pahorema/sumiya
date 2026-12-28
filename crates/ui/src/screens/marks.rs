//! Pages kept while reading: bookmarks and favourites, as a wall of small pages under
//! the title each comes from.
use super::{
    Ctx,
    library::{
        act,
        plan::{Line, Plan, Selection},
        trouble,
    },
};
use crate::{
    Reading, Route, Ui,
    kit::*,
    overlay::{Dialog, Item, dialog},
    state::{At, Screen},
};
use rune::{GrowthSpec, Image, Key, KeyEvent, TextEdit};
use std::{
    collections::{HashMap, HashSet},
    ops::Range as Span,
    rc::Rc,
};
use sumiya_core::{Ctl, Error, Event, MarkKind, PageId, PageMark, Priority, text::fold};
use sumiya_i18n::{date_short, number, t, t_args};
use sumiya_library::MarkKey;

const MAX: f32 = 1900.;
/// Decoded small pages, plus those still on screen.
const PAGE_BUDGET: usize = 32 << 20;

pub struct MarksScreen {
    ctx: Ctx,
    marks: Option<Vec<PageMark>>,
    failed: Option<Error>,
    stale: bool,
    request: u64,
    kind: Option<MarkKind>,
    search: TextEdit,
    plan: Rc<Plan>,
    cols: usize,
    version: u64,
    selection: Selection<MarkKey>,
    /// Pages already here; nothing for one that cannot be shown.
    pages: HashMap<PageId, Option<Small>>,
    asked: HashMap<PageId, sumiya_core::CancellationToken>,
    near: HashSet<PageId>,
    exporting: bool,
    place: Place,
}
/// A page made small.
struct Small {
    image: Image,
    /// It has about the shape of its place, so cutting its edges loses nothing.
    fills: bool,
}
fn screen(ui: &mut Ui, f: impl FnOnce(&mut MarksScreen, &mut Ui)) {
    ui.with::<MarksScreen, _>(f);
}
fn open(ui: &mut Ui, m: &PageMark) {
    ui.go(Route::Read(Reading {
        chapter: m.chapter,
        at: At::Page(m.page),
    }));
}

impl MarksScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx) -> Self {
        let mut s = Self {
            ctx,
            marks: None,
            failed: None,
            stale: false,
            request: 0,
            kind: None,
            search: TextEdit::new(""),
            plan: Rc::default(),
            cols: 1,
            version: 0,
            selection: Selection::default(),
            pages: HashMap::new(),
            asked: HashMap::new(),
            near: HashSet::new(),
            exporting: false,
            place: Place::default(),
        };
        s.load(ui);
        s
    }
    fn load(&mut self, ui: &mut Ui) {
        self.stale = false;
        self.request += 1;
        let (app, page, request) = (ui.app.clone(), self.ctx.page, self.request);
        let work = async move { app.query(|library| library.page_marks(None, None)).await };
        ui.work(&self.ctx.scope, work, move |ui, result, _| {
            ui.with_page::<Self, _>(page, |s, _| s.arrived(request, result));
        });
    }
    fn arrived(&mut self, request: u64, result: sumiya_core::Result<Vec<PageMark>>) {
        if self.request != request {
            return;
        }
        match result {
            Ok(marks) => {
                self.failed = None;
                if !self.selection.is_empty() {
                    let known: HashSet<MarkKey> = marks.iter().map(MarkKey::from).collect();
                    self.selection.retain(|id| known.contains(&id));
                }
                self.marks = Some(marks);
                self.arrange(self.cols);
            }
            Err(e) => self.failed = Some(e),
        }
    }
    /// Pages of one title together, the title with the newest one first.
    fn arrange(&mut self, cols: usize) {
        self.cols = cols;
        self.version += 1;
        let Some(marks) = &self.marks else { return };
        self.plan = Rc::new(Plan::new(
            grouped(marks, self.kind, &self.search.text),
            true,
            &HashSet::new(),
            cols,
        ));
    }
    fn at(&self, cell: usize) -> Option<&PageMark> {
        self.marks
            .as_ref()?
            .get(*self.plan.cells.get(cell)? as usize)
    }
    fn listed(&self) -> Vec<MarkKey> {
        (0..self.plan.count())
            .filter_map(|i| self.at(i))
            .map(MarkKey::from)
            .collect()
    }
    fn chosen(&self) -> Vec<PageMark> {
        (0..self.plan.count())
            .filter_map(|i| self.at(i))
            .filter(|m| self.selection.has(MarkKey::from(*m)))
            .cloned()
            .collect()
    }

    /// Load the pages near the viewport.
    fn want(&mut self, ui: &mut Ui, lines: Span<usize>) {
        let to = (lines.end + 2).min(self.plan.lines.len());
        let near: HashSet<PageId> = self.plan.lines[lines.start.min(to)..to]
            .iter()
            .flat_map(|l| {
                if let Line::Cells(a, b) = l {
                    *a..*b
                } else {
                    0..0
                }
            })
            .filter_map(|i| self.at(i))
            .map(|m| PageId::new(m.chapter, m.page))
            .collect();
        self.asked.retain(|at, task| {
            if near.contains(at) {
                true
            } else {
                task.cancel();
                false
            }
        });
        self.near = near;
        self.trim();
        let side = (320. * frame().scale) as u32;
        for &at in &self.near {
            if self.pages.contains_key(&at) || self.asked.contains_key(&at) {
                continue;
            }
            let app = ui.app.clone();
            let page = self.ctx.page;
            let scope = self.ctx.scope.child_token();
            self.asked.insert(at, scope.clone());
            let ctl = Ctl::new(Priority::Thumbnail).cancel_with(scope.clone());
            let task = scope.clone();
            ui.work(
                &scope,
                async move { app.page_thumbnail(at, side, &ctl).await },
                move |ui, result, _| {
                    if task.is_cancelled() {
                        return;
                    }
                    let image = match result {
                        Ok(picture) => {
                            let (w, h) = picture.size();
                            let shape = w as f32 / h.max(1) as f32;
                            Some(Small {
                                image: ui.covers.image(picture),
                                fills: (0.5..0.95).contains(&shape),
                            })
                        }
                        Err(e) => {
                            tracing::debug!(
                                chapter = at.chapter.0,
                                page = at.index,
                                "no page: {e}"
                            );
                            None
                        }
                    };
                    ui.with_page::<Self, _>(page, |s, _| {
                        s.asked.remove(&at);
                        s.pages.insert(at, image);
                        s.trim();
                    });
                },
            );
        }
    }

    fn trim(&mut self) {
        let bytes: usize = self
            .pages
            .values()
            .map(|page| page.as_ref().map_or(64, |p| p.image.decoded_bytes()))
            .sum();
        if bytes > PAGE_BUDGET {
            self.pages.retain(|at, _| self.near.contains(at));
        }
    }
    fn release(&mut self) {
        for (_, task) in self.asked.drain() {
            task.cancel();
        }
        self.pages.clear();
        self.near.clear();
        self.version += 1;
    }

    fn export(&self, ui: &mut Ui, tx: &mut Tx, marks: Vec<PageMark>) {
        if marks.is_empty() || self.exporting {
            return;
        }
        let options = crate::files::options("marks-export");
        crate::system::ask_save_folder(ui, tx, options, move |ui, folder, _| {
            screen(ui, |s, _| s.exporting = true);
            let (app, to, page) = (ui.app.clone(), folder.clone(), ui.page().key);
            let desk = ui.desk();
            ui.app.exec().spawn(async move {
                let result = app.export_marks(marks, to).await;
                desk.put(move |ui, _| {
                    ui.with_page::<Self, _>(page, |s, _| s.exporting = false);
                    match result {
                        Ok(count) => {
                            let text = t_args("marks-exported", &[("count", &count.to_string())]);
                            crate::system::saved(ui, folder, |ui, folder| {
                                crate::system::written(ui, text, folder)
                            });
                        }
                        Err(e) => ui.report(&e),
                    }
                });
            });
        });
    }

    fn tile(&self, m: &PageMark, w: f32) -> El {
        let c = p();
        let h = (w * 1.5).round();
        let id = MarkKey::from(m);
        let active = self.selection.is_active();
        let on = self.selection.has(id);
        let key = format!("mark-{}", id.id);
        let mut face = el()
            .size(w, h)
            .radius(3.)
            .clip_rounded(3.)
            .fill(c.surface)
            .center();
        face = match self.pages.get(&id.page) {
            Some(Some(page)) => face.child(
                el().key("page")
                    .absolute(0., 0.)
                    .size(w, h)
                    .pixels_fit(
                        page.image.pixels(),
                        if page.fills {
                            rune::SurfaceFit::Fill
                        } else {
                            rune::SurfaceFit::Fit
                        },
                    )
                    .transition(transition(false)),
            ),
            Some(None) => face.child(
                label(t("page-not-available"), body(11.5, 480.), c.ink3)
                    .w(w - 20.)
                    .align(Align::Center)
                    .wrap(),
            ),
            None => face,
        };
        face = face.child(
            el().absolute(0., 0.)
                .size(w, h)
                .radius(3.)
                .border(
                    if on { 3. } else { 1. },
                    if on { c.accent } else { c.ink.alpha(0.12) },
                )
                .inert()
                .a11y_hidden(),
        );
        let glyph = if m.kind == MarkKind::Favourite {
            &icons::HEART_ON
        } else {
            &icons::BOOKMARK_ON
        };
        face = face.child(
            row()
                .absolute(8., 0.)
                .size(24., 26.)
                .center()
                .corners([0., 0., 2., 2.])
                .fill(c.accent)
                .child(icon(glyph, 14.).color(c.on_accent)),
        );
        let line = t_args(
            "mark-place",
            &[
                ("chapter", &m.chapter_title),
                ("page", &(m.page + 1).to_string()),
            ],
        );
        let mut tile = col()
            .key(key.clone())
            .role("button")
            .label(format!("{}, {line}", m.manga_title))
            .focusable(true)
            .cursor(Cursor::Pointer)
            .w(w)
            .gap(7.)
            .hover_group()
            .press_scale(0.985)
            .child(face)
            .child(
                col()
                    .w_full()
                    .gap(2.)
                    .child(
                        label(line.clone(), body(12., 560.), c.ink)
                            .w_full()
                            .truncate()
                            .group_color(c.accent_ink)
                            .help_when_truncated(line),
                    )
                    .child(
                        label(
                            if m.note.is_empty() {
                                date_short(m.created)
                            } else {
                                m.note.clone()
                            },
                            body(11.5, 450.),
                            c.ink3,
                        )
                        .w_full()
                        .truncate(),
                    ),
            );
        if active && frame().mobile {
            tile = tile
                .checked(on)
                .child(tick_mark(on.then_some(true)).absolute(w - 23., 7.).inert());
        } else if active || frame().hover {
            tile = tile.child(
                tick(format!("{key}-tick"), t("select"), on, move |ui, _| {
                    screen(ui, |s, _| s.selection.toggle(id))
                })
                .absolute(w - 27., 7.)
                .focusable(false)
                .fill(if on { c.accent } else { c.bg.alpha(0.82) })
                .group_opacity(if active { 1. } else { 0. }, 1.),
            );
        }
        let (here, menu) = (m.clone(), m.clone());
        let chapter = m.chapter;
        let at = m.page;
        tile.on_press(move |ui: &mut Ui, tx: &mut Tx| {
            let mods = tx.mods();
            screen(ui, |s, ui| {
                if mods.shift {
                    let order = s.listed();
                    if let Some(to) = order.iter().position(|m| *m == id) {
                        s.selection.extend(&order, to, mods.cmd);
                    }
                } else if mods.cmd || s.selection.is_active() {
                    s.selection.toggle(id);
                } else {
                    open(ui, &here);
                }
            });
        })
        .on_middle_press(move |ui: &mut Ui| {
            ui.open_tab(
                Route::Read(Reading {
                    chapter,
                    at: At::Page(at),
                }),
                false,
            )
        })
        .on_secondary_press(move |ui: &mut Ui, at, _| {
            let menu = menu.clone();
            screen(ui, |s, ui| {
                let items = s.menu(&menu);
                ui.overlays().context_menu(at.x, at.y, items);
            });
        })
    }
    fn menu(&self, m: &PageMark) -> Vec<Item> {
        let list = if self.selection.has(MarkKey::from(m)) {
            self.chosen()
        } else {
            vec![m.clone()]
        };
        let mut items = Vec::new();
        if list.len() == 1 {
            let (here, note, manga) = (m.clone(), m.clone(), m.manga);
            items.push(
                Item::new("mark-open", t("open"), move |ui, _| open(ui, &here)).glyph(&icons::OPEN),
            );
            items.push(
                Item::new("mark-title", t("mark-go-title"), move |ui, _| {
                    ui.go(Route::Manga(manga))
                })
                .glyph(&icons::LIBRARY),
            );
            items.push(
                Item::new("mark-note", t("marks-note-edit"), move |ui, tx| {
                    Note::open(ui, tx, &note)
                })
                .glyph(&icons::NOTE),
            );
            items.push(Item::rule());
        }
        let (save, gone) = (list.clone(), list);
        items.push(
            Item::new("mark-save", t("marks-save-image"), move |ui, tx| {
                let marks = save.clone();
                ui.with::<Self, _>(|s, ui| s.export(ui, tx, marks));
            })
            .glyph(&icons::EXPORT),
        );
        items.push(
            Item::new("mark-remove", t("marks-remove"), move |ui, _| {
                remove(ui, gone.clone())
            })
            .glyph(&icons::TRASH)
            .danger(),
        );
        items
    }

    fn bulk(&self) -> El {
        let c = p();
        let n = self.selection.len();
        if frame().mobile {
            return selection_bar(
                n,
                |ui| screen(ui, |s, _| s.selection.clear()),
                |ui| screen(ui, |s, _| s.selection.all(s.listed())),
                |ui, _| {
                    let items = vec![
                        Item::new("chosen-export", t("marks-export"), |ui, tx| {
                            screen(ui, |s, ui| s.export(ui, tx, s.chosen()))
                        })
                        .glyph(&icons::EXPORT),
                        Item::new("chosen-remove", t("marks-remove"), |ui, _| {
                            screen(ui, |s, ui| remove(ui, s.chosen()))
                        })
                        .glyph(&icons::TRASH)
                        .danger(),
                    ];
                    ui.overlays().context_menu(0., 0., items);
                },
            );
        }
        let slim = room() < 620.;
        let entry = |key: &'static str,
                     glyph: &'static Icon,
                     name: &'static str,
                     run: fn(&mut Self, &mut Ui, &mut Tx)| {
            let press = move |ui: &mut Ui, tx: &mut Tx| {
                ui.with::<Self, _>(|s, ui| run(s, ui, tx));
            };
            let face = if slim {
                tool(key, glyph, t(name), press)
            } else {
                button(key, t(name)).quiet().glyph(glyph).on(press)
            };
            if n == 0 {
                face.disabled(true).opacity(0.4)
            } else {
                face
            }
        };
        row()
            .key("bulk-place")
            .pin(Some(0.), None, Some(0.), Some(20.))
            .justify_center()
            .transition(rise())
            .child(
                row()
                    .key("bulk")
                    .role("toolbar")
                    .label(t_args("selected-count", &[("count", &n.to_string())]))
                    .h(48.)
                    .px(8.)
                    .gap(4.)
                    .center_y()
                    .radius(6.)
                    .fill(c.surface)
                    .border(1., c.line_strong)
                    .shadow(2., 6., c.shadow)
                    .shadow(16., 40., c.shadow)
                    .child(tool(
                        "bulk-close",
                        &icons::CLOSE,
                        t("select-none"),
                        |ui, _| screen(ui, |s, _| s.selection.clear()),
                    ))
                    .child(
                        label(
                            t_args("selected-count", &[("count", &n.to_string())]),
                            body(13., 620.),
                            c.ink,
                        )
                        .nowrap()
                        .pr(10.),
                    )
                    .child(entry(
                        "chosen-export",
                        &icons::EXPORT,
                        "marks-export",
                        |s, ui, tx| s.export(ui, tx, s.chosen()),
                    ))
                    .child(entry(
                        "chosen-remove",
                        &icons::TRASH,
                        "marks-remove",
                        |s, ui, _| remove(ui, s.chosen()),
                    )),
            )
    }

    fn wall(&self, width: f32, g: f32) -> El {
        let c = p();
        let gap = dense(22., 18., 12.);
        let (cols, w) = columns(width, 150.0_f32.min((width - gap) / 2.), gap);
        let plan = if cols == self.cols {
            self.plan.clone()
        } else {
            // The window changed width since the plan was made; `tick` keeps this one.
            let marks = self.marks.as_deref().unwrap_or_default();
            Rc::new(Plan::new(
                grouped(marks, self.kind, &self.search.text),
                true,
                &HashSet::new(),
                cols,
            ))
        };
        let line = (w * 1.5).round() + 7. + (36. * frame().text).round() + dense(24., 18., 12.);
        let head = (52. * frame().text).round();
        let (build, heights) = (plan.clone(), plan.clone());
        let pins = Pins::new(true);
        let list = pins
            .group(col())
            .key("marks")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                plan.lines.len(),
                line,
                move |_: &Ui, i| Cow::Owned(format!("marks-{cols}-{i}")),
                move |ui: &Ui, i| {
                    let Some(s) = ui.screen::<Self>() else {
                        return el();
                    };
                    let marks = s.marks.as_deref().unwrap_or_default();
                    match build.lines.get(i) {
                        Some(Line::Head(n)) => {
                            let section = &build.sections[*n];
                            let manga = build
                                .cells
                                .get(section.from)
                                .and_then(|i| marks.get(*i as usize))
                                .map(|m| m.manga);
                            let heading = row()
                                .key(format!("marks-title-{n}"))
                                .role("link")
                                .label(section.title.clone())
                                .focusable(true)
                                .w_full()
                                .h(head)
                                .gap(10.)
                                .center_y()
                                .fill(c.bg)
                                .hover_group()
                                .cursor(Cursor::Pointer)
                                .child(
                                    label(section.title.clone(), display(18., 620.), c.ink)
                                        .truncate()
                                        .shrink()
                                        .group_color(c.accent_ink),
                                )
                                .child(label(
                                    number(section.count as f64),
                                    figures(14., 500.),
                                    c.ink3,
                                ))
                                .on_press(move |ui: &mut Ui| {
                                    if let Some(manga) = manga {
                                        ui.go(Route::Manga(manga));
                                    }
                                });
                            pins.pin(heading, 0.)
                        }
                        Some(Line::Cells(from, to)) => pins.row(
                            row().w_full().h(line).gap(gap).items_start().children(
                                (*from..*to)
                                    .filter_map(|cell| marks.get(build.cells[cell] as usize))
                                    .map(|m| s.tile(m, w)),
                            ),
                        ),
                        None => el(),
                    }
                },
            )
            .virtual_rows_version((self.version, cols))
            .virtual_row_heights(move |_: &Ui, i| {
                if matches!(heights.lines.get(i), Some(Line::Head(_))) {
                    head
                } else {
                    line
                }
            })
            .virtual_row_heights_version((self.version, cols, line.to_bits()))
            .virtual_sticky_headers(plan.heads())
            .on_visible_rows(move |ui: &mut Ui, r: Span<usize>| {
                screen(ui, |s, ui| {
                    if s.cols != cols {
                        s.arrange(cols);
                    }
                    s.want(ui, r);
                });
                false
            });
        page_scroll(
            "marks-scroll",
            &self.place,
            col()
                .w_full()
                .px(g)
                .pb(if self.selection.is_active() { 96. } else { 40. })
                .child(list),
            head,
        )
    }
}

fn grouped(
    marks: &[PageMark],
    kind: Option<MarkKind>,
    typed: &str,
) -> Vec<(String, String, Vec<u32>)> {
    let needle = fold(typed.trim());
    let words: Vec<&str> = needle.split_whitespace().collect();
    let mut groups: Vec<(String, String, Vec<u32>)> = Vec::new();
    for (i, m) in marks.iter().enumerate() {
        if kind.is_some_and(|k| k != m.kind) {
            continue;
        }
        if !words.is_empty() {
            let text = fold(&format!("{} {} {}", m.manga_title, m.chapter_title, m.note));
            if !words.iter().all(|w| text.contains(w)) {
                continue;
            }
        }
        let key = m.manga.to_string();
        match groups.iter_mut().find(|g| g.0 == key) {
            Some(group) => group.2.push(i as u32),
            None => groups.push((key, m.manga_title.clone(), vec![i as u32])),
        }
    }
    groups
}
fn remove(ui: &mut Ui, marks: Vec<PageMark>) {
    let text = t_args(
        "notice-marks-removed",
        &[("count", &marks.len().to_string())],
    );
    let app = ui.app.clone();
    ui.act(
        async move { app.remove_marks(marks).await },
        move |ui, undo, _| act::done(ui, text, undo),
    );
}

/// Words about a page.
struct Note {
    id: MarkKey,
    changed: bool,
    edit: TextEdit,
}
impl Note {
    fn open(ui: &mut Ui, tx: &mut Tx, m: &PageMark) {
        ui.overlays().show(Self {
            id: MarkKey::from(m),
            changed: false,
            edit: TextEdit::new(&m.note),
        });
        tx.focus_when_shown_and_reveal("mark-note", true);
    }
}
impl Dialog for Note {
    fn dismiss(&mut self, ui: &mut Ui) -> bool {
        ui.discard_changes(self.changed)
    }
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let content = area(
            Field {
                key: "mark-note",
                glyph: None,
                hint: t("marks-note-hint"),
                edit: &self.edit,
            },
            110.,
            |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(|d| &mut d.edit),
            |ui, _| {
                if let Some(note) = ui.overlays().dialog_mut::<Self>() {
                    note.changed = true;
                }
            },
        );
        let save = button("confirm", t("save")).primary().on(|ui, _| {
            let Some((id, text)) = ui
                .overlays()
                .dialog_mut::<Self>()
                .map(|d| (d.id, d.edit.text.clone()))
            else {
                return;
            };
            ui.overlays().close_dialog();
            let app = ui.app.clone();
            ui.act(
                async move {
                    app.query(move |library| library.set_mark_note(id, &text))
                        .await
                },
                |_, (), _| {},
            );
        });
        if frame().mobile {
            return crate::overlay::form("mark-note-dialog", t("marks-note"), content, Some(save));
        }
        dialog(
            "mark-note-dialog",
            t("marks-note"),
            440.,
            content,
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                save,
            ],
        )
    }
}

impl Screen for MarksScreen {
    fn title(&self, _: &Ui) -> String {
        t("nav-marks").into_owned()
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let g = gutter(MAX);
        let width = (room() - 2. * g).floor();
        let none = self.marks.as_ref().is_some_and(Vec::is_empty);
        let body = if let Some(e) = &self.failed {
            trouble(e, g, |ui, _| {
                screen(ui, |s, ui| {
                    s.failed = None;
                    s.load(ui);
                });
            })
        } else if self.marks.is_none() {
            col().w_full().px(g).child(skeleton())
        } else if none {
            el().w_full().h_full().grow(1.).px(g).pb(32.).child(empty(
                t("empty-marks"),
                t("empty-marks-hint"),
                vec![
                    button("to-library", t("nav-library"))
                        .glyph(&icons::LIBRARY)
                        .on(|ui, _| ui.start(Route::Library)),
                ],
                false,
            ))
        } else if self.plan.is_empty() {
            el().w_full().h_full().grow(1.).px(g).pb(32.).child(empty(
                t("empty-marks-filter"),
                "",
                vec![button("marks-clear", t("filter-clear")).on(|ui, _| {
                    screen(ui, |s, _| {
                        s.kind = None;
                        s.search = TextEdit::new("");
                        s.arrange(s.cols);
                    });
                })],
                false,
            ))
        } else {
            self.wall(width, g)
        };
        let mut main = el()
            .w_full()
            .grow(1.)
            .shrink()
            .min_h(0.)
            .child(col().w_full().h_full().child(body));
        if self.selection.is_active() {
            main = main.child(self.bulk());
        }
        let mut sheet = Sheet::new(self.title(ui), main)
            .max(MAX)
            .busy(self.exporting);
        if self.marks.is_some() && !none {
            sheet = sheet.count(self.plan.count());
        }
        if !none && self.marks.is_some() {
            sheet = sheet
                .tool(tool_state(
                    "marks-select",
                    &icons::SELECT,
                    t("select"),
                    self.selection.mode,
                    |ui, _| {
                        screen(ui, |s, _| {
                            if s.selection.is_active() {
                                s.selection.clear();
                            } else {
                                s.selection.mode = true;
                            }
                        });
                    },
                ))
                .bar([
                    field(
                        Field {
                            key: "marks-search",
                            glyph: Some(&icons::SEARCH),
                            hint: t("marks-search"),
                            edit: &self.search,
                        }
                        .search(),
                        |ui: &mut Ui| ui.edit::<Self>(|s| &mut s.search),
                        |ui, _| {
                            screen(ui, |s, _| {
                                s.place.forget();
                                s.arrange(s.cols);
                            });
                        },
                        |_, _| {},
                    )
                    .max_w(touch(320., 4000.)),
                    segmented(
                        "marks-kind",
                        &[t("filter-all"), t("marks-bookmarks"), t("marks-favourites")],
                        Some(match self.kind {
                            None => 0,
                            Some(MarkKind::Bookmark) => 1,
                            Some(MarkKind::Favourite) => 2,
                        }),
                        if width < 520. { 100. } else { 126. },
                        |ui, i| {
                            screen(ui, |s, _| {
                                s.kind =
                                    [None, Some(MarkKind::Bookmark), Some(MarkKind::Favourite)][i];
                                s.arrange(s.cols);
                            });
                        },
                    ),
                ]);
        }
        sheet.build()
    }
    fn event(&mut self, _: &mut Ui, event: &Event) {
        if matches!(event, Event::Chapters(..) | Event::Library) {
            self.stale = true;
        }
    }
    fn takes_back(&self) -> bool {
        self.selection.is_active()
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        if matches!(e.key, Key::Command('f')) && !e.mods.shift {
            tx.focus("marks-search", true);
            return true;
        }
        if tx.text_focused() {
            if e.key == Key::Escape {
                tx.blur();
                return true;
            }
            return false;
        }
        let order = self.listed();
        let here = tx
            .focused()
            .and_then(|k| {
                k.rsplit('/')
                    .next()?
                    .strip_prefix("mark-")?
                    .parse::<i64>()
                    .ok()
            })
            .and_then(|id| order.iter().position(|m| m.id.0 == id));
        use super::library::plan::Step;
        let step = match (&e.key, here) {
            (Key::Escape, _) if self.selection.is_active() => {
                self.selection.clear();
                return true;
            }
            (Key::Command('a'), _) => {
                self.selection.all(order);
                return true;
            }
            (Key::Delete, _) => {
                let marks = if self.selection.is_empty() {
                    here.and_then(|i| self.at(i)).cloned().into_iter().collect()
                } else {
                    self.chosen()
                };
                if !marks.is_empty() {
                    self.selection.clear();
                    remove(ui, marks);
                }
                return true;
            }
            (Key::Text(s), Some(i)) if s == " " => {
                self.selection.toggle(order[i]);
                return true;
            }
            (Key::Left, Some(_)) => Step::Left,
            (Key::Right, Some(_)) => Step::Right,
            (Key::Up, Some(_)) => Step::Up,
            (Key::Down, _) => Step::Down,
            (Key::Home, Some(_)) => Step::Start,
            (Key::End, Some(_)) => Step::End,
            _ => return false,
        };
        if order.is_empty() || (here.is_none() && tx.focused().is_some()) {
            return false;
        }
        let to = here.map_or(0, |i| self.plan.step(i, step));
        if e.mods.shift {
            self.selection.extend(&order, to, false);
        }
        if let Some(line) = self.plan.line_of(to) {
            tx.scroll_into_view(format!("marks-{}-{line}", self.cols));
        }
        tx.focus_when_shown(format!("mark-{}", order[to].id), true);
        true
    }
    fn tick(&mut self, ui: &mut Ui, _: &mut Tx) -> bool {
        if self.stale {
            self.load(ui);
        }
        false
    }
    fn hidden(&mut self, _: &mut Ui) {
        self.release();
    }
    #[cfg(target_os = "android")]
    fn spare_memory(&mut self) {
        self.release();
    }
    fn shown(&mut self, _: &mut Ui) {
        self.stale = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::{MangaId, MarkId};
    fn mark(manga: i64, kind: MarkKind, note: &str) -> PageMark {
        PageMark {
            id: MarkId(0),
            chapter: sumiya_core::ChapterId(1),
            manga: MangaId(manga),
            manga_title: format!("Title {manga}"),
            chapter_title: "Ch. 1".into(),
            page: 0,
            kind,
            note: note.into(),
            created: sumiya_core::Timestamp(0),
        }
    }
    #[test]
    fn a_late_list_does_not_bring_back_a_deleted_mark() {
        crate::test_window(Route::Marks, |window| {
            window
                .state
                .with::<MarksScreen, _>(|s, ui| {
                    let old = s.request;
                    s.load(ui);
                    s.arrived(s.request, Ok(Vec::new()));
                    s.arrived(old, Ok(vec![mark(1, MarkKind::Bookmark, "old")]));
                    assert!(s.marks.as_ref().unwrap().is_empty());
                })
                .unwrap();
        });
    }
    #[test]
    fn pages_stay_with_their_title() {
        let marks = [
            mark(1, MarkKind::Bookmark, "Perché no"),
            mark(2, MarkKind::Favourite, ""),
            mark(1, MarkKind::Favourite, ""),
        ];
        let places = |kind, text| {
            grouped(&marks, kind, text)
                .into_iter()
                .map(|g| (g.1, g.2))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            places(None, ""),
            [("Title 1".into(), vec![0, 2]), ("Title 2".into(), vec![1])]
        );
        assert_eq!(
            places(Some(MarkKind::Favourite), ""),
            [("Title 2".into(), vec![1]), ("Title 1".into(), vec![2])]
        );
        assert_eq!(places(None, "perche"), [("Title 1".into(), vec![0])]);
        assert_eq!(places(None, "title 2 ch"), [("Title 2".into(), vec![1])]);
    }
}
