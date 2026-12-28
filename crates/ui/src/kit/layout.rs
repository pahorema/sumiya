use super::*;
use crate::Ui;
use rune::{GrowthSpec, Live, ScrollPos, ScrollSpec};
use rune_kit_core::{
    ScrollBar, ScrollBarStyle,
    headless::app_bar::{AppBarConfig, AppBarEvent, AppBarState},
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    ops::Range as Span,
    rc::Rc,
};

/// The heading and anything pinned below it share one translation. Layout always
/// leaves the list room to scroll all the way up behind them.
#[derive(Default)]
pub(crate) struct Heading(OnceCell<Rc<Bar>>);

struct Bar {
    state: Cell<AppBarState>,
    offset: Live<[f32; 2]>,
    counter: OnceCell<Live<[f32; 2]>>,
}

thread_local! {
    static HEADING: RefCell<Option<Rc<Bar>>> = const { RefCell::new(None) };
}

fn heading_height() -> f32 {
    56_f32.max((48. * frame().text).round())
}

impl Heading {
    pub(crate) fn bind(&self) {
        let bar = self.0.get_or_init(|| {
            Rc::new(Bar {
                state: Cell::default(),
                offset: Live::new([0.; 2]),
                counter: OnceCell::new(),
            })
        });
        HEADING.set(Some(bar.clone()));
    }

    pub(crate) fn reset(&self) {
        if let Some(bar) = self.0.get() {
            bar.present(AppBarState::default(), false);
        }
    }
}

fn translate(offset: &Live<[f32; 2]>, y: f32, settle: bool) {
    if offset.get()[1] != y {
        if settle {
            offset.set([0., y]);
        } else {
            offset.snap([0., y]);
        }
    }
}

impl Bar {
    fn present(&self, state: AppBarState, settle: bool) {
        self.state.set(state);
        translate(&self.offset, state.offset_y(), settle);
        if let Some(counter) = self.counter.get() {
            translate(counter, -state.offset_y(), settle);
        }
    }

    fn scroll(&self, pos: ScrollPos, height: f32, keyboard: bool, settle: bool) {
        let mut state = self.state.get();
        if state.config().collapsible_height != height {
            state = AppBarState::new(AppBarConfig::default().collapsible_height(height));
        }
        let y = pos.offset[1];
        state.step(AppBarEvent::SetKeepShown(
            keyboard || y <= 0. || pos.max[1] < height,
        ));
        if settle {
            state.step(AppBarEvent::Settle);
        } else {
            state.step(AppBarEvent::from_scroll_pos(pos));
        }
        self.present(state, settle);
    }
}

fn moving(row: El, offset: &Live<[f32; 2]>) -> El {
    if frame().motion {
        row.live_offset(offset.smooth(rune::tok::motion::SNAP))
    } else {
        row.live_offset(offset)
    }
}

/// A fixed row between the heading and a page's scrolling content.
pub(crate) fn under_heading(row: El) -> El {
    let f = frame();
    if !f.mobile {
        return row;
    }
    let row = row.paint_order(1).fill(p().bg);
    HEADING.with_borrow(|bar| match bar {
        Some(bar) if !f.keyboard => moving(row, &bar.offset),
        _ => row,
    })
}

pub(crate) fn headed(head: El, toolbar: Option<El>, body: El, nested: bool) -> El {
    let page = col().w_full().h_full();
    if !frame().mobile || nested {
        return page.child(head).children(toolbar).child(body);
    }
    let head = head
        .h(heading_height())
        .on_focus_within_change(|ui: &mut Ui, focused, tx| {
            if let Some(bar) = ui.window().heading.0.get() {
                let mut state = bar.state.get();
                state.step(AppBarEvent::FocusWithin(focused));
                bar.present(state, false);
            }
            tx.live_only();
        });
    let top = under_heading(col().w_full().child(head).children(toolbar));
    page.clip_rounded(0.).child(top).child(body)
}

/// Rune pins against the parent's drawn position, before the row's own
/// translation. Offset the group and its rows oppositely: ordinary rows stay
/// put, and only the sticky edge follows the heading, including section handoff.
#[derive(Clone)]
pub(crate) struct Pins {
    bar: Option<Rc<Bar>>,
    inset: f32,
}

impl Pins {
    pub fn new(enabled: bool) -> Self {
        let f = frame();
        let mobile = enabled && f.mobile;
        Self {
            bar: if mobile && !f.keyboard {
                HEADING.with_borrow(Clone::clone)
            } else {
                None
            },
            inset: if mobile { heading_height() } else { 0. },
        }
    }

    pub fn group(&self, group: El) -> El {
        let Some(bar) = &self.bar else { return group };
        let counter = bar
            .counter
            .get_or_init(|| Live::new([0., -bar.offset.get()[1]]));
        moving(group, counter)
    }

    pub fn row(&self, row: El) -> El {
        match &self.bar {
            Some(bar) => moving(row, &bar.offset),
            None => row,
        }
    }

    pub fn pin(&self, row: El, below: f32) -> El {
        self.row(row.sticky_top(self.inset + below))
    }
}

