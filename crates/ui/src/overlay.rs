//! Everything that floats over a page: menus, questions, messages, the command palette.
use crate::{Ui, kit::*};
use rune::{ScrollSpec, TextEdit};
use std::{
    any::Any,
    rc::Rc,
    time::{Duration, Instant},
};
use sumiya_core::{Error, Notice, NoticeLevel};
use sumiya_i18n::{message, t};

/// A window over the page with its own state: a form, a picker, a question.
pub trait Dialog: Any {
    fn view(&self, ui: &Ui, cx: &mut Cx<Ui>) -> El;
    /// Escape or a press outside. Return false to stay open.
    fn dismiss(&mut self, _ui: &mut Ui) -> bool {
        true
    }
}

type Run = Rc<dyn Fn(&mut Ui, &mut Tx)>;

/// One entry of a menu.
#[derive(Clone)]
pub struct Item {
    pub key: String,
    pub title: Cow<'static, str>,
    pub glyph: Option<&'static Icon>,
    /// The key that does the same, as a hint.
    pub hint: String,
    pub checked: Option<bool>,
    pub danger: bool,
    pub enabled: bool,
    kind: Kind,
}
#[derive(Clone)]
enum Kind {
    Run(Run),
    Sub(Vec<Item>),
    Rule,
    /// Makes no sense here, and does not show.
    Nothing,
}
impl Item {
    pub fn new(
        key: impl Into<String>,
        title: impl Into<Cow<'static, str>>,
        run: impl Fn(&mut Ui, &mut Tx) + 'static,
    ) -> Self {
        Self::with(key.into(), title.into(), Kind::Run(Rc::new(run)))
    }
    pub fn sub(
        key: impl Into<String>,
        title: impl Into<Cow<'static, str>>,
        items: Vec<Item>,
    ) -> Self {
        Self::with(key.into(), title.into(), Kind::Sub(items))
    }
    pub fn rule() -> Self {
        Self::with(String::new(), Cow::Borrowed(""), Kind::Rule)
    }
    fn with(key: String, title: Cow<'static, str>, kind: Kind) -> Self {
        Self {
            key,
            title,
            glyph: None,
            hint: String::new(),
            checked: None,
            danger: false,
            enabled: true,
            kind,
        }
    }
    pub fn glyph(mut self, glyph: &'static Icon) -> Self {
        self.glyph = Some(glyph);
        self
    }
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }
    /// The keys of a command, as the reader has them.
    pub fn command(self, ui: &Ui, command: &str) -> Self {
        if frame().mobile {
            return self;
        }
        let hint = crate::commands::keys(ui, command)
            .into_iter()
            .next()
            .unwrap_or_default();
        self.hint(hint)
    }
    pub fn checked(mut self, on: bool) -> Self {
        self.checked = Some(on);
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    /// Leave it out unless it makes sense.
    pub fn when(mut self, sense: bool) -> Self {
        if !sense {
            self.kind = Kind::Nothing;
        }
        self
    }
    /// Only where the window has tabs.
    pub fn in_tab(self) -> Self {
        self.glyph(&icons::TAB_NEW).when(!frame().mobile)
    }
}

struct Context {
    at: (f32, f32),
    items: Vec<Item>,
    open: Option<String>,
}

#[derive(Clone)]
pub struct Toast {
    id: u64,
    level: NoticeLevel,
    text: String,
    action: Option<(Cow<'static, str>, Run)>,
    until: Instant,
}

#[derive(Default)]
pub struct Overlays {
    /// Key of the control whose menu is open.
    open: Option<String>,
    /// Text narrowing the open list.
    pub filter: TextEdit,
    context: Option<Context>,
    dialogs: Vec<Option<Box<dyn Dialog>>>,
    toasts: Vec<Toast>,
    serial: u64,
    pub palette: Option<crate::palette::Palette>,
}

impl Overlays {
    pub fn is_open(&self, key: &str) -> bool {
        self.open.as_deref() == Some(key)
    }
    pub fn toggle(&mut self, key: &str) {
        self.filter = TextEdit::new("");
        self.context = None;
        self.open = if self.is_open(key) {
            None
        } else {
            Some(key.to_owned())
        };
    }
    pub fn close(&mut self) {
        self.open = None;
        self.context = None;
    }
    pub fn dismiss_all(&mut self) {
        self.close();
        self.dialogs.clear();
        self.palette = None;
    }
    pub fn has_dialog(&self) -> bool {
        !self.dialogs.is_empty()
    }
    pub fn busy(&self) -> bool {
        self.open.is_some() || self.context.is_some() || self.has_dialog() || self.palette.is_some()
    }

