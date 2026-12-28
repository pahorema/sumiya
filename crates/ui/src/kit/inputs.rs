use super::*;
use crate::Ui;
use rune::{EnterKeyHint, InputMode, ScrollSpec, TextEdit, text_input};
use std::rc::Rc;

/// The mobile reader already uses the whole display. Preserve an imported desktop
/// choice until the reader changes it, without offering it as a new action.
pub fn double_taps(
    current: sumiya_core::DoubleClick,
) -> impl Iterator<Item = sumiya_core::DoubleClick> {
    use sumiya_core::DoubleClick;
    use sumiya_i18n::Named;
    DoubleClick::CHOICES.iter().copied().filter(move |&action| {
        !is_mobile() || action != DoubleClick::Fullscreen || action == current
    })
}

const SEGMENT_PAD: f32 = 2.;
fn segment_height() -> f32 {
    (touch(30., 44.) * frame().text)
        .round()
        .max(touch(0., 48. + 2. * SEGMENT_PAD))
}
/// Height of one line of an open list.
fn option_height() -> f32 {
    (touch(30., 48.) * frame().text).round().max(touch(0., 48.))
}

fn track(key: &str, count: usize, current: Option<usize>, seg: f32, segments: El) -> El {
    let c = p();
    let mut track = el()
        .key(key.to_owned())
        .role("radiogroup")
        .no_window_drag()
        .size(seg * count as f32 + 2. * SEGMENT_PAD, segment_height())
        .padding(SEGMENT_PAD)
        .radius(5.)
        .fill(c.raised)
        .motion(rune::tok::motion::SNAP);
    if let Some(current) = current.filter(|i| *i < count) {
        track = track.child(
            el().key("thumb")
                .absolute(SEGMENT_PAD + current as f32 * seg, SEGMENT_PAD)
                .size(seg, segment_height() - 2. * SEGMENT_PAD)
                .radius(3.)
                .fill(c.thumb)
                .a11y_hidden(),
        );
    }
    track.child(segments)
}
/// A choice among a few named values, all visible at once. Segment `i` is keyed
/// `{key}-{i}`. `None` marks no segment.
pub fn segmented(
    key: &str,
    options: &[Cow<'static, str>],
    current: Option<usize>,
    seg: f32,
    pick: impl Fn(&mut Ui, usize) + Clone + 'static,
) -> El {
    let c = p();
    let seg = (seg * frame().text).round().max(touch(0., 48.));
    let phone = frame().phone();
    let mut segments = if phone {
        row()
            .key(key.to_owned())
            .role("radiogroup")
            .w_full()
            .flex_wrap()
            .padding(SEGMENT_PAD)
            .radius(6.)
            .fill(c.raised)
    } else {
        row()
    };
    for (i, name) in options.iter().enumerate() {
        let on = Some(i) == current;
        let pick = pick.clone();
        let cell = if phone {
            // Reserve the widest word even before selection changes its weight.
            let word = rune::text::measure(name, &[], body(12.5, 620.), Some(0.)).0;
            row()
                .grow(1.)
                .shrink()
                .min_w((word.ceil() + 8.).max(48.))
                .flex_basis(0.)
                .min_h(segment_height() - 2. * SEGMENT_PAD)
                .fill(if on { c.thumb } else { Color::TRANSPARENT })
        } else {
            row().size(seg, segment_height() - 2. * SEGMENT_PAD)
        };
        segments = segments.child(
            cell.key(format!("{key}-{i}"))
                .role("radio")
                .label(name.clone())
                .checked(on)
                .focusable(true)
                .px(4.)
                .center()
                .radius(3.)
                .cursor(Cursor::Pointer)
                .hover(if on { Color::TRANSPARENT } else { c.hover })
                .press(c.press)
                .child({
                    let text = label(
                        name.clone(),
                        body(12.5, if on { 620. } else { 520. }),
                        if on { c.ink } else { c.ink2 },
                    );
                    if phone {
                        text.shrink().wrap().align(Align::Center).py(4.)
                    } else {
                        text.truncate()
                    }
                })
                .on_press(move |ui: &mut Ui| pick(ui, i)),
        );
    }
    if phone {
        segments
    } else {
        track(key, options.len(), current, seg, segments)
    }
}
/// How wide each of `count` segments may be in a dialog, `seg` at most.
pub fn dialog_segment(seg: f32, count: usize) -> f32 {
    let room = crate::overlay::dialog_room() - 2. * SEGMENT_PAD;
    seg.min((room / count as f32).floor() / frame().text)
}
/// The same control with glyphs. Each segment brings its own key suffix and tooltip.
pub fn segmented_icons(
    key: &str,
    options: &[(&str, &'static Icon, Cow<'static, str>)],
    current: Option<usize>,
    pick: impl Fn(&mut Ui, usize) + Clone + 'static,
) -> El {
    let c = p();
    let seg = touch(34., 48.);
    let mut segments = row();
    for (i, (suffix, glyph, tip)) in options.iter().enumerate() {
        let on = Some(i) == current;
        let pick = pick.clone();
        segments = segments.child(
            row()
                .key(format!("{key}-{suffix}"))
                .role("radio")
                .label(tip.clone())
                .help(tip.clone())
                .checked(on)
                .focusable(true)
                .size(seg, segment_height() - 2. * SEGMENT_PAD)
                .center()
                .radius(3.)
                .cursor(Cursor::Pointer)
                .hover(if on { Color::TRANSPARENT } else { c.hover })
                .press(c.press)
                .child(icon(glyph, 16.).color(if on { c.ink } else { c.ink3 }))
                .on_press(move |ui: &mut Ui| pick(ui, i)),
        );
    }
    track(key, options.len(), current, seg, segments)
}

/// A slide switch with square shoulders.
pub fn switch(
    key: impl Into<String>,
    title: impl Into<Cow<'static, str>>,
    on: bool,
    flip: impl Fn(&mut Ui, bool) + 'static,
) -> El {
    let c = p();
    let (w, h, knob, inset) = if frame().mobile {
        (46., 26., 18., 4.)
    } else {
        (36., 20., 14., 3.)
    };
    let face = el()
        .size(w, h)
        .radius(4.)
        .fill(if on { c.accent } else { c.line_strong })
        .hover(c.hover)
        .motion(rune::tok::motion::SNAP)
        .child(
            el().key("knob")
                .absolute(if on { w - knob - inset } else { inset }, inset)
                .size(knob, knob)
                .radius(2.)
                .fill(if on { c.on_accent } else { c.ink })
                .a11y_hidden(),
        );
    let hit = if frame().mobile {
        el().size(48., 48.).center().press_scale(0.94).child(face)
    } else {
        face
    };
    hit.key(key.into())
        .role("switch")
        .label(title.into())
        .checked(on)
        .focusable(true)
        .no_window_drag()
        .cursor(Cursor::Pointer)
        .on_press(move |ui: &mut Ui| flip(ui, !on))
}
/// A square tick, for rows that can be selected.
pub fn tick(
    key: impl Into<String>,
    title: impl Into<Cow<'static, str>>,
    on: bool,
    flip: impl Fn(&mut Ui, bool) + 'static,
) -> El {
    let c = p();
    row()
        .key(key.into())
        .role("checkbox")
        .label(title.into())
        .checked(on)
        .focusable(true)
        .size(touch(20., 26.), touch(20., 26.))
        .center()
        .radius(3.)
        .fill(if on { c.accent } else { c.bg.alpha(0.55) })
        .border(1.5, if on { c.accent } else { c.ink3 })
        .cursor(Cursor::Pointer)
        .child(icon(&icons::CHECK, 14.).color(if on { c.on_accent } else { Color::TRANSPARENT }))
        .on_press(move |ui: &mut Ui| flip(ui, !on))
}

/// How a slider maps, moves and names its values.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    pub min: f32,
    pub max: f32,
    pub step: f32,
    /// Where a double press returns to.
    pub neutral: f32,
}
/// A run of ink along a rule, with a page marker where the value is.
pub fn slider(
    key: &str,
    title: impl Into<Cow<'static, str>>,
    value: f32,
    range: Range,
    width: f32,
    set: impl Fn(&mut Ui, f32) + Clone + 'static,
) -> El {
    let c = p();
    let span = (range.max - range.min).max(f32::EPSILON);
    let at = ((value - range.min) / span).clamp(0., 1.);
    let from = ((range.neutral - range.min) / span).clamp(0., 1.);
    let snap = move |v: f32| {
        let v = (v / range.step).round() * range.step;
        v.clamp(range.min, range.max)
    };
    let (drag, step, exact, reset) = (set.clone(), set.clone(), set.clone(), set);
    let (lo, hi) = (at.min(from), at.max(from));
    let height = touch(28., 48.);
    el().key(key.to_owned())
        .role("slider")
        .label(title.into())
        .range_value(f64::from(value), f64::from(range.min), f64::from(range.max))
        .range_step(f64::from(range.step))
        .focusable(true)
        .no_window_drag()
        .size(width, height)
        .cursor(Cursor::Pointer)
        .child(
            el().absolute(0., (height - 3.) / 2.)
                .size(width, 3.)
                .radius(1.5)
                .fill(c.line_strong),
        )
        .child(
            el().absolute(width * lo, (height - 3.) / 2.)
                .size(width * (hi - lo), 3.)
                .fill(c.accent),
        )
        .child(
            el().absolute((width - 6.) * at, (height - 16.) / 2.)
                .size(6., 16.)
                .radius(1.)
                .fill(c.accent),
        )
        .touch_drag_axis(true)
        .on_drag(move |ui: &mut Ui, d, tx| {
            // Rune waits for the axis before sending a touch move. A tap only has Up.
            if d.cancelled() || (d.touch() && d.phase == rune::Phase::Down) {
                tx.live_only();
                return;
            }
            tx.instant();
            if d.clicks >= 2 {
                reset(ui, range.neutral);
            } else {
                drag(
                    ui,
                    snap(range.min + (d.x / d.w.max(1.)).clamp(0., 1.) * span),
                );
            }
        })
        .on_step(move |ui: &mut Ui, by, _| step(ui, snap(value + by as f32 * range.step)))
        .on_set_value(move |ui: &mut Ui, v, _| exact(ui, snap(v as f32)))
}
/// Minus, value, plus: for small whole numbers.
pub fn stepper(
    key: &str,
    title: impl Into<Cow<'static, str>>,
    shown: impl Into<Cow<'static, str>>,
    down: Option<impl Fn(&mut Ui) + 'static>,
    up: Option<impl Fn(&mut Ui) + 'static>,
) -> El {
    let c = p();
    let title = title.into();
    let end = |suffix: &str, glyph: &'static Icon, on: bool| {
        row()
            .key(format!("{key}-{suffix}"))
            .role("button")
            .label(format!(
                "{title} {}",
                if suffix == "less" { "−" } else { "+" }
            ))
            .focusable(on)
            .disabled(!on)
            .size(touch(28., 48.), touch(28., 48.))
            .center()
            .radius(3.)
            .hover(c.hover)
            .press(c.press)
            .opacity(if on { 1. } else { 0.35 })
            .cursor(Cursor::Pointer)
            .child(icon(glyph, 14.).color(c.ink2))
    };
    let mut less = end("less", &icons::MINUS, down.is_some());
    if let Some(down) = down {
        less = less.on_press(move |ui: &mut Ui| down(ui));
    }
    let mut more = end("more", &icons::PLUS, up.is_some());
    if let Some(up) = up {
        more = more.on_press(move |ui: &mut Ui| up(ui));
    }
    row()
        .key(key.to_owned())
        .no_window_drag()
        .h(touch(32., 48.))
        .px(2.)
        .gap(2.)
        .center_y()
        .radius(4.)
        .fill(c.raised)
        .child(less)
        .child(
            row()
                .min_w(44.)
                .center()
                .child(label(shown, figures(14., 600.), c.ink).nowrap()),
        )
        .child(more)
}