/// Give a scroll viewport Sumiya's thumb: a thin run of ink at the edge that appears
/// with the pointer and thickens under it.
#[track_caller]
pub fn scrolling(viewport: El) -> El {
    let c = p();
    viewport
        .scroll_keep_under_reduced_motion(frame().mobile)
        .scroll_bar_styled(
            ScrollBarStyle::native(c.ink3.alpha(0.5), c.ink2.alpha(0.9))
                .inside()
                .width(4.)
                .hover_width(6.),
        )
}
/// The scrolling part of a page. `key` names it for `Tx::scroll_to` and keeps its
/// position when the page is rebuilt.
#[track_caller]
pub fn scroller(key: impl Into<String>, content: El) -> El {
    scrolling(
        col()
            .key(key.into())
            .w_full()
            .grow(1.)
            .shrink()
            .min_h(0.)
            .instant_entrances()
            .scroll(ScrollSpec::default())
            .child(content),
    )
    .grow(1.)
    .shrink()
    .min_h(0.)
}

/// On a computer the arrows beside a row of covers depend on its two ends.
#[derive(Clone, Copy, Default)]
pub(crate) struct Slide {
    pub at: f32,
    pub max: f32,
    pub view: f32,
}

impl Slide {
    pub fn ends(self) -> (bool, bool) {
        (self.at > 1., self.at < self.max - 1.)
    }
}

pub(crate) fn cover_rail(
    key: String,
    tiles: Vec<El>,
    g: f32,
    remember: impl Fn(&mut Ui, &str, Slide) -> Option<Slide> + 'static,
) -> El {
    let rail = row()
        .w_full()
        .scroll_x()
        .scroll_mouse_drag(true)
        .scroll_margin(g)
        .child(
            row()
                .px(g)
                .pb(4.)
                .pt(2.)
                .gap(dense(22., 18., 14.))
                .items_start()
                .focus_group()
                .children(tiles),
        );
    if frame().mobile {
        return rail.key(key).scroll_keep_under_reduced_motion(true);
    }
    rail.key(key.clone())
        .on_scroll_offset_state(move |ui: &mut Ui, at, tx| {
            let now = Slide {
                at: at.offset[0],
                max: at.max[0],
                view: at.viewport[0],
            };
            let before = remember(ui, &key, now).unwrap_or_default();
            if before.ends() == now.ends() && (before.max > 1.) == (now.max > 1.) {
                tx.live_only();
            }
        })
}

/// How far down a page was, kept while other pages cover it.
#[derive(Clone, Default)]
pub struct Place(Rc<[std::cell::Cell<f32>; 2]>);
impl Place {
    pub fn offset(&self) -> f32 {
        self.0[0].get()
    }
    /// Start from the top the next time the page appears.
    pub fn forget(&self) {
        self.0[1].set(0.);
    }
}
/// A [`scroller`] that is found where it was left when its page comes back.
#[track_caller]
pub fn scroller_at(key: impl Into<String>, place: &Place, content: El) -> El {
    page_scroll(key, place, content, 0.)
}

#[track_caller]
pub(crate) fn page_scroll(key: impl Into<String>, place: &Place, content: El, pinned: f32) -> El {
    let key = key.into();
    let (seen, back, left) = (place.clone(), place.clone(), place.clone());
    let name = key.clone();
    let mut list = col().key(key);
    let f = frame();
    let height = if f.mobile { heading_height() } else { 0. };
    if f.mobile && pinned > 0. {
        // On short screens Rune scales two margins down to fit. Reserve the top
        // first so a focused row clears the entire stack even in landscape.
        list = list.scroll_margin_sides([height + pinned, 0., 0., 0.]);
    } else {
        list = list.scroll_margin(96_f32.max(height));
    }
    if f.mobile
        && let Some(bar) = HEADING.with_borrow(Clone::clone)
    {
        let keyboard = f.keyboard;
        let end = bar.clone();
        // The stateless observer runs before paint, not one frame after the finger.
        list = list
            .on_scroll_offset(move |pos| bar.scroll(pos, height, keyboard, false))
            .on_scroll_end(move |pos| end.scroll(pos, height, keyboard, true));
    }
    let viewport = scrolling(
        list.w_full()
            .grow(1.)
            .shrink()
            .min_h(0.)
            .instant_entrances()
            .scroll(ScrollSpec::default())
            .chain_scroll_offset(move |at| seen.0[0].set(at.offset[1].clamp(0., at.max[1])))
            .on_mount(move |_: &mut Ui, tx: &mut Tx| {
                let at = back.0[1].get();
                if at > 0. {
                    tx.scroll_to_instant(name.clone(), 0., at);
                }
            })
            .on_unmount(move |ui: &mut Ui, _: &mut Tx| {
                left.0[1].set(left.offset());
                if f.mobile {
                    ui.window_mut().heading.reset();
                }
            })
            .child(if f.mobile {
                content.mt(height)
            } else {
                content
            }),
    )
    .grow(1.)
    .shrink()
    .min_h(0.);
    if f.mobile {
        // The inset scrolls away with the first row. Neither the viewport nor
        // its key path changes as the heading moves, even during a fling.
        viewport.mt(-height)
    } else {
        viewport
    }
}

