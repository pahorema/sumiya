//! Everything that floats over a page: menus, questions, messages, the command palette.
use crate::{Ui, kit::*};
use rune::{ScrollSpec, TextEdit};
use std::{
    any::Any,
    rc::Rc,
    time::{Duration, Instant},
};
use sumiya_core::{Error, Notice, NoticeLevel};
use sumiya_i18n::{t, t_args};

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

/// The text of an error or a notice in the current language.
pub fn message(key: &'static str, args: &[(&'static str, String)]) -> String {
    let args: Vec<(&str, &str)> = args.iter().map(|(n, v)| (*n, v.as_str())).collect();
    t_args(key, &args)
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
        let Some(mut top) = over.dialogs.last_mut().and_then(Option::take) else {
            return false;
        };
        if top.dismiss(self) {
            self.overlays().dialogs.pop();
        } else if let Some(slot) = self.overlays().dialogs.last_mut() {
            *slot = Some(top);
        }
        true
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
    /// Shown in a fixed-width block, for fingerprints and paths.
    pub code: Option<String>,
    pub yes: Cow<'static, str>,
    pub no: Cow<'static, str>,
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
            code: None,
            yes: yes.into(),
            no: t("cancel"),
            danger: false,
            run: Some(Box::new(run)),
        }
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }
}
impl Dialog for Question {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let mut content = col().w_full().gap(12.).child(
            label(self.text.clone(), body(13.5, 450.).lh(20.), c.ink2)
                .w_full()
                .wrap(),
        );
        if let Some(code) = &self.code {
            let mut block = col()
                .key("code")
                .w_full()
                .padding(10.)
                .gap(3.)
                .radius(3.)
                .fill(c.bg)
                .border(1., c.line);
            // Two rows of 32 hexadecimal digits compare more easily than one of 64.
            let cut = if code.len() == 64 { 32 } else { code.len() };
            for part in [&code[..cut], &code[cut..]] {
                if !part.is_empty() {
                    block = block.child(
                        label(part.to_owned(), mono(12.5).lh(18.), c.ink)
                            .selectable(true)
                            .wrap_anywhere(),
                    );
                }
            }
            content = content.child(block);
        }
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
                button("dismiss", self.no.clone())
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
        .w((f.w - 32.).min(width))
        .max_h(f.h - 48.)
        .padding(22.)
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
    el().key(format!("{key}-scrim"))
        .absolute(0., 0.)
        .size(f.w, f.h)
        .center()
        .fill(c.scrim)
        .transition(transition(false))
        .child(panel)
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
    float(
        list(None, items)
            .key(format!("{anchor}-menu"))
            .anchored_fit(anchor.to_owned(), Side::Bottom, align, 4.),
    );
}
fn list(open: Option<&str>, items: Vec<Item>) -> El {
    let c = p();
    let glyphs = items
        .iter()
        .any(|i| i.glyph.is_some() || i.checked.is_some());
    let mut menu = popover("menu").role("menu").min_w(208.);
    for item in items {
        if matches!(item.kind, Kind::Rule) {
            menu = menu.child(el().w_full().h(1.).my(4.).fill(c.line).a11y_hidden());
            continue;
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
            .h((32. * frame().text).round())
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
        line = line
            .child(label(item.title.clone(), body(13., 520.), ink).nowrap())
            .child(el().grow(1.));
        if !item.hint.is_empty() {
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
                if shown {
                    float(list(None, items).key("submenu").anchored_fit(
                        item.key.clone(),
                        Side::Right,
                        Align::Start,
                        2.,
                    ));
                }
                let key = item.key.clone();
                line.expanded(shown)
                    .has_popup(rune::HasPopup::Menu)
                    .child(icon(&icons::NEXT, 13.).color(c.ink3))
                    .on_press(move |ui: &mut Ui| {
                        if let Some(menu) = &mut ui.overlays().context {
                            menu.open = if menu.open.as_ref() == Some(&key) {
                                None
                            } else {
                                Some(key.clone())
                            };
                        }
                    })
            }
            Kind::Rule => continue,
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
        layers.push(
            list(menu.open.as_deref(), menu.items.clone())
                .key("context-menu")
                .anchored_rect_fit(
                    [menu.at.0.min(f.w - 4.), menu.at.1.min(f.h - 4.), 1., 1.],
                    Side::Bottom,
                    Align::Start,
                    0.,
                ),
        );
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
        .pin(Some((f.w - width) / 2.), None, None, Some(22.))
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
                    .h(28.)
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
                    label(toast.text.clone(), body(13., 520.).lh(18.), c.bg)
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