    /// Open a menu at a point of the window, for a secondary press.
    pub fn context_menu(&mut self, x: f32, y: f32, items: Vec<Item>) {
        self.open = None;
        self.context = (!items.is_empty()).then_some(Context {
            at: (x, y),
            items,
            open: None,
        });
    }

    pub fn show(&mut self, dialog: impl Dialog) {
        self.close();
        self.dialogs.push(Some(Box::new(dialog)));
    }
    pub fn dialog<T: Dialog>(&self) -> Option<&T> {
        let top: &dyn Any = self.dialogs.last()?.as_deref()?;
        top.downcast_ref()
    }
    pub fn dialog_mut<T: Dialog>(&mut self) -> Option<&mut T> {
        let top: &mut dyn Any = self.dialogs.last_mut()?.as_deref_mut()?;
        top.downcast_mut()
    }
    /// Async answers may belong to a form covered by a question.
    pub(crate) fn find_dialog_mut<T: Dialog>(
        &mut self,
        matches: impl Fn(&T) -> bool,
    ) -> Option<&mut T> {
        self.dialogs.iter_mut().rev().find_map(|slot| {
            let dialog: &mut dyn Any = slot.as_deref_mut()?;
            dialog.downcast_mut::<T>().filter(|d| matches(d))
        })
    }
    pub fn close_dialog(&mut self) {
        self.dialogs.pop();
    }