/// What a page hands to the frame around it.
pub struct Sheet {
    pub title: String,
    pub count: Option<usize>,
    /// Controls beside the title.
    pub tools: Vec<El>,
    /// The row of filters under it.
    pub bar: Vec<El>,
    pub body: El,
    /// The widest the content grows before it is centred.
    pub max: f32,
    /// Something is loading.
    pub busy: bool,
    back: Option<fn(&mut Ui, &mut Tx)>,
}
impl Sheet {
    pub fn new(title: impl Into<String>, body: El) -> Self {
        Self {
            title: title.into(),
            count: None,
            tools: Vec::new(),
            bar: Vec::new(),
            body,
            max: 1280.,
            busy: false,
            back: None,
        }
    }
    pub fn count(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }
    pub fn tool(mut self, tool: El) -> Self {
        self.tools.push(tool);
        self
    }
    pub fn tools(mut self, tools: impl IntoIterator<Item = El>) -> Self {
        self.tools.extend(tools);
        self
    }
    pub fn bar(mut self, controls: impl IntoIterator<Item = El>) -> Self {
        self.bar.extend(controls);
        self
    }
    pub fn max(mut self, max: f32) -> Self {
        self.max = max;
        self
    }
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
    /// A detail view or form within this page, with the same heading and its own way back.
    pub fn back(mut self, back: fn(&mut Ui, &mut Tx)) -> Self {
        self.back = Some(back);
        self
    }
    pub fn build(self) -> El {
        let c = p();
        let g = gutter(self.max);
        let f = frame();
        let nested = self.back.is_some();
        let back = self
            .back
            .or_else(|| f.back.then_some(|ui: &mut Ui, _: &mut Tx| ui.step(false)));
        // A form has a pinned heading and can give a long title a second line.
        let wrap = f.mobile && nested && f.h - f.nav >= 220.;
        let size = if wrap && !self.tools.is_empty() {
            19.
        } else {
            touch(27., 23.)
        };
        let title = label(self.title.clone(), display(size, 620.), c.ink)
            .role("heading")
            .level(1)
            .shrink()
            .min_w(0.);
        let mut head = row()
            .key("header")
            .w_full()
            .min_h(touch(dense(64., 56., 48.), 56.))
            .pl(if back.is_some() { 4. } else { g })
            .pr(touch(g, 6.))
            .gaps(8., touch(10., 4.))
            .center_y()
            .children(
                back.map(|press| tool("go-back", &icons::BACK, sumiya_i18n::t("back"), press)),
            )
            .child(
                if wrap {
                    title.max_lines(2).wrap_anywhere()
                } else {
                    title.truncate()
                }
                .help_when_truncated(self.title),
            );
        if let Some(count) = self.count {
            head = head.child(
                label(
                    sumiya_i18n::number(count as f64),
                    figures(touch(16., 14.), 500.),
                    c.ink3,
                )
                .ml(touch(0., 4.))
                .mt(touch(7., 4.)),
            );
        }
        head = head.child(el().grow(1.).min_w(8.));
        let toolbar = (!self.bar.is_empty()).then(|| {
            row()
                .key("toolbar")
                .w_full()
                .px(g)
                .pb(touch(dense(16., 12., 8.), 10.))
                .gaps(8., 8.)
                .center_y()
                .flex_wrap()
                .children(self.bar)
        });
        let mut page = headed(head.children(self.tools), toolbar, self.body, nested);
        if self.busy {
            page = page.child(working(room(), 0.));
        }
        page
    }
}

/// A heading inside a page, with something to do at its end.
pub fn section(title: impl Into<Cow<'static, str>>, tail: Option<El>) -> El {
    let c = p();
    let title = label(title, display(19., 620.), c.ink)
        .role("heading")
        .level(2)
        .shrink();
    let head = row().w_full().gap(10.).center_y().child(if frame().mobile {
        title.wrap()
    } else {
        title.truncate()
    });
    if !frame().phone() {
        return head.child(el().grow(1.)).children(tail);
    }
    // What does not fit beside the title goes under it.
    let width = room() - 2. * gutter(room());
    head.gaps(8., 10.)
        .flex_wrap()
        .child(el().grow(1.))
        .children(tail.map(|tail| tail.max_w(width)))
}
/// A small heading over a group of controls.
pub fn group(title: impl Into<Cow<'static, str>>) -> El {
    let c = p();
    col()
        .w_full()
        .pt(dense(22., 18., 12.))
        .gap(8.)
        .child(
            label(title, display(16., 620.), c.ink)
                .role("heading")
                .level(3),
        )
        .child(rule())
}
/// A hairline between rows.
pub fn rule() -> El {
    el().w_full().h(1.).fill(p().line).a11y_hidden()
}

/// A named setting: what it is on the left, the control on the right. On narrow pages
/// the control goes under the words.
pub fn option(
    title: impl Into<Cow<'static, str>>,
    note: impl Into<Cow<'static, str>>,
    control: El,
) -> El {
    let c = p();
    let note = note.into();
    let mut words = col()
        .grow(1.)
        .shrink()
        .min_w(180.)
        .gap(3.)
        .child(label(title, body(13.5, 560.), c.ink).w_full().wrap());
    if !note.is_empty() {
        // A path has no spaces to break it at.
        let path = note.contains('\\')
            || note
                .split_whitespace()
                .any(|word| word.starts_with('/') && word.len() > 1);
        let note = label(
            note,
            body(12., 450.).lh((17. * frame().text).round()),
            c.ink3,
        )
        .w_full();
        words = words.child(if path {
            note.wrap_anywhere()
        } else {
            note.wrap()
        });
    }
    row()
        .w_full()
        .min_h(dense(56., 48., 40.))
        .py(dense(8., 6., 4.))
        .gaps(8., 20.)
        .center_y()
        .flex_wrap()
        .justify_between()
        .child(words)
        .child(control)
}