/// One value out of a longer list. The list opens under the control and closes on a
/// choice, on Escape or on a press elsewhere. Long lists get a field to narrow them.
pub fn select(
    ui: &Ui,
    key: &str,
    title: impl Into<Cow<'static, str>>,
    options: Vec<Cow<'static, str>>,
    current: Option<usize>,
    width: f32,
    pick: impl Fn(&mut Ui, usize) + Clone + 'static,
) -> El {
    let c = p();
    let title = title.into();
    let open = ui.window().overlays.is_open(key);
    let caption = current
        .and_then(|i| options.get(i).cloned())
        .unwrap_or(Cow::Borrowed("—"));
    if open {
        let searchable = options.len() > 12;
        let needle = sumiya_core::text::fold(&ui.window().overlays.filter.text);
        let shown: Vec<usize> = options
            .iter()
            .enumerate()
            .filter(|(_, o)| {
                !searchable || needle.is_empty() || sumiya_core::text::fold(o).contains(&needle)
            })
            .map(|(i, _)| i)
            .collect();
        let options = Rc::new(options);
        let shown: Rc<[usize]> = shown.into();
        let (keys, build) = (shown.clone(), shown.clone());
        let (name, list_key) = (options.clone(), key.to_owned());
        let list = col()
            .key("options")
            .w_full()
            .growth(rune::GrowthSpec::default())
            .virtual_rows(
                shown.len(),
                option_height(),
                {
                    let list_key = list_key.clone();
                    move |_: &Ui, i| Cow::Owned(format!("{list_key}-opt-{}", keys[i]))
                },
                move |_: &Ui, i| {
                    let n = build[i];
                    let pick = pick.clone();
                    option_row(
                        &list_key,
                        n,
                        name[n].clone(),
                        Some(n) == current,
                        move |ui| {
                            ui.overlays().close();
                            pick(ui, n);
                        },
                    )
                },
            );
        choices_menu(
            ui,
            key,
            title.clone(),
            searchable,
            (width.max(168.), 380.),
            option_list(list, shown.len()),
        );
    }
    let own = key.to_owned();
    row()
        .key(key.to_owned())
        .role("combobox")
        .label(format!("{title}: {caption}"))
        .expanded(open)
        .has_popup(rune::HasPopup::Listbox)
        .focusable(true)
        .no_window_drag()
        .w(width)
        .h((touch(32., 42.) * frame().text).round().max(touch(0., 48.)))
        .pl(11.)
        .pr(8.)
        .gap(8.)
        .center_y()
        .radius(4.)
        .fill(c.raised)
        .hover(c.hover)
        .press(c.press)
        .cursor(Cursor::Pointer)
        .child(
            label(caption, body(13., 560.), c.ink)
                .grow(1.)
                .shrink()
                .truncate(),
        )
        .child(
            icon(&icons::DOWN, 14.)
                .color(c.ink3)
                .icon_rotation(if open { std::f32::consts::PI } else { 0. }),
        )
        .on_press(move |ui: &mut Ui, tx: &mut Tx| {
            ui.overlays().toggle(&own);
            focus_filter(tx);
        })
}
/// Typing narrows a list just opened. Under a finger the keyboard would cover it unasked:
/// there [`option_list`] has the focus.
fn focus_filter(tx: &mut Tx) {
    if !crate::theme::is_mobile() {
        tx.focus_when_shown("menu-filter", false);
    }
}
fn option_list(options: El, count: usize) -> El {
    let mut list = col()
        .key("menu-list")
        .w_full()
        .h((count.max(1) as f32 * option_height()).min(336.))
        .scroll(ScrollSpec::default())
        .child(options);
    if crate::theme::is_mobile() {
        list = list.focusable(true).no_focus_ring().autofocus();
    }
    scrolling(list).w_full().shrink()
}
fn option_row(
    key: &str,
    i: usize,
    name: Cow<'static, str>,
    on: bool,
    pick: impl Fn(&mut Ui) + 'static,
) -> El {
    let c = p();
    row()
        .key(format!("{key}-opt-{i}"))
        .role("option")
        .label(name.clone())
        .checked(on)
        .focusable(true)
        .w_full()
        .h(option_height())
        .px(8.)
        .gap(8.)
        .center_y()
        .radius(3.)
        .hover(c.hover)
        .press(c.press)
        .focus_fill(c.hover)
        .cursor(Cursor::Pointer)
        .child(icon(&icons::CHECK, 14.).color(if on { c.accent_ink } else { Color::TRANSPARENT }))
        .child(
            label(name, body(13., if on { 600. } else { 470. }), c.ink)
                .grow(1.)
                .shrink()
                .truncate(),
        )
        .on_press(pick)
}
fn choices_menu(
    ui: &Ui,
    key: &str,
    title: Cow<'static, str>,
    searchable: bool,
    limits: (f32, f32),
    list: El,
) {
    let name = format!("{key}-menu");
    let search = searchable.then(|| filter_field(ui));
    if frame().phone() || frame().landscape() {
        let body = col()
            .w_full()
            .px(16.)
            .gap(6.)
            .child(
                label(title.clone(), display(19., 620.), p().ink)
                    .w_full()
                    .wrap(),
            )
            .children(search)
            .child(list);
        float(crate::overlay::from_below(&name, title, body));
    } else {
        float(
            popover(name)
                .role("listbox")
                .min_w(limits.0)
                .max_w(limits.1)
                .anchored_fit(key.to_owned(), Side::Bottom, Align::Start, 4.)
                .children(search)
                .child(list),
        );
    }
}