    pub fn toast(&mut self, level: NoticeLevel, text: impl Into<String>) {
        self.push(level, text.into(), None);
    }
    pub fn toast_with(
        &mut self,
        level: NoticeLevel,
        text: impl Into<String>,
        action: impl Into<Cow<'static, str>>,
        run: impl Fn(&mut Ui, &mut Tx) + 'static,
    ) {
        self.push(level, text.into(), Some((action.into(), Rc::new(run))));
    }
    fn push(&mut self, level: NoticeLevel, text: String, action: Option<(Cow<'static, str>, Run)>) {
        let seconds = match level {
            NoticeLevel::Error => 12,
            NoticeLevel::Warning => 8,
            _ if action.is_some() => 8,
            _ => 4,
        };
        let until = Instant::now() + Duration::from_secs(seconds);
        if let Some(same) = self.toasts.iter_mut().find(|toast| toast.text == text) {
            same.level = level;
            same.action = action;
            same.until = until;
            return;
        }
        self.serial += 1;
        self.toasts.push(Toast {
            id: self.serial,
            level,
            text,
            action,
            until,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }
    pub fn notice(&mut self, notice: &Notice) {
        self.toast(notice.level, message(notice.key, &notice.args));
    }
    pub fn fail(&mut self, e: &Error) {
        self.toast(NoticeLevel::Error, message(e.message_key(), e.args()));
    }
    pub(crate) fn tick(&mut self, tx: &mut Tx) -> bool {
        let now = Instant::now();
        let before = self.toasts.len();
        self.toasts.retain(|toast| toast.until > now);
        if let Some(next) = self.toasts.iter().map(|toast| toast.until).min() {
            tx.wake_after(next - now);
        }
        before != self.toasts.len()
    }
}

impl Ui {
    /// Escape and presses outside: close whatever is on top. False when nothing was.
    pub fn dismiss(&mut self) -> bool {
        let over = self.overlays();
        if over.palette.take().is_some() {
            return true;
        }
        if over.open.is_some() || over.context.is_some() {
            over.close();
            return true;
        }
        let Some(index) = over.dialogs.len().checked_sub(1) else {
            return false;
        };
        let Some(mut top) = over.dialogs[index].take() else {
            return false;
        };
        // A form can ask for confirmation, adding a new top while it is borrowed.
        if top.dismiss(self) {
            self.overlays().dialogs.remove(index);
        } else {
            self.overlays().dialogs[index] = Some(top);
        }
        true
    }
    pub fn discard_changes(&mut self, changed: bool) -> bool {
        if changed {
            self.confirm(
                Question::new(
                    t("discard-title"),
                    t("discard-body"),
                    t("discard"),
                    |ui, _| {
                        ui.overlays().close_dialog();
                    },
                )
                .danger(),
            );
        }
        !changed
    }
    /// Ask before doing something that cannot be taken back.
    pub fn confirm(&mut self, question: Question) {
        self.overlays().show(question);
    }
}

/// A yes or no question.
pub struct Question {
    pub title: Cow<'static, str>,
    pub text: Cow<'static, str>,
    pub yes: Cow<'static, str>,
    pub danger: bool,
    pub run: Option<Answer>,
}
/// What happens after a yes.
pub type Answer = Box<dyn FnOnce(&mut Ui, &mut Tx)>;
impl Question {
    pub fn new(
        title: impl Into<Cow<'static, str>>,
        text: impl Into<Cow<'static, str>>,
        yes: impl Into<Cow<'static, str>>,
        run: impl FnOnce(&mut Ui, &mut Tx) + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            text: text.into(),
            yes: yes.into(),
            danger: false,
            run: Some(Box::new(run)),
        }
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}
impl Dialog for Question {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let content = col().w_full().child(
            label(
                self.text.clone(),
                body(13.5, 450.).lh((20. * frame().text).round()),
                c.ink2,
            )
            .w_full()
            .wrap(),
        );
        let tone = if self.danger {
            Tone::Danger
        } else {
            Tone::Primary
        };
        dialog(
            "question",
            self.title.clone(),
            460.,
            content,
            vec![
                button("dismiss", t("cancel"))
                    .quiet()
                    .on(|ui, _| {
                        ui.dismiss();
                    })
                    .autofocus(),
                button("confirm", self.yes.clone()).tone(tone).on(|ui, tx| {
                    let run = ui
                        .overlays()
                        .dialog_mut::<Question>()
                        .and_then(|q| q.run.take());
                    ui.overlays().close_dialog();
                    if let Some(run) = run {
                        run(ui, tx);
                    }
                }),
            ],
        )
    }
}

/// What a dialog leaves free beside it, and around what it holds.
const DIALOG_SIDE: f32 = 16.;
const DIALOG_PAD: f32 = 22.;
/// The width inside a dialog that takes the whole of a narrow window.
pub fn dialog_room() -> f32 {
    frame().w - 2. * (DIALOG_SIDE + DIALOG_PAD)
}
/// The frame of a dialog. The scrim takes the press that dismisses it.
pub fn dialog(
    key: &str,
    title: impl Into<Cow<'static, str>>,
    width: f32,
    content: El,
    actions: Vec<El>,
) -> El {
    framed(key, title.into(), true, width, content, actions)
}
/// A long editor takes the safe part of the window. Its action stays above the keyboard.
pub fn form(key: &'static str, title: Cow<'static, str>, content: El, action: Option<El>) -> El {
    let f = frame();
    let body = scroller(
        format!("{key}-scroll"),
        content.w_full().px(16.).pt(8.).pb(32.),
    );
    let page = Sheet::new(title.clone(), body)
        .back(|ui, _| {
            ui.dismiss();
        })
        .tools(action)
        .build();
    // Like a centred dialog, keep the modal inside its surface. A direct modal on
    // the root would be raised over a second dialog or picker opened above it.
    el().key(format!("{key}-scrim"))
        .absolute(0., 0.)
        .size(f.w, f.h)
        .child(
            page.key(key)
                .role("dialog")
                .label(title)
                .fill(p().bg)
                .modal(true, |ui: &mut Ui| {
                    ui.dismiss();
                }),
        )
}

/// The same for content that brings its own heading.
pub fn sheet_dialog(
    key: &str,
    title: impl Into<Cow<'static, str>>,
    width: f32,
    content: El,
    actions: Vec<El>,
) -> El {
    framed(key, title.into(), false, width, content, actions)
}
fn framed(
    key: &str,
    title: Cow<'static, str>,
    headed: bool,
    width: f32,
    content: El,
    actions: Vec<El>,
) -> El {
    let c = p();
    let f = frame();
    let enter = if f.motion {
        rune::Transition::scale(0.97).springs(rune::tok::motion::pair::SNAP)
    } else {
        rune::Transition::none()
    };
    let mut panel = col()
        .key(key.to_owned())
        .role("dialog")
        .label(title.clone())
        .modal(true, |ui: &mut Ui| {
            ui.dismiss();
        })
        .w((f.w - 2. * DIALOG_SIDE).min(width))
        .max_h(f.h - 48.)
        .padding(DIALOG_PAD)
        .gap(14.)
        .radius(6.)
        .fill(c.surface)
        .border(1., c.line_strong)
        .shadow(4., 10., c.shadow)
        .shadow(24., 64., c.shadow)
        .transition(enter)
        .children(headed.then(|| label(title, display(22., 620.), c.ink).w_full().wrap()))
        .child(content.shrink());
    if !actions.is_empty() {
        panel = panel.child(
            row()
                .w_full()
                .gaps(8., 8.)
                .justify_end()
                .flex_wrap()
                .children(actions),
        );
    }
    let [x, y, w, h] = f.whole;
    el().key(format!("{key}-scrim"))
        .absolute(x, y)
        .size(w, h)
        .fill(c.scrim)
        .transition(transition(false))
        .child(el().absolute(-x, -y).size(f.w, f.h).center().child(panel))
}
/// A sheet that comes up from the bottom of a phone, as far as its content needs.
pub fn from_below(key: &str, title: impl Into<Cow<'static, str>>, content: El) -> El {
    let c = p();
    let f = frame();
    let [x, y, w, h] = f.whole;
    let enter = if f.motion {
        rune::Transition::offset(0., 48.).springs(rune::tok::motion::pair::SNAP)
    } else {
        rune::Transition::none()
    };
    let panel = if f.landscape() {
        col()
            .pin(None, Some(f.safe[0]), Some(f.safe[1]), Some(f.safe[2]))
            .w(f.side_width())
    } else {
        col()
            .pin(Some(f.safe[3]), None, Some(f.safe[1]), Some(f.safe[2]))
            .max_h((h - f.safe[0] - f.safe[2] - 24.).max(0.))
            .corners([10., 10., 0., 0.])
    };
    let panel = panel
        .key(key.to_owned())
        .role("dialog")
        .label(title.into())
        .modal(true, |ui: &mut Ui| {
            ui.dismiss();
        })
        .pt(12.)
        .pb(10.)
        .fill(c.surface)
        .border_sides([1., 0., 0., 0.], c.line_strong)
        .shadow(24., 64., c.shadow)
        .transition(if f.landscape() { from_side() } else { enter })
        .child(
            scrolling(
                col()
                    .key(format!("{key}-list"))
                    .w_full()
                    .shrink()
                    .min_h(0.)
                    .scroll(ScrollSpec::default())
                    .child(content),
            )
            .w_full()
            .shrink(),
        );
    el().key(format!("{key}-scrim"))
        .absolute(x, y)
        .size(w, h)
        .fill(c.scrim)
        .transition(transition(false))
        .child(panel)
}
/// Live controls from the current page; picking from a list closes just that list.
struct Options {
    title: &'static str,
    controls: fn(&Ui) -> Vec<El>,
}
impl Dialog for Options {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let title = t(self.title);
        let body = col()
            .w_full()
            .px(16.)
            .gap(12.)
            .child(
                label(title.clone(), display(20., 620.), p().ink)
                    .w_full()
                    .wrap(),
            )
            .children(
                (self.controls)(ui)
                    .into_iter()
                    .map(|el| el.w_full().max_w(frame().w - 32.)),
            )
            .child(
                button("options-done", t("done"))
                    .primary()
                    .wide()
                    .on(|ui, _| ui.overlays().close_dialog()),
            );
        from_below("options", title, body)
    }
}

pub fn options(
    key: &'static str,
    title: &'static str,
    on: bool,
    controls: fn(&Ui) -> Vec<El>,
) -> El {
    tool_state(key, &icons::FILTER, t(title), on, move |ui, tx| {
        tx.blur();
        ui.overlays().show(Options { title, controls });
    })
}

/// Content of a dialog that may be taller than the window.
pub fn dialog_scroll(key: &str, content: El) -> El {
    scrolling(
        col()
            .key(key.to_owned())
            .w_full()
            .max_h(frame().h - 200.)
            .shrink()
            .scroll(ScrollSpec::default())
            .child(content),
    )
    .w_full()
    .shrink()
}

/// Open a menu right under a control, however it was pressed.
pub fn under(tx: &mut Tx, key: &str, items: Vec<Item>) {
    tx.read_layout(
        key.to_owned(),
        move |ui: &mut Ui, at: Option<[f32; 4]>, _: &mut Tx| {
            let [x, y, _, h] = at.unwrap_or([0.; 4]);
            ui.overlays().context_menu(x, y + h + 4., items);
        },
    );
}
/// A menu that hangs from the control keyed `anchor`; open it with `Overlays::toggle`.
pub fn menu(ui: &Ui, anchor: &str, align: Align, items: Vec<Item>) {
    if !ui.window().overlays.is_open(anchor) {
        return;
    }
    let key = format!("{anchor}-menu");
    float(if frame().mobile {
        sheet(&key, None, items)
    } else {
        list(None, items)
            .key(key)
            .anchored_fit(anchor.to_owned(), Side::Bottom, align, 4.)
    });
}
/// A menu on a phone: a sheet at the bottom, near the thumb, as tall as it has to be.
fn sheet(key: &str, open: Option<&str>, items: Vec<Item>) -> El {
    let lines = col().role("menu").w_full().max_w(540.).px(8.);
    from_below(
        key,
        t("more"),
        col().w_full().center().child(entries(lines, open, items)),
    )
}
fn list(open: Option<&str>, items: Vec<Item>) -> El {
    let menu = popover("menu").role("menu").min_w(208.);
    if !frame().mobile {
        return entries(menu, open, items);
    }
    // Lines made for fingers can be more than the window has room for.
    menu.child(
        scrolling(
            col()
                .key("menu-lines")
                .w_full()
                .shrink()
                .min_h(0.)
                .scroll(ScrollSpec::default())
                .child(entries(col().w_full(), open, items)),
        )
        .w_full()
        .shrink(),
    )
}
fn entries(mut menu: El, open: Option<&str>, items: Vec<Item>) -> El {
    let c = p();
    let glyphs = items
        .iter()
        .any(|i| i.glyph.is_some() || i.checked.is_some());
    // A rule stands between two lines, whichever of them are here.
    let (mut any, mut ruled) = (false, false);
    for item in items {
        match item.kind {
            Kind::Nothing => continue,
            Kind::Rule => {
                ruled = any;
                continue;
            }
            Kind::Run(_) | Kind::Sub(_) => any = true,
        }
        if std::mem::take(&mut ruled) {
            menu = menu.child(el().w_full().h(1.).my(4.).fill(c.line).a11y_hidden());
        }
        let ink = if item.danger { c.danger } else { c.ink };
        let lead = match item.checked {
            Some(true) => Some(&icons::CHECK),
            _ => item.glyph,
        };
        let mut line = row()
            .key(item.key.clone())
            .role("menuitem")
            .label(item.title.clone())
            .focusable(item.enabled)
            .disabled(!item.enabled)
            .self_stretch()
            .min_h((touch(32., 48.) * frame().text).round())
            .px(9.)
            .gap(10.)
            .center_y()
            .radius(3.)
            .hover(c.hover)
            .focus_fill(c.hover)
            .cursor(Cursor::Pointer);
        if !item.enabled {
            line = line.opacity(0.4);
        }
        if let Some(on) = item.checked {
            line = line.checked(on);
        }
        if glyphs {
            line = line.child(match lead {
                Some(glyph) => icon(glyph, 16.).color(if item.danger { c.danger } else { c.ink2 }),
                None => el().size(16., 16.),
            });
        }
        // The space is an element of its own: a label that grows would not count for the
        // width of the menu.
        let title = label(item.title.clone(), body(touch(13., 14.5), 520.), ink);
        line = if frame().mobile {
            line.child(title.grow(1.).shrink().py(10.).wrap())
        } else {
            line.child(title.nowrap()).child(el().grow(1.))
        };
        if !item.hint.is_empty() && !frame().mobile {
            line = line.child(
                label(item.hint.clone(), body(11.5, 500.), c.ink3)
                    .nowrap()
                    .ml(12.),
            );
        }
        let entry = match item.kind {
            Kind::Run(run) => line.on_press(move |ui: &mut Ui, tx: &mut Tx| {
                ui.overlays().close();
                run(ui, tx);
            }),
            Kind::Sub(items) => {
                let shown = open == Some(item.key.as_str());
                let phone = frame().mobile;
                let mut below = None;
                if shown && phone {
                    // There is nothing beside a sheet: the others open under the line.
                    below = Some(entries(col().w_full().pl(26.), None, items));
                } else if shown {
                    float(list(None, items).key("submenu").anchored_fit(
                        item.key.clone(),
                        Side::Right,
                        Align::Start,
                        2.,
                    ));
                }
                let key = item.key.clone();
                let more = if phone { &icons::DOWN } else { &icons::NEXT };
                let line = line
                    .expanded(shown)
                    .has_popup(rune::HasPopup::Menu)
                    .child(icon(more, 13.).color(c.ink3))
                    .on_press(move |ui: &mut Ui| {
                        if let Some(menu) = &mut ui.overlays().context {
                            menu.open = if menu.open.as_ref() == Some(&key) {
                                None
                            } else {
                                Some(key.clone())
                            };
                        }
                    });
                match below {
                    Some(below) => col().w_full().child(line).child(below),
                    None => line,
                }
            }
            Kind::Rule | Kind::Nothing => continue,
        };
        menu = menu.child(entry);
    }
    menu
}

/// Everything above the page, in stacking order.
pub(crate) fn layers(ui: &Ui, cx: &mut Cx<Ui>) -> Vec<El> {
    let over = &ui.window().overlays;
    let mut layers = Vec::new();
    for dialog in over.dialogs.iter().flatten() {
        layers.push(dialog.view(ui, cx));
    }
    if let Some(palette) = &over.palette {
        layers.push(palette.view(ui, cx));
    }
    if let Some(menu) = &over.context {
        let f = frame();
        let (open, items) = (menu.open.as_deref(), menu.items.clone());
        layers.push(if f.mobile {
            sheet("context-menu", open, items)
        } else {
            list(open, items).key("context-menu").anchored_rect_fit(
                [menu.at.0.min(f.w - 4.), menu.at.1.min(f.h - 4.), 1., 1.],
                Side::Bottom,
                Align::Start,
                0.,
            )
        });
    }
    layers.append(&mut floats());
    if !over.toasts.is_empty() {
        layers.push(toasts(&over.toasts));
    }
    if ui.window().dropping {
        layers.push(landing());
    }
    layers
}

fn toasts(list: &[Toast]) -> El {
    let c = p();
    let f = frame();
    let width = (f.w - 32.).min(520.);
    col()
        .key("toasts")
        .pin(Some((f.w - width) / 2.), None, None, Some(f.low + 22.))
        .w(width)
        .gap(8.)
        .children(list.iter().map(|toast| {
            let glyph = match toast.level {
                NoticeLevel::Info => &icons::INFO,
                NoticeLevel::Success => &icons::CHECK,
                NoticeLevel::Warning | NoticeLevel::Error => &icons::WARNING,
            };
            let id = toast.id;
            let small = |key: String, title: Cow<'static, str>| {
                row()
                    .key(key)
                    .role("button")
                    .label(title.clone())
                    .focusable(true)
                    .min_w(touch(0., 48.))
                    .h(touch(28., 48.))
                    .px(10.)
                    .center()
                    .radius(3.)
                    .fill(c.bg.alpha(0.12))
                    .hover(c.bg.alpha(0.12))
                    .cursor(Cursor::Pointer)
                    .child(label(title, body(12.5, 620.), c.bg).nowrap())
            };
            let mut slip = row()
                .key(format!("toast-{id}"))
                .role("status")
                .live_region(if toast.level == NoticeLevel::Error {
                    rune::LiveRegion::Assertive
                } else {
                    rune::LiveRegion::Polite
                })
                .w_full()
                .min_h(44.)
                .pl(14.)
                .pr(8.)
                .py(8.)
                .gap(11.)
                .center_y()
                .radius(5.)
                .fill(c.ink)
                .shadow(3., 8., c.shadow)
                .shadow(18., 44., c.shadow)
                .transition(rise())
                .child(icon(glyph, 16.).color(c.bg))
                .child(
                    label(
                        toast.text.clone(),
                        body(13., 520.).lh((18. * frame().text).round()),
                        c.bg,
                    )
                    .grow(1.)
                    .shrink()
                    .wrap()
                    .max_lines(4),
                );
            if let Some((title, run)) = toast.action.clone() {
                slip = slip.child(small(format!("toast-{id}-act"), title).on_press(
                    move |ui: &mut Ui, tx: &mut Tx| {
                        ui.overlays().toasts.retain(|toast| toast.id != id);
                        run(ui, tx);
                    },
                ));
            }
            slip.child(small(format!("toast-{id}-close"), t("close")).on_press(
                move |ui: &mut Ui| {
                    ui.overlays().toasts.retain(|toast| toast.id != id);
                },
            ))
        }))
}

/// Shown while files hover over the window: the whole of it will take them.
fn landing() -> El {
    let c = p();
    let f = frame();
    el().key("landing")
        .absolute(0., 0.)
        .size(f.w, f.h)
        .padding(14.)
        .fill(c.scrim)
        .inert()
        .transition(transition(false))
        .child(
            col()
                .w_full()
                .h_full()
                .center()
                .gap(8.)
                .radius(6.)
                .border(2., c.accent)
                .border_dash(10., 8.)
                .child(icon(&icons::DOWNLOAD, 30.).color(c.accent))
                .child(label(t("drop-to-open"), display(30., 620.), c.ink)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Route;

    #[test]
    fn phone_messages_take_taps_near_both_edges_of_an_action() {
        crate::test_window(Route::Settings(None), |root| {
            let mut window = rune::Runtime::new(
                Ui::new(root.state.app.clone(), Route::Settings(None), true),
                |ui: &Ui, cx| {
                    crate::theme::set(ui, cx, false);
                    on_phone([0.; 4], || toasts(&ui.window().overlays.toasts))
                },
                (412., 915.),
                rune::Env::new(true, 1.),
            );
            for (key, offset) in [("toast-1-close", -20.), ("toast-2-act", 20.)] {
                window.update(|ui, _| {
                    ui.overlays()
                        .toast_with(NoticeLevel::Success, "Saved", "Undo", |ui, _| {
                            ui.go(Route::Settings(Some("home")));
                        });
                });
                window.frame(0.);
                let (x, y) = window.find(key).unwrap();
                window.pointer_down(x, y + offset);
                window.pointer_up(x, y + offset);
                window.frame(0.);
                assert!(window.state.window().overlays.toasts.is_empty());
            }
            assert_eq!(window.state.route(), &Route::Settings(Some("home")));
        });
    }

    #[test]
    fn a_repeated_message_offers_the_latest_action() {
        crate::test_window(Route::Settings(None), |window| {
            let over = window.state.overlays();
            over.toast_with(NoticeLevel::Success, "Saved", "Undo", |ui, _| {
                ui.go(Route::Settings(Some("general")));
            });
            over.toast_with(NoticeLevel::Warning, "Saved", "Undo", |ui, _| {
                ui.go(Route::Settings(Some("home")));
            });
            assert_eq!(over.toasts.len(), 1);
            assert_eq!(over.toasts[0].level, NoticeLevel::Warning);
            window.click("toast-1-act");
            assert_eq!(window.state.route(), &Route::Settings(Some("home")));
        });
    }
}