/// One line of a list. Lines share the height the density asks for.
pub fn line(key: impl Into<String>) -> El {
    let c = p();
    row()
        .key(key.into())
        .w_full()
        .min_h(line_height())
        .pl(10.)
        .pr(6.)
        .gap(12.)
        .center_y()
        .border_sides([0., 0., 1., 0.], c.line)
        .hover(c.hover)
        .hover_group()
}
pub fn line_height() -> f32 {
    (dense(64., 56., 44.) * frame().text).round()
}
/// Title and detail of a line, one over the other.
pub fn words(title: impl Into<String>, detail: impl Into<Cow<'static, str>>) -> El {
    let c = p();
    let (title, detail) = (title.into(), detail.into());
    let mut words = col().grow(1.).shrink().gap(3.).child(
        label(title.clone(), body(14., 600.), c.ink)
            .truncate()
            .help_when_truncated(title),
    );
    if !detail.is_empty() {
        words = words.child(label(detail, body(12., 450.), c.ink3).truncate());
    }
    words
}
/// Controls that wait at the end of a line until the pointer or the keyboard reaches it.
pub fn reveal(line_key: impl Into<String>, actions: impl IntoIterator<Item = El>) -> El {
    let rest = if frame().hover { 0. } else { 1. };
    row()
        .gap(2.)
        .center_y()
        .group_opacity(rest, 1.)
        .group_focus_within(line_key.into())
        .children(actions)
}
pub fn chevron() -> El {
    icon(&icons::NEXT, 14.).color(p().ink3).mr(6.).a11y_hidden()
}

/// A list of any length: only the rows near the viewport exist. `version` changes when
/// the order or the number of rows does.
pub fn rows(
    count: usize,
    estimate: f32,
    version: impl std::hash::Hash,
    key: impl Fn(&Ui, usize) -> String + 'static,
    build: impl Fn(&Ui, usize) -> El + 'static,
) -> El {
    col()
        .key("rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows_version(version)
        .virtual_rows(
            count,
            estimate,
            move |ui: &Ui, i| Cow::Owned(key(ui, i)),
            move |ui: &Ui, i| build(ui, i),
        )
}
/// A wall of equal cells filling the width: how many columns fit, how wide each is.
pub fn columns(width: f32, wanted: f32, gap: f32) -> (usize, f32) {
    let cols = ((width + gap) / (wanted + gap)).floor().max(2.);
    (cols as usize, ((width - gap * (cols - 1.)) / cols).floor())
}
/// Cells in rows, virtualised by row. `seen` hears which cells are near the viewport.
pub fn wall(
    count: usize,
    (cols, cell): (usize, f32),
    height: f32,
    gap: f32,
    version: impl std::hash::Hash,
    build: impl Fn(&Ui, usize, f32) -> El + 'static,
    seen: impl Fn(&mut Ui, Span<usize>) -> bool + 'static,
) -> El {
    let build = Rc::new(build);
    col()
        .key("wall")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            count.div_ceil(cols),
            height + gap,
            move |_: &Ui, i| Cow::Owned(format!("{cols}-{i}")),
            move |ui: &Ui, i| {
                row()
                    .w_full()
                    .gap(gap)
                    .pb(gap)
                    .items_start()
                    .children((i * cols..((i + 1) * cols).min(count)).map(|n| build(ui, n, cell)))
            },
        )
        .virtual_rows_version((cols, count, version))
        .on_visible_rows(move |ui: &mut Ui, r: Span<usize>| {
            seen(ui, r.start * cols..(r.end * cols).min(count))
        })
}

