use super::*;
use crate::Ui;
use rune::{GrowthSpec, ScrollSpec};
use rune_kit_core::{ScrollBar, ScrollBarStyle};
use std::{ops::Range as Span, rc::Rc};

/// Give a scroll viewport Sumiya's thumb: a thin run of ink at the edge that appears
/// with the pointer and thickens under it.
#[track_caller]
pub fn scrolling(viewport: El) -> El {
    let c = p();
    viewport.scroll_bar_styled(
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
    let key = key.into();
    let (seen, back, left) = (place.clone(), place.clone(), place.clone());
    let name = key.clone();
    let mut list = col().key(key);
    if frame().mobile {
        list = list.on_scroll_offset_state(|ui: &mut Ui, at, tx| {
            let y = at.offset[1];
            let window = ui.window_mut();
            let old = window.header_hidden;
            // Ignore small movements, including the clamp at the end when the viewport grows.
            if old {
                window.scroll_peak = window.scroll_peak.max(y.min(at.max[1]));
                if y <= 0. || y + 24. < window.scroll_peak.min(at.max[1]) {
                    window.header_hidden = false;
                    window.scroll_peak = y;
                }
            } else {
                window.scroll_peak = window.scroll_peak.min(y);
                if y > window.scroll_peak + 80. && y + 64. < at.max[1] {
                    window.header_hidden = true;
                    window.scroll_peak = y;
                }
            }
            if old == window.header_hidden {
                tx.live_only();
            }
        });
    }
    scrolling(
        list.w_full()
            .grow(1.)
            .shrink()
            .min_h(0.)
            .instant_entrances()
            .scroll(ScrollSpec::default())
            // What the keyboard goes to must not end up under headings that stick to the
            // top, nor under a bar at the bottom.
            .scroll_margin(96.)
            .on_scroll_offset(move |at| seen.0[0].set(at.offset[1]))
            .on_mount(move |_: &mut Ui, tx: &mut Tx| {
                let at = back.0[1].get();
                if at > 0. {
                    tx.scroll_to_instant(name.clone(), 0., at);
                }
            })
            .on_unmount(move |_: &mut Ui, _: &mut Tx| left.0[1].set(left.0[0].get()))
            .child(content),
    )
    .grow(1.)
    .shrink()
    .min_h(0.)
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
                label(self.title.clone(), display(touch(27., 23.), 620.), c.ink)
                    .role("heading")
                    .level(1)
                    .truncate()
                    .shrink()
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
        let mut page = col().w_full().h_full();
        if nested || !f.header_hidden {
            page = page.child(head.children(self.tools));
        }
        if !self.bar.is_empty() {
            page = page.child(
                row()
                    .key("toolbar")
                    .w_full()
                    .px(g)
                    .pt(if f.header_hidden { 8. } else { 0. })
                    .pb(touch(dense(16., 12., 8.), 10.))
                    .gaps(8., 8.)
                    .center_y()
                    .flex_wrap()
                    .children(self.bar),
            );
        }
        page = page.child(self.body);
        if self.busy {
            page = page.child(working(room(), 0.));
        }
        page
    }
}

/// A heading inside a page, with something to do at its end.
pub fn section(title: impl Into<Cow<'static, str>>, tail: Option<El>) -> El {
    let c = p();
    let head = row().w_full().gap(10.).center_y().child(
        label(title, display(19., 620.), c.ink)
            .role("heading")
            .level(2)
            .truncate()
            .shrink(),
    );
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
        return col().grow(1.).w_full().center().child(words);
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