fn filter_field(ui: &Ui) -> El {
    let c = p();
    row()
        .w_full()
        .h((touch(34., 46.) * frame().text).round().max(touch(0., 48.)))
        .px(8.)
        .gap(8.)
        .center_y()
        .border_sides([0., 0., 1., 0.], c.line)
        .mb(4.)
        .child(icon(&icons::SEARCH, 14.).color(c.ink3))
        .child(
            text_input(
                &ui.window().overlays.filter,
                body(13., 450.).lh((20. * frame().text).round()),
            )
            .key("menu-filter")
            .label(sumiya_i18n::t("search"))
            .placeholder(sumiya_i18n::t("search"), c.ink3)
            .color(c.ink)
            .caret(c.accent_ink, c.accent_soft)
            .no_focus_ring()
            .single_line()
            .grow(1.)
            .shrink()
            .input_mode(InputMode::Search)
            .enter_key_hint(EnterKeyHint::Search)
            .h((touch(30., 42.) * frame().text).round().max(touch(0., 48.)))
            .py(5.)
            .on_submit(|_: &mut Ui, tx: &mut Tx| {
                if frame().mobile {
                    tx.blur();
                }
            })
            .on_edit(|ui: &mut Ui| &mut ui.overlays().filter),
        )
}

/// One entry of [`pick_many`].
pub struct Choice {
    /// What `flip` is told.
    pub value: String,
    pub name: String,
    pub on: bool,
    pub count: Option<usize>,
}
/// Any number of values out of a list. The list stays open while they are chosen.
pub fn pick_many(
    ui: &Ui,
    key: &str,
    caption: impl Into<Cow<'static, str>>,
    choices: Vec<Choice>,
    // Something is being left out because of it, so it stands out.
    narrows: bool,
    width: f32,
    flip: impl Fn(&mut Ui, &str) + Clone + 'static,
) -> El {
    let c = p();
    let caption = caption.into();
    let open = ui.window().overlays.is_open(key);
    if open {
        let searchable = choices.len() > 12;
        let needle = sumiya_core::text::fold(&ui.window().overlays.filter.text);
        let shown: Rc<[Choice]> = choices
            .into_iter()
            .filter(|o| {
                !searchable
                    || needle.is_empty()
                    || sumiya_core::text::fold(&o.name).contains(&needle)
            })
            .collect();
        let keys = shown.clone();
        let count = shown.len();
        let name = key.to_owned();
        let list = col()
            .key("options")
            .w_full()
            .growth(rune::GrowthSpec::default())
            .virtual_rows(
                count,
                option_height(),
                move |_: &Ui, i| Cow::Owned(format!("{name}-{}", keys[i].value)),
                {
                    let name = key.to_owned();
                    move |_: &Ui, i| {
                        let (o, flip) = (&shown[i], flip.clone());
                        let value = o.value.clone();
                        row()
                            .key(format!("{name}-{value}"))
                            .role("option")
                            .label(o.name.clone())
                            .checked(o.on)
                            .focusable(true)
                            .w_full()
                            .h(option_height())
                            .px(8.)
                            .gap(10.)
                            .center_y()
                            .radius(3.)
                            .hover(p().hover)
                            .press(p().press)
                            .focus_fill(p().hover)
                            .cursor(Cursor::Pointer)
                            .child(tick_mark(Some(o.on).filter(|on| *on)))
                            .child(
                                label(
                                    o.name.clone(),
                                    body(13., if o.on { 600. } else { 470. }),
                                    p().ink,
                                )
                                .grow(1.)
                                .shrink()
                                .truncate(),
                            )
                            .children(o.count.map(|n| {
                                label(sumiya_i18n::number(n as f64), figures(12.5, 500.), p().ink3)
                            }))
                            .on_press(move |ui: &mut Ui| flip(ui, &value))
                    }
                },
            );
        choices_menu(
            ui,
            key,
            caption.clone(),
            searchable,
            (width.max(220.), 340.),
            option_list(list, count),
        );
    }
    let own = key.to_owned();
    row()
        .key(key.to_owned())
        .role("combobox")
        .label(caption.clone())
        .expanded(open)
        .has_popup(rune::HasPopup::Listbox)
        .focusable(true)
        .no_window_drag()
        .max_w(width)
        .h((touch(32., 42.) * frame().text).round().max(touch(0., 48.)))
        .pl(11.)
        .pr(8.)
        .gap(8.)
        .center_y()
        .radius(4.)
        .fill(if narrows { c.accent_soft } else { c.raised })
        .hover(c.hover)
        .press(c.press)
        .cursor(Cursor::Pointer)
        .child(
            label(
                caption,
                body(13., 560.),
                if narrows { c.accent_ink } else { c.ink },
            )
            .grow(1.)
            .shrink()
            .truncate(),
        )
        .child(
            icon(&icons::DOWN, 14.)
                .color(c.ink3)
                .icon_rotation(if open { std::f32::consts::PI } else { 0. }),
        )
        .on_press(move |ui: &mut Ui, tx: &mut Tx| {
            ui.overlays().toggle(&own);
            focus_filter(tx);
        })
}
/// The box of a choice: wanted, unwanted or neither.
pub fn tick_mark(state: Option<bool>) -> El {
    let c = p();
    row()
        .size(16., 16.)
        .center()
        .radius(3.)
        .fill(if state == Some(true) {
            c.accent
        } else {
            Color::TRANSPARENT
        })
        .border(
            1.5,
            match state {
                Some(true) => c.accent,
                Some(false) => c.danger,
                None => c.line_strong,
            },
        )
        .child(match state {
            Some(true) => icon(&icons::CHECK, 12.).color(c.on_accent),
            Some(false) => icon(&icons::MINUS, 12.).color(c.danger),
            None => el(),
        })
        .a11y_hidden()
}