/// An empty screen says what belongs here and how to put it there. Where files can be
/// dropped, a dashed outline marks the place.
pub fn empty(
    title: impl Into<Cow<'static, str>>,
    hint: impl Into<Cow<'static, str>>,
    actions: Vec<El>,
    drop_zone: bool,
) -> El {
    let c = p();
    let hint = hint.into();
    if frame().mobile {
        let words = col()
            .key("empty")
            .w_full()
            .max_w(420.)
            .center()
            .gap(10.)
            .child(icon(&icons::LIBRARY, 38.).color(c.accent_ink).mb(8.))
            .child(
                label(title, display(23., 620.), c.ink)
                    .w_full()
                    .wrap()
                    .align(Align::Center),
            )
            .children((!hint.is_empty()).then(|| {
                label(hint, body(14., 450.).lh(21. * frame().text), c.ink2)
                    .w_full()
                    .wrap()
                    .align(Align::Center)
            }))
            .children((!actions.is_empty()).then(|| {
                col()
                    .w_full()
                    .max_w(280.)
                    .pt(12.)
                    .gap(8.)
                    .children(actions.into_iter().map(|action| action.w_full()))
            }));
        // Centring with spacers keeps the first line reachable when the text
        // and actions are taller than the space above the keyboard.
        return col()
            .key("empty-scroll")
            .w_full()
            .grow(1.)
            .shrink()
            .min_h(0.)
            .items_center()
            .scroll(ScrollSpec::default())
            .scroll_keep_under_reduced_motion(true)
            .child(el().grow(1.))
            .child(words)
            .child(el().grow(1.));
    }
    let mut block = col()
        .key("empty")
        .w_full()
        .max_w(520.)
        .gap(10.)
        .child(label(title, display(30., 620.), c.ink).w_full().wrap());
    if !hint.is_empty() {
        block = block.child(
            label(
                hint,
                body(14., 450.).lh((21. * frame().text).round()),
                c.ink2,
            )
            .w_full()
            .wrap(),
        );
    }
    if !actions.is_empty() {
        block = block
            .child(el().h(6.))
            .child(row().gaps(8., 8.).flex_wrap().children(actions));
    }
    if drop_zone {
        return col()
            .key("drop-zone")
            .grow(1.)
            .w_full()
            .padding(if room() < 760. { 20. } else { 36. })
            .justify_end()
            .radius(6.)
            .border(1., c.line_strong)
            .border_dash(7., 6.)
            .child(block);
    }
    col().grow(1.).w_full().justify_center().child(block)
}
/// Something to know about the page, with what can be done about it.
pub fn note(
    key: impl Into<String>,
    glyph: &'static Icon,
    text: impl Into<Cow<'static, str>>,
    action: Option<El>,
) -> El {
    let c = p();
    row()
        .key(key.into())
        .role("note")
        .w_full()
        .min_h((44. * frame().text).round())
        .px(12.)
        .py(6.)
        .gaps(8., 11.)
        .center_y()
        .flex_wrap()
        .radius(4.)
        .fill(c.surface)
        .border(1., c.line)
        .child(icon(glyph, 17.).color(c.accent_ink))
        .child(
            label(
                text,
                body(13., 500.).lh((19. * frame().text).round()),
                c.ink,
            )
            .grow(1.)
            .shrink()
            .min_w(140.)
            .wrap(),
        )
        .children(action)
}
/// Rows that stand in for a list while its first answer is on the way.
pub fn skeleton() -> El {
    let c = p();
    col()
        .key("skeleton")
        .w_full()
        .a11y_hidden()
        .transition(transition(false))
        .enter_delay(0.2)
        .children(
            [0.34, 0.22, 0.41, 0.27, 0.36, 0.19]
                .into_iter()
                .enumerate()
                .map(|(i, width)| {
                    col()
                        .key(format!("ghost-{i}"))
                        .w_full()
                        .h(line_height())
                        .gap(8.)
                        .justify_center()
                        .border_sides([0., 0., 1., 0.], c.line)
                        .child(el().h(10.).w_frac(width).radius(2.).fill(c.surface))
                        .child(el().h(8.).w_frac(width * 0.6).radius(2.).fill(c.surface))
                }),
        )
}

/// The body of anything that floats: menus, panels, small windows.
pub fn popover(key: impl Into<String>) -> El {
    let c = p();
    col()
        .key(key.into())
        .padding(4.)
        .radius(5.)
        .fill(c.surface)
        .border(1., c.line_strong)
        .shadow(2., 6., c.shadow)
        .shadow(16., 40., c.shadow)
        .transition(transition(true))
        .modal(true, |ui: &mut Ui| ui.overlays().close())
}

/// A title's face. Without artwork it becomes a bound blank stamped with its initial.
pub fn cover(art: Option<&rune::Pixels>, title: &str, width: f32, height: f32) -> El {
    let c = p();
    let edge = el()
        .absolute(0., 0.)
        .size(width, height)
        .radius(3.)
        .border(1., c.ink.alpha(if c.dark { 0.10 } else { 0.14 }))
        .inert()
        .a11y_hidden();
    let face = el().size(width, height).radius(3.).clip_rounded(3.);
    if let Some(art) = art {
        return face
            .fill(c.surface)
            .child(
                el().key("art")
                    .absolute(0., 0.)
                    .size(width, height)
                    .pixels_fit(art, rune::SurfaceFit::Fill)
                    .transition(transition(false)),
            )
            .child(edge);
    }
    let initial = title
        .chars()
        .find(|ch| ch.is_alphanumeric())
        .map_or_else(|| "·".to_owned(), |ch| ch.to_uppercase().collect());
    face.fill(c.surface)
        .center()
        .child(
            el().absolute(0., 0.)
                .size((width * 0.07).max(3.), height)
                .fill(c.raised)
                .a11y_hidden(),
        )
        .child(
            label(
                initial,
                display((width * 0.46).clamp(15., 84.), 650.),
                c.ink3,
            )
            .a11y_hidden(),
        )
        .child(edge)
}

#[cfg(test)]
mod phone_scroll {
    use super::*;
    use rune::{
        Runtime,
        TouchPhase::{self, Ended, Moved, Started},
    };

    fn phone(test: impl FnOnce(&mut Runtime<Ui>)) {
        let _turn = crate::speak("en");
        let dir = tempfile::tempdir().unwrap();
        let app =
            sumiya_services::App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        let mut window = Runtime::new(
            Ui::new(app.clone(), crate::Route::Settings(None), true),
            |ui, cx| {
                crate::theme::set(ui, cx, false);
                ui.window().heading.bind();
                on_phone([0.; 4], || {
                    let control = slider(
                        "level",
                        "Level",
                        50.,
                        Range {
                            min: 0.,
                            max: 100.,
                            step: 1.,
                            neutral: 50.,
                        },
                        200.,
                        |ui, value| {
                            let (calls, _) = ui.updating.unwrap_or_default();
                            ui.updating = Some((calls + 1, value as u32));
                        },
                    );
                    let strip = cover_rail(
                        "rail".into(),
                        vec![
                            el().key("cover")
                                .size(1200., 180.)
                                .on_press(|ui: &mut Ui| ui.window_mut().dropping = true),
                        ],
                        0.,
                        |_, _, _| None,
                    );
                    let content = col()
                        .key("items")
                        .w_full()
                        .child(strip)
                        .child(control)
                        .child(
                            el().key("button")
                                .w_full()
                                .h(4380.)
                                .on_press(|ui: &mut Ui| ui.window_mut().dropping = true),
                        )
                        .children(ui.updating.map(|_| el().key("loaded").w_full().h(600.)));
                    // Like Home and Title: the viewport is inside an unkeyed body.
                    let body = col()
                        .grow(1.)
                        .shrink()
                        .min_h(0.)
                        .w_full()
                        .child(scroller_at("page-scroll", &Place::default(), content));
                    Sheet::new("Books", body)
                        .bar([el().key("filter").size(100., 48.)])
                        .build()
                })
            },
            (412., 820.),
            rune::Env::new(true, 1.),
        );
        window.frame(0.);
        window.frame(1. / 60.);
        test(&mut window);
        app.shutdown();
    }

    fn rect(window: &Runtime<Ui>, key: &str) -> [f32; 4] {
        window
            .elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect
    }

    fn touch(window: &mut Runtime<Ui>, phase: TouchPhase, x: f32, y: f32, time: f64) {
        window.touch(1, phase, x, y, time);
        window.frame(1. / 60.);
    }