/// What a text field looks like and does.
pub struct Field<'a> {
    pub key: &'a str,
    pub glyph: Option<&'static Icon>,
    pub hint: Cow<'static, str>,
    pub edit: &'a TextEdit,
}
/// Single-line input with an explicit keyboard layout and return key.
pub struct Input<'a> {
    field: Field<'a>,
    mode: InputMode,
    action: EnterKeyHint,
}
impl<'a> Field<'a> {
    pub fn keyboard(self, mode: InputMode, action: EnterKeyHint) -> Input<'a> {
        Input {
            field: self,
            mode,
            action,
        }
    }
    pub fn search(self) -> Input<'a> {
        self.keyboard(InputMode::Search, EnterKeyHint::Search)
    }
}
impl<'a> From<Field<'a>> for Input<'a> {
    fn from(field: Field<'a>) -> Self {
        field.keyboard(InputMode::Text, EnterKeyHint::Done)
    }
}
/// A single line of text. `pick` finds the edited value again inside the state;
/// `change` runs after every keystroke, `submit` on Return.
pub fn field<'a>(
    f: impl Into<Input<'a>>,
    pick: impl for<'s> Fn(&'s mut Ui) -> Option<&'s mut TextEdit> + Clone + 'static,
    change: impl Fn(&mut Ui, &mut Tx) + Clone + 'static,
    submit: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    field_kind(f.into(), false, |_, _, _| false, pick, change, submit)
}
/// The same for a field whose arrows mean something: `keys` sees every key before the text
/// does, and says whether it took it.
pub fn field_with_keys<'a>(
    f: impl Into<Input<'a>>,
    keys: impl Fn(&mut Ui, &rune::KeyEvent, &mut Tx) -> bool + 'static,
    pick: impl for<'s> Fn(&'s mut Ui) -> Option<&'s mut TextEdit> + Clone + 'static,
    change: impl Fn(&mut Ui, &mut Tx) + Clone + 'static,
    submit: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    field_kind(f.into(), false, keys, pick, change, submit)
}
/// The same for a password: what is typed shows as dots and cannot be copied.
pub fn secret_field<'a>(
    f: impl Into<Input<'a>>,
    pick: impl for<'s> Fn(&'s mut Ui) -> Option<&'s mut TextEdit> + Clone + 'static,
    change: impl Fn(&mut Ui, &mut Tx) + Clone + 'static,
    submit: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    field_kind(f.into(), true, |_, _, _| false, pick, change, submit)
}
fn field_kind(
    Input {
        field: f,
        mode,
        action,
    }: Input<'_>,
    secret: bool,
    keys: impl Fn(&mut Ui, &rune::KeyEvent, &mut Tx) -> bool + 'static,
    pick: impl for<'s> Fn(&'s mut Ui) -> Option<&'s mut TextEdit> + Clone + 'static,
    change: impl Fn(&mut Ui, &mut Tx) + Clone + 'static,
    submit: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    let c = p();
    let key = f.key.to_owned();
    let height = (32. * frame().text).round().max(touch(0., 48.));
    let line = (20. * frame().text).round();
    let mut shell = row()
        .key(format!("{key}-field"))
        .no_window_drag()
        .grow(1.)
        .shrink()
        .min_w(120.)
        .h((touch(34., 42.) * frame().text).round().max(height))
        .pl(10.)
        .pr(3.)
        .gap(8.)
        .center_y()
        .radius(4.)
        .fill(c.surface)
        .border(1., c.line)
        .focus_within_ring(1.5, 0., c.accent_ink);
    if let Some(glyph) = f.glyph {
        shell = shell.child(icon(glyph, 15.).color(c.ink3));
    }
    let changed = change.clone();
    let find = pick.clone();
    let mut input = text_input(f.edit, body(13.5, 450.).lh(line))
        .key(key.clone())
        .label(f.hint.clone())
        .placeholder(f.hint, c.ink3)
        .color(c.ink)
        .caret(c.accent_ink, c.accent_soft)
        .no_focus_ring()
        .single_line()
        .grow(1.)
        .shrink()
        .input_mode(mode)
        .enter_key_hint(action)
        .h(height)
        .py((height - line) / 2.)
        .on_edit_opt(move |ui: &mut Ui| find(ui))
        .on_input_change(changed)
        .on_input_key(keys)
        .on_submit(move |ui: &mut Ui, tx: &mut Tx| {
            if frame().mobile && action != EnterKeyHint::Next {
                tx.blur();
            }
            submit(ui, tx);
        });
    if secret {
        input = input.secure();
    }
    shell = shell.child(input);
    if !f.edit.text.is_empty() {
        shell = shell.child(
            row()
                .key(format!("{key}-clear"))
                .role("button")
                .label(sumiya_i18n::t("clear"))
                .size(touch(26., 48.), touch(26., 48.))
                .press(c.press)
                .center()
                .radius(3.)
                .hover(c.hover)
                .cursor(Cursor::Pointer)
                .child(icon(&icons::CLOSE, 13.).color(c.ink3))
                .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                    if let Some(edit) = pick(ui) {
                        *edit = TextEdit::new("");
                    }
                    change(ui, tx);
                    tx.focus(key.clone(), false);
                }),
        );
    }
    shell
}
/// Several lines of text, at least `height` points tall. Return starts a new line.
pub fn area(
    f: Field<'_>,
    height: f32,
    pick: impl for<'s> Fn(&'s mut Ui) -> Option<&'s mut TextEdit> + 'static,
    change: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    let c = p();
    row()
        .key(format!("{}-field", f.key))
        .no_window_drag()
        .w_full()
        .min_h(height)
        .px(10.)
        .py(7.)
        .radius(4.)
        .fill(c.surface)
        .border(1., c.line)
        .focus_within_ring(1.5, 0., c.accent_ink)
        .child(
            text_input(f.edit, body(13.5, 450.).lh((20. * frame().text).round()))
                .key(f.key.to_owned())
                .label(f.hint.clone())
                .placeholder(f.hint, c.ink3)
                .color(c.ink)
                .caret(c.accent_ink, c.accent_soft)
                .no_focus_ring()
                .return_inserts_newline(true)
                .grow(1.)
                .shrink()
                .min_h(height - 14.)
                .on_edit_opt(pick)
                .on_input_change(change),
        )
}