    #[test]
    fn a_form_can_wrap_its_title_beside_back_and_continue() {
        let _turn = crate::speak("it");
        let dir = tempfile::tempdir().unwrap();
        let app =
            sumiya_services::App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        let mut w = Runtime::new(
            Ui::new(app.clone(), crate::Route::Settings(None), true),
            |ui, cx| {
                crate::theme::set(ui, cx, false);
                on_phone([0.; 4], || {
                    Sheet::new(
                        sumiya_i18n::t("repository-add"),
                        scroller("form", el().h(1000.)),
                    )
                    .back(|ui, _| ui.step(false))
                    .tool(button("continue", sumiya_i18n::t("continue")).on(|ui, _| ui.step(true)))
                    .build()
                })
            },
            (360., 640.),
            rune::Env::new(true, 1.),
        );
        w.set_system_text_scale(1.6);
        w.frame(0.);
        let caption = sumiya_i18n::t("repository-add");
        let title = w
            .elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(&caption))
            .unwrap();
        assert!(!title.text_cut);
        let back = rect(&w, "go-back");
        let action = rect(&w, "continue");
        assert!(title.rect[0] >= back[0] + back[2]);
        assert!(title.rect[0] + title.rect[2] <= action[0]);
        assert!(action[0] + action[2] <= 360.);
        assert!(title.rect[1] + title.rect[3] <= rect(&w, "form")[1]);
        app.shutdown();
    }

    #[test]
    fn a_tall_empty_page_keeps_its_first_line_and_last_action_reachable() {
        let mut w = Runtime::new(
            (),
            |_, _| {
                on_phone([0.; 4], || {
                    col()
                        .w_full()
                        .h_full()
                        .child(el().w_full().h(80.))
                        .child(empty(
                            "Books",
                            "No books yet",
                            vec![el().h(300.), el().key("last").h(48.)],
                            false,
                        ))
                })
            },
            (360., 320.),
            rune::Env::new(true, 1.),
        );
        w.frame(0.);
        let first = w
            .elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some("Books"))
            .unwrap();
        assert!(first.rect[1] >= 80.);
        w.update(|_, tx| tx.scroll_to_instant("empty-scroll", 0., 1000.));
        w.frame(1. / 60.);
        let last = w
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("last"))
            .unwrap();
        assert_eq!(last.visible[3], last.rect[3]);
        assert!(last.rect[1] + last.rect[3] <= 320.);
    }

    #[test]
    fn elastic_pull_never_moves_the_heading_or_its_toolbar() {
        phone(|w| {
            let at_top = rect(w, "items")[1];
            let heading = rect(w, "header");
            let toolbar = rect(w, "toolbar");
            assert_eq!(at_top, toolbar[1] + toolbar[3]);
            touch(w, Started, 160., 200., 0.);
            touch(w, Moved, 161., 660., 0.1);
            assert!(rect(w, "items")[1] > at_top + 80.);
            touch(w, Ended, 161., 660., 0.15);
            for _ in 0..70 {
                w.frame(1. / 60.);
                assert_eq!(rect(w, "header"), heading);
                assert_eq!(rect(w, "toolbar"), toolbar);
            }
            assert_eq!(rect(w, "items")[1], at_top);
            assert!(!w.state.window().dropping);
        });
    }

    #[test]
    fn a_list_that_now_fits_restores_its_heading() {
        phone(|w| {
            let at_top = rect(w, "items")[1];
            touch(w, Started, 160., 510., 0.);
            touch(w, Moved, 160., 350., 0.1);
            touch(w, Ended, 160., 350., 0.6);
            assert!(rect(w, "header")[1] < 0.);
            let content = rect(w, "items")[3];
            w.set_viewport((412., content + at_top + 20.), 1.);
            w.frame(1. / 60.);
            assert_eq!(rect(w, "header")[1], 0.);
            assert_eq!(rect(w, "items")[1], at_top);
            touch(w, Started, 160., 610., 1.);
            touch(w, Moved, 160., 350., 1.1);
            touch(w, Ended, 160., 350., 1.2);
            assert_eq!(rect(w, "header")[1], 0.);
            assert_eq!(rect(w, "items")[1], at_top);
        });
    }

    #[test]
    fn drag_and_coast_keep_the_viewport_and_follow_the_finger_through_a_reload() {
        phone(|w| {
            let viewport = rect(w, "page-scroll");
            let [_, top, _, _] = rect(w, "items");
            let height = rect(w, "header")[3];
            touch(w, Started, 190., 605., 0.);
            for i in 1..=8 {
                let by = i as f32 * 25.;
                touch(w, Moved, 190., 605. - by, f64::from(i) / 60.);
                assert_eq!(rect(w, "page-scroll"), viewport);
                assert_eq!(rect(w, "items")[1], top - by);
                if i == 2 {
                    assert!((-height..0.).contains(&rect(w, "header")[1]));
                }
            }
            touch(w, Ended, 190., 405., 0.14);
            assert_eq!(rect(w, "header")[1], -height);
            let mut last = rect(w, "items")[1];
            for i in 0..24 {
                if i == 6 {
                    w.update(|ui, _| ui.updating = Some((1, 10)));
                }
                w.frame(1. / 60.);
                assert_eq!(rect(w, "page-scroll"), viewport);
                let now = rect(w, "items")[1];
                assert!(now < last, "coast frame {i}: {last} -> {now}");
                last = now;
            }
            assert!(w.find("loaded").is_some());
            // A second flick catches the moving page; a tap catches it without opening a row.
            touch(w, Started, 175., 500., 0.56);
            touch(w, Moved, 175., 430., 0.60);
            touch(w, Moved, 175., 360., 0.64);
            touch(w, Ended, 175., 360., 0.65);
            w.frame(1. / 60.);
            assert!(rect(w, "items")[1] < last - 140.);
            touch(w, Started, 175., 510., 0.69);
            let caught = rect(w, "items")[1];
            touch(w, Ended, 175., 510., 0.72);
            w.frame(1. / 60.);
            assert_eq!(rect(w, "items")[1], caught);
            assert!(!w.state.window().dropping);
        });
    }

    #[test]
    fn a_flick_released_with_the_heading_partway_up_keeps_coasting_as_more_rows_arrive() {
        phone(|w| {
            let viewport = rect(w, "page-scroll");
            let top = rect(w, "items")[1];
            touch(w, Started, 160., 610., 0.);
            touch(w, Moved, 160., 585., 0.015);
            touch(w, Moved, 160., 560., 0.03);
            let [_, y, _, h] = rect(w, "header");
            assert!(y < 0. && y + h > 0.);
            assert_eq!(rect(w, "items")[1], top - 50.);
            touch(w, Ended, 160., 560., 0.035);
            w.update(|ui, _| ui.updating = Some((1, 10)));
            let mut last = rect(w, "items")[1];
            for _ in 0..10 {
                w.frame(1. / 60.);
                let y = rect(w, "items")[1];
                assert!(y < last, "coast stopped: {last} -> {y}");
                assert_eq!(rect(w, "page-scroll"), viewport);
                last = y;
            }
            assert!(last < top - 200.);
            assert_eq!(rect(w, "header")[1], -h);
        });
    }

    #[test]
    fn sparse_frames_and_a_reload_do_not_shorten_a_fling() {
        let travel = |fps: usize| {
            let mut distance = 0.;
            phone(|w| {
                let top = rect(w, "items")[1];
                touch(w, Started, 160., 610., 0.);
                // Android can dispatch several inputs before the next picture.
                for i in 1..=12 {
                    w.touch(1, Moved, 160., 610. - i as f32 * 15., i as f64 / 120.);
                    if i % (120 / fps) == 0 {
                        w.frame_after_gap(1. / fps as f64);
                    }
                }
                w.touch(1, Ended, 160., 430., 0.105);
                let mut previous = top;
                for i in 0..(3 * fps) {
                    if i == fps / 4 {
                        w.update(|ui, _| ui.updating = Some((1, 10)));
                    }
                    w.frame_after_gap(1. / fps as f64);
                    let y = rect(w, "items")[1];
                    assert!(y <= previous, "{fps} Hz: {previous} -> {y}");
                    previous = y;
                }
                distance = top - previous;
            });
            distance
        };
        let (fast, slow) = (travel(120), travel(12));
        assert!(fast > 800. && (slow - fast).abs() <= 2., "{fast} vs {slow}");
    }

    #[test]
    fn the_heading_settles_without_moving_the_list_and_ignores_the_lower_rebound() {
        phone(|w| {
            let at_top = rect(w, "items")[1];
            let height = rect(w, "header")[3];
            touch(w, Started, 160., 230., 0.);
            touch(w, Moved, 160., 200., 0.21);
            assert!((-height..0.).contains(&rect(w, "header")[1]));
            touch(w, Ended, 160., 200., 0.5);
            for _ in 0..45 {
                w.frame(1. / 60.);
                assert_eq!(rect(w, "items")[1], at_top - 30.);
            }
            assert_eq!(rect(w, "header")[1], 0.);
            w.update(|_, tx| tx.scroll_to_instant("page-scroll", 0., 3650.));
            w.frame(1. / 60.);
            touch(w, Started, 160., 705., 1.);
            touch(w, Moved, 160., 115., 1.18);
            let stretched = rect(w, "items")[1];
            touch(w, Ended, 160., 115., 1.2);
            for _ in 0..70 {
                w.frame(1. / 60.);
                assert_eq!(rect(w, "header")[1], -height);
            }
            assert!(rect(w, "items")[1] > stretched + 80.);
            touch(w, Started, 160., 280., 2.5);
            touch(w, Moved, 160., 326., 2.8);
            touch(w, Ended, 160., 326., 3.2);
            for _ in 0..45 {
                w.frame(1. / 60.);
            }
            assert_eq!(rect(w, "header")[1], 0.);
        });
    }

    #[test]
    fn a_large_heading_in_landscape_leaves_room_for_the_last_row_and_keyboard() {
        phone(|w| {
            w.set_system_text_scale(1.6);
            w.set_viewport((915., 412.), 1.);
            w.update(|ui, _| ui.change(|s| s.appearance.motion = sumiya_core::Motion::Reduced));
            w.frame(1. / 60.);
            let [_, _, _, height] = rect(w, "header");
            let viewport = rect(w, "page-scroll");
            let toolbar = rect(w, "toolbar");
            assert_eq!(rect(w, "items")[1], toolbar[1] + toolbar[3]);
            touch(w, Started, 210., 362., 0.);
            touch(w, Moved, 210., 309., 0.06);
            touch(w, Moved, 210., 256., 0.12);
            touch(w, Ended, 210., 256., 0.13);
            let released = rect(w, "items")[1];
            w.frame(1. / 60.);
            assert_eq!(rect(w, "header")[1], -height);
            assert_eq!(rect(w, "page-scroll"), viewport);
            assert!(rect(w, "items")[1] < released);
            w.set_keyboard_inset(140.);
            w.frame(1. / 60.);
            assert_eq!(rect(w, "header")[1], 0.);
            w.update(|_, tx| tx.scroll_to_instant("page-scroll", 0., 10_000.));
            w.frame(1. / 60.);
            let [_, y, _, h] = rect(w, "items");
            assert_eq!(y + h, viewport[1] + viewport[3]);
        });
    }

    #[test]
    fn horizontal_rail_and_vertical_fling_choose_only_one_axis() {
        phone(|w| {
            let top = rect(w, "items")[1];
            touch(w, Started, 330., 230., 0.);
            touch(w, Moved, 210., 220., 0.1);
            touch(w, Ended, 210., 220., 0.5);
            assert_eq!(rect(w, "items")[1], top);
            assert_eq!(rect(w, "header")[1], 0.);
            let left = rect(w, "cover")[0];
            assert!(left < -110.);
            touch(w, Started, 150., 230., 1.);
            touch(w, Moved, 154., 192., 1.03);
            touch(w, Moved, 158., 152., 1.06);
            touch(w, Ended, 158., 152., 1.07);
            w.frame(1. / 60.);
            assert!(rect(w, "items")[1] < top - 80.);
            assert_eq!(rect(w, "cover")[0], left);
            assert!(!w.state.window().dropping);
        });
    }
    #[test]
    fn sliders_do_not_write_on_a_vertical_swipe_but_follow_horizontal_drags_taps_and_mouse() {
        phone(|w| {
            let (x, y) = w.find("level").unwrap();
            touch(w, Started, x, y, 0.);
            touch(w, Moved, x + 1., y - 70., 0.06);
            touch(w, Ended, x + 1., y - 70., 0.5);
            assert_eq!(w.state.updating, None);
            assert!(rect(w, "level")[1] < y - 65.);
        });
        phone(|w| {
            let (x, y) = w.find("level").unwrap();
            let top = rect(w, "items")[1];
            touch(w, Started, x, y, 0.);
            assert_eq!(w.state.updating, None);
            touch(w, Moved, x + 60., y - 5., 0.05);
            assert_eq!(w.state.updating, Some((1, 80)));
            touch(w, Ended, x + 60., y - 5., 0.1);
            assert_eq!(rect(w, "items")[1], top);
            w.state.updating = None;
            touch(w, Started, x - 50., y, 1.);
            touch(w, Ended, x - 50., y, 1.07);
            assert_eq!(w.state.updating, Some((1, 25)));
            w.pointer_down(x + 80., y);
            w.frame(1. / 60.);
            assert_eq!(w.state.updating, Some((2, 90)));
            w.pointer_up(x + 80., y);
        });
    }
}
