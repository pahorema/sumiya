//! The settings: a list of sections beside the one on show, and a search over all of them.
mod about;
mod accounts;
mod controls;
mod data;
mod folders;
mod graphics;
mod keys;
mod look;
mod machine;
mod newer;
mod own;
mod parts;
mod presets;
mod system;
mod table;

use super::{Ctx, SETTINGS, sections};
use crate::{
    Ui,
    kit::{chart::Press, *},
    overlay::Question,
    state::Screen,
};
use rune::{Key, KeyEvent, TextEdit, TextHighlight};
use sumiya_core::{Event, NoticeLevel, Settings, text::fold};
use sumiya_i18n::t;
use table::{Part, Row};

const NAV: f32 = 212.;
const MAX: f32 = 1060.;
/// The most a control may take of a line, beside the words.
const CONTROL: f32 = 440.;

pub struct SettingsScreen {
    ctx: Ctx,
    section: &'static str,
    search: TextEdit,
    place: Place,
    folders: folders::Folders,
    presets: presets::Presets,
    system: system::System,
    accounts: accounts::Accounts,
    keys: keys::Keys,
    machine: machine::Machine,
    parts: parts::Parts,
    graphics: graphics::Graphics,
    components_changed: bool,
    data: data::Data,
    pattern: Option<TextEdit>,
}
fn screen(ui: &mut Ui, f: impl FnOnce(&mut SettingsScreen, &mut Ui)) {
    ui.with::<SettingsScreen, _>(f);
}

/// Things outside the settings that follow them at once.
pub fn applied(ui: &Ui, before: &Settings) {
    let now = ui.settings();
    if now.diagnostics.level != before.diagnostics.level {
        sumiya_diagnostics::logs::set_level(&now.diagnostics.level);
    }
    if now.diagnostics.keep_days != before.diagnostics.keep_days {
        sumiya_diagnostics::logs::set_keep_days(now.diagnostics.keep_days);
    }
    if now.notifications.enabled && !before.notifications.enabled && !ui.headless {
        system::introduce(ui, |_| {});
    }
    if now.cache != before.cache {
        sumiya_renderer::Textures::set_budget(ui.app.budgets().textures);
    }
}

fn glyph(section: &str) -> &'static Icon {
    match section {
        "general" => &icons::ADJUST,
        "appearance" => &icons::PALETTE,
        "home" => &icons::HOME,
        "library" => &icons::LIBRARY,
        "reader" => &icons::PAGE_DOUBLE,
        "upscaling" => &icons::SPARK,
        "ai" => &icons::TRANSLATE,
        "downloads" => &icons::DOWNLOAD,
        "updates" => &icons::REFRESH,
        "network" => &icons::GLOBE,
        "cache" => &icons::CHIP,
        "notifications" => &icons::UPDATES,
        "privacy" => &icons::SHIELD,
        "power" => &icons::BATTERY,
        "windows" => &icons::WINDOW,
        "tracking" => &icons::LINK,
        "backup" => &icons::RESTORE,
        "profiles" => &icons::USER,
        "shortcuts" => &icons::KEYBOARD,
        "components" => &icons::COMPONENTS,
        "diagnostics" => &icons::PULSE,
        _ => &icons::INFO,
    }
}
fn name(section: &str) -> Cow<'static, str> {
    t(&format!("settings-{section}"))
}

/// The words looked for, folded. Nothing while the field is empty.
fn needles(typed: &str) -> Vec<String> {
    fold(typed).split_whitespace().map(str::to_owned).collect()
}
/// Whether every word is somewhere in these texts.
fn found(needles: &[String], texts: &[&str]) -> bool {
    let hay = texts.iter().map(|x| fold(x)).collect::<Vec<_>>().join("\n");
    needles.iter().all(|n| hay.contains(n))
}
/// Where the words are in a text, as ranges of its bytes, joined where they touch.
fn places(needles: &[String], text: &str) -> Vec<std::ops::Range<usize>> {
    if needles.is_empty() {
        return Vec::new();
    }
    // Folding can change lengths, so it is done letter by letter.
    let mut folded = String::new();
    let mut from: Vec<usize> = Vec::new();
    for (at, c) in text.char_indices() {
        let part = fold(c.encode_utf8(&mut [0; 4]));
        from.extend(std::iter::repeat_n(at, part.len()));
        folded.push_str(&part);
    }
    from.push(text.len());
    let end = |at: usize| {
        text[at..]
            .chars()
            .next()
            .map_or(text.len(), |c| at + c.len_utf8())
    };
    let mut out: Vec<std::ops::Range<usize>> = needles
        .iter()
        .filter(|n| !n.is_empty())
        .flat_map(|n| {
            folded
                .match_indices(n.as_str())
                .map(|(i, m)| (i, i + m.len()))
                .collect::<Vec<_>>()
        })
        .map(|(a, b)| from[a]..end(from[b - 1]))
        .collect();
    out.sort_by_key(|r| (r.start, r.end));
    out.dedup_by(|b, a| {
        let joined = b.start <= a.end;
        if joined {
            a.end = a.end.max(b.end);
        }
        joined
    });
    out
}
fn lit(text: Cow<'static, str>, style: TextStyle, ink: Color, needles: &[String]) -> El {
    let c = p();
    let marks: Vec<TextHighlight> = places(needles, &text)
        .into_iter()
        .map(|r| TextHighlight::new(r, c.accent.alpha(if c.dark { 0.34 } else { 0.55 })))
        .collect();
    let words = label(text, style, ink);
    if marks.is_empty() {
        words
    } else {
        words.text_highlights(marks)
    }
}

/// A line with a name, an explanation and a control. `back` brings the usual value back
/// and is there only when this one is another.
fn line(
    id: &str,
    title: Cow<'static, str>,
    hint: Cow<'static, str>,
    needles: &[String],
    back: Option<Press>,
    control: El,
) -> El {
    let c = p();
    let mut head = row()
        .w_full()
        .gap(6.)
        .center_y()
        .child(lit(title, body(13.5, 560.), c.ink, needles).shrink().wrap());
    if let Some(back) = back {
        head = if frame().mobile {
            head.child(tool(
                format!("back-{id}"),
                &icons::RESTORE,
                t("settings-changed"),
                back,
            ))
        } else {
            head.child(
                row()
                    .key(format!("back-{id}"))
                    .role("button")
                    .label(t("settings-changed"))
                    .help(t("settings-changed"))
                    .focusable(true)
                    .size(20., 20.)
                    .center()
                    .radius(3.)
                    .hover(c.hover)
                    .hover_group()
                    .cursor(Cursor::Pointer)
                    .child(
                        el().absolute(7., 7.)
                            .size(6., 6.)
                            .radius(3.)
                            .fill(c.accent)
                            .border(if c.dark { 0. } else { 1. }, c.accent_ink)
                            .group_opacity(1., 0.),
                    )
                    .child(
                        icon(&icons::RESTORE, 14.)
                            .color(c.ink2)
                            .group_opacity(0., 1.),
                    )
                    .on_press(back),
            )
        };
    }
    // Only a switch belongs next to the words. Choices and sliders get a line of their own.
    let min = if frame().phone() {
        room() - 2. * gutter(MAX) - 74.
    } else {
        190.
    };
    let mut words = col().grow(1.).shrink().min_w(min).gap(3.).child(head);
    if !hint.is_empty() {
        words = words.child(
            lit(
                hint,
                body(12., 450.).lh((17. * frame().text).round()),
                c.ink3,
                needles,
            )
            .w_full()
            .wrap_anywhere(),
        );
    }
    row()
        .w_full()
        .min_h(dense(58., 50., 42.))
        .py(dense(9., 7., 4.))
        .gaps(8., 24.)
        .center_y()
        .flex_wrap()
        .justify_between()
        .border_sides([0., 0., 1., 0.], c.line)
        .child(words)
        .child(control)
}
/// A heading inside a section.
fn heading(title: Cow<'static, str>, tail: Option<El>) -> El {
    let c = p();
    row()
        .w_full()
        .pt(dense(30., 24., 16.))
        .pb(8.)
        .gap(10.)
        .items_end()
        .border_sides([0., 0., 1., 0.], c.line_strong)
        .child(
            label(title, display(16.5, 620.), c.ink)
                .role("heading")
                .level(3)
                .wrap()
                .shrink(),
        )
        .child(el().grow(1.))
        .children(tail)
}

impl SettingsScreen {
    pub fn new(ui: &mut Ui, ctx: Ctx, section: Option<&'static str>) -> Self {
        let mut s = Self {
            ctx,
            section: section
                .filter(|wanted| sections().any(|s| s == *wanted))
                .unwrap_or(SETTINGS[0]),
            search: TextEdit::new(""),
            place: Place::default(),
            folders: folders::Folders::default(),
            presets: presets::Presets::default(),
            system: system::System::default(),
            accounts: accounts::Accounts::default(),
            keys: keys::Keys::default(),
            machine: machine::Machine::default(),
            parts: parts::Parts::default(),
            graphics: graphics::Graphics::default(),
            components_changed: false,
            data: data::Data::default(),
            pattern: None,
        };
        s.enter(ui);
        s
    }
    /// Ask for what the section on show needs to know.
    fn enter(&mut self, ui: &mut Ui) {
        let everything = !self.search.text.trim().is_empty();
        let on = |name: &str| everything || self.section == name;
        let ctx = &self.ctx;
        if on("library") {
            self.folders.load(ui, ctx);
        }
        if on("cache") {
            self.system.load_caches(ui, ctx);
        }
        if !is_mobile() && on("windows") {
            self.system.load_shell(ui, ctx);
        }
        if on("notifications") {
            self.system.load_toasts(ui, ctx);
        }
        if on("upscaling") || on("ai") {
            self.graphics.load(ui, ctx);
        }
        self.components_changed = false;
        // Search only shows links to the larger sections. In particular it should
        // not open the backup drive, initialise sync or read the profile list.
        if !everything {
            match self.section {
                "reader" => self.presets.load(ui, ctx),
                "tracking" => self.accounts.load(ui, ctx),
                "backup" => self.data.load(ui, ctx),
                "profiles" => self.data.load_profiles(ui, ctx),
                "components" => self.parts.load(ui, ctx),
                "diagnostics" => self.machine.load(ui, ctx),
                _ => {}
            }
        }
        self.pattern =
            on("downloads").then(|| TextEdit::new(&ui.settings().downloads.name_pattern));
    }
    fn go(&mut self, ui: &mut Ui, section: &'static str) {
        if frame().mobile {
            ui.go(crate::Route::Settings(Some(section)));
            return;
        }
        if self.section != section || !self.search.text.is_empty() {
            self.section = section;
            self.search = TextEdit::new("");
            self.keys.stop();
            self.place.forget();
            self.enter(ui);
            // The address of the page follows, so that other links know where one is.
            let key = self.ctx.page;
            let tabs = ui.windows.values_mut().flat_map(|w| &mut w.tabs);
            for tab in tabs {
                if tab.page.key == key {
                    tab.page.route = crate::Route::Settings(Some(section));
                }
            }
        }
    }

    fn row(&self, ui: &Ui, r: &Row, needles: &[String], usual: &Settings) -> Option<El> {
        if !(r.when)(ui) {
            return None;
        }
        let reset = r.reset;
        let back = (r.changed)(ui.settings(), usual).then(|| -> Press {
            Box::new(move |ui, _| ui.change(|s| reset(s, &Settings::default())))
        });
        Some(line(
            r.id,
            controls::title(r.id),
            controls::hint(r.id),
            needles,
            back,
            (r.control)(ui),
        ))
    }
    /// `named`: nothing beside it says which section this is.
    fn section_view(&self, ui: &Ui, width: f32, named: bool) -> El {
        let c = p();
        let usual = Settings::default();
        let list = table::parts(self.section);
        let changed = list.iter().any(|part| part.changed(ui.settings(), &usual));
        let section = self.section;
        let mut page = col().w(width).pb(64.).children((named || changed).then(|| {
            row()
                .w_full()
                .min_h((44. * frame().text).round())
                .pb(8.)
                .gap(10.)
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line_strong)
                .children(named.then(|| {
                    label(name(section), display(22., 620.), c.ink)
                        .role("heading")
                        .level(2)
                        .truncate()
                        .shrink()
                }))
                .child(el().grow(1.))
                .children(changed.then(|| {
                    button("section-reset", t("settings-reset-section"))
                        .quiet()
                        .glyph(&icons::RESTORE)
                        .on(move |ui, _| reset(ui, Some(section)))
                }))
        }));
        for part in list {
            page = match part {
                Part::Title(key) => page.child(heading(t(key), None)),
                Part::Row(r) => page.children(self.row(ui, &r, &[], &usual)),
                Part::Own(own) => page.child(own.view(self, ui, width)),
            };
        }
        page
    }
    fn results(&self, ui: &Ui, width: f32) -> El {
        let c = p();
        let needles = needles(&self.search.text);
        let usual = Settings::default();
        let mut page = col().w(width).pb(64.);
        let mut any = false;
        for section in sections() {
            let head = name(section);
            let mut block = Vec::new();
            for part in table::parts(section) {
                match part {
                    Part::Row(r) => {
                        if found(
                            &needles,
                            &[&controls::title(r.id), &controls::hint(r.id), &head],
                        ) {
                            block.extend(self.row(ui, &r, &needles, &usual));
                        }
                    }
                    Part::Own(own) => {
                        let words: Vec<Cow<'static, str>> =
                            own.words().iter().map(|w| t(w)).collect();
                        let mut texts: Vec<&str> = words.iter().map(AsRef::as_ref).collect();
                        texts.push(&head);
                        if !found(&needles, &texts) {
                            continue;
                        }
                        if own.is_large() {
                            let title = words.first().cloned().unwrap_or_default();
                            let hint = words.get(1).cloned().unwrap_or_default();
                            let go = button(format!("go-{own:?}"), t("open"))
                                .on(move |ui, _| screen(ui, |s, ui| s.go(ui, section)));
                            block.push(line(&format!("{own:?}"), title, hint, &needles, None, go));
                        } else {
                            block.push(own.view(self, ui, width));
                        }
                    }
                    Part::Title(_) => {}
                }
            }
            if block.is_empty() {
                continue;
            }
            any = true;
            page = page
                .child(
                    row()
                        .key(format!("result-{section}"))
                        .role("link")
                        .label(head.clone())
                        .focusable(true)
                        .w_full()
                        .pt(26.)
                        .pb(8.)
                        .gap(9.)
                        .center_y()
                        .cursor(Cursor::Pointer)
                        .border_sides([0., 0., 1., 0.], c.line_strong)
                        .child(icon(glyph(section), 17.).color(c.ink2))
                        .child(
                            label(head, display(17., 620.), c.ink)
                                .role("heading")
                                .level(2)
                                .shrink()
                                .wrap(),
                        )
                        .child(chevron())
                        .on_press(move |ui: &mut Ui| screen(ui, |s, ui| s.go(ui, section))),
                )
                .children(block);
        }
        if any {
            return page;
        }
        page.child(
            col()
                .w_full()
                .pt(48.)
                .gap(8.)
                .child(label(t("empty-search"), display(24., 620.), c.ink))
                .child(label(t("settings-search-none"), body(13.5, 450.), c.ink3)),
        )
    }

    fn index(&self, width: f32) -> El {
        let c = p();
        col()
            .key("settings-nav")
            .w(width)
            .pb(20.)
            .children(sections().map(|section| {
                let title = name(section);
                row()
                    .key(format!("section-{section}"))
                    .role("link")
                    .label(title.clone())
                    .w_full()
                    .min_h(56.)
                    .gap(14.)
                    .center_y()
                    .py(10.)
                    .press(c.press)
                    .border_sides([0., 0., 1., 0.], c.line)
                    .child(icon(glyph(section), 20.).color(c.accent_ink))
                    .child(
                        label(title, body(15., 560.), c.ink)
                            .grow(1.)
                            .shrink()
                            .wrap(),
                    )
                    .child(chevron())
                    .on_press(move |ui: &mut Ui| ui.go(crate::Route::Settings(Some(section))))
            }))
    }

    fn nav(&self) -> El {
        let c = p();
        let searching = !self.search.text.trim().is_empty();
        let mut list = col()
            .key("settings-nav")
            .role("tablist")
            .label(t("nav-settings"))
            .w_full()
            .gap(1.)
            .focus_group()
            .focus_group_axis(rune::FocusGroupAxis::Vertical);
        let height = (touch(34., 44.) * frame().text).round();
        for section in sections() {
            let on = !searching && self.section == section;
            let title = name(section);
            let mut item = row()
                .key(format!("section-{section}"))
                .role("tab")
                .label(title.clone())
                .a11y_selected(on)
                .focusable(true)
                .w_full()
                .h(height)
                .px(10.)
                .gap(11.)
                .center_y()
                .radius(4.)
                .fill(if on { c.raised } else { Color::TRANSPARENT })
                .hover(c.hover)
                .press(c.press)
                .cursor(Cursor::Pointer)
                .child(icon(glyph(section), 17.).color(if on { c.accent_ink } else { c.ink3 }))
                .child(
                    label(
                        title,
                        body(13., if on { 620. } else { 510. }),
                        if on { c.ink } else { c.ink2 },
                    )
                    .truncate()
                    .shrink(),
                );
            if on {
                item = item.child(
                    el().absolute(-1., 8.)
                        .size(3., height - 16.)
                        .fill(c.accent)
                        .matched("settings-marker")
                        .a11y_hidden(),
                );
            }
            list =
                list.child(item.on_press(move |ui: &mut Ui| screen(ui, |s, ui| s.go(ui, section))));
        }
        list
    }
}

/// Take a section, or everything, back to how the application comes. It can be undone.
fn reset(ui: &mut Ui, section: Option<&'static str>) {
    let usual = Settings::default();
    let mut before = Settings::default();
    let mut changed = Vec::new();
    ui.change(|s| {
        for name in sections().filter(|n| section.is_none_or(|s| s == *n)) {
            for part in table::parts(name) {
                if part.changed(s, &usual) {
                    part.reset(&mut before, s);
                    part.reset(s, &usual);
                    changed.push(part);
                }
            }
        }
    });
    screen(ui, |s, ui| s.enter(ui));
    ui.overlays().toast_with(
        NoticeLevel::Success,
        t("settings-restored"),
        t("undo"),
        move |ui, _| {
            ui.change(|s| {
                for part in &changed {
                    // A choice made since the reset takes precedence.
                    if !part.changed(s, &usual) {
                        part.reset(s, &before);
                    }
                }
            });
            screen(ui, |s, ui| s.enter(ui));
        },
    );
}
fn reset_all(ui: &mut Ui) {
    ui.confirm(Question::new(
        t("dialog-reset-settings"),
        t("dialog-reset-settings-body"),
        t("reset"),
        |ui, _| reset(ui, None),
    ));
}

impl Screen for SettingsScreen {
    fn title(&self, _: &Ui) -> String {
        t("nav-settings").into_owned()
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let g = gutter(MAX);
        let inside = room() - 2. * g;
        let mobile = frame().mobile;
        let index = mobile && matches!(ui.route(), crate::Route::Settings(None));
        let beside = !mobile && inside >= 700.;
        let width = if beside { inside - NAV - 48. } else { inside };
        let searching = !self.search.text.trim().is_empty();
        let content = if searching {
            self.results(ui, width)
        } else if index {
            self.index(width)
        } else {
            self.section_view(ui, width, beside)
        };
        // Another section starts from its own top.
        let key = if searching {
            "settings-found".to_owned()
        } else {
            format!("settings-{}", self.section)
        };
        let content = scroller_at(
            key,
            &self.place,
            row()
                .w_full()
                .pt(2.)
                .pl(if beside { 0. } else { g })
                .child(content),
        );
        if mobile && !index {
            return Sheet::new(name(self.section), content).max(MAX).build();
        }
        let search = field(
            Field {
                key: "settings-search",
                glyph: Some(&icons::SEARCH),
                hint: t("settings-search"),
                edit: &self.search,
            }
            .search(),
            |ui: &mut Ui| ui.edit::<Self>(|s| &mut s.search),
            move |ui, _| {
                screen(ui, |s, ui| {
                    s.place.forget();
                    if searching == s.search.text.trim().is_empty() {
                        s.enter(ui);
                    }
                });
            },
            |_, _| {},
        );
        if index {
            return Sheet::new(self.title(ui), content)
                .max(MAX)
                .bar([search])
                .build();
        }
        let mut sheet = Sheet::new(self.title(ui), el()).max(MAX);
        sheet = sheet.tool(
            row()
                .w(if room() < 560. { 200. } else { 300. })
                .child(search),
        );
        sheet.body = if beside {
            row()
                .w_full()
                .grow(1.)
                .shrink()
                .min_h(0.)
                .pl(g)
                .gap(48.)
                .child(
                    scrolling(
                        col()
                            .key("settings-nav-list")
                            .w(NAV)
                            .h_full()
                            .scroll(Default::default())
                            .child(self.nav().pb(24.)),
                    )
                    .w(NAV)
                    .h_full(),
                )
                .child(col().grow(1.).shrink().min_w(0.).h_full().child(content))
        } else {
            let names = sections().map(name).collect();
            let current = sections().position(|s| s == self.section);
            let pick = select(
                ui,
                "settings-section",
                t("settings-section"),
                names,
                current,
                inside.min(360.),
                |ui, i| {
                    if let Some(section) = sections().nth(i) {
                        screen(ui, |s, ui| s.go(ui, section));
                    }
                },
            );
            col()
                .w_full()
                .grow(1.)
                .shrink()
                .min_h(0.)
                .child(row().w_full().px(g).pt(4.).pb(12.).child(pick))
                .child(content)
        };
        sheet.build()
    }
    fn event(&mut self, ui: &mut Ui, event: &Event) {
        let ctx = &self.ctx;
        if matches!(
            event,
            Event::Settings | Event::Sync { running: false } | Event::Library
        ) && self.section == "reader"
            && self.search.text.trim().is_empty()
        {
            self.presets.stale = true;
        }
        match event {
            Event::Library | Event::Scan { .. } => self.folders.event(ui, ctx, event),
            Event::Settings | Event::Tracking(_)
                if self.section == "tracking" && self.search.text.trim().is_empty() =>
            {
                self.accounts.event(ui, ctx)
            }
            Event::Settings if self.section == "backup" => {
                self.data.follow_target(&ui.settings().backup.sync_target);
            }
            Event::Task if self.section == "diagnostics" => self.machine.event(ui, ctx),
            // Progress is already available through component_phase. Only the end
            // of a job changes what is on disk, possibly for several parts at once.
            Event::Component { phase, .. } if parts::settled(phase) => {
                self.components_changed = true;
            }
            Event::Sync { running } => {
                self.data.event(
                    ui,
                    ctx,
                    *running,
                    self.section == "backup" && self.search.text.trim().is_empty(),
                );
            }
            _ => {}
        }
    }
    fn tick(&mut self, ui: &mut Ui, tx: &mut Tx) -> bool {
        let searching = !self.search.text.trim().is_empty();
        if self.section == "reader" && !searching && self.presets.stale {
            self.presets.load(ui, &self.ctx);
        }
        if std::mem::take(&mut self.components_changed) {
            if searching || matches!(self.section, "upscaling" | "ai") {
                self.graphics.load(ui, &self.ctx);
            } else if self.section == "components" {
                self.parts.load(ui, &self.ctx);
            }
        }
        if self.section == "diagnostics" && !searching {
            return self.machine.tick(ui, tx);
        }
        false
    }
    fn shown(&mut self, ui: &mut Ui) {
        // An incomplete name has not reached settings yet.
        let draft = self.pattern.take().filter(|p| !own::usable(&p.text));
        self.enter(ui);
        if draft.is_some() {
            self.pattern = draft;
        }
    }
    fn focus(&mut self, ui: &mut Ui, on: bool) {
        // Notifications are allowed and forbidden in the system's own settings.
        if on && (self.section == "notifications" || !self.search.text.trim().is_empty()) {
            self.system.load_toasts(ui, &self.ctx);
        }
    }
    fn hidden(&mut self, _: &mut Ui) {
        self.keys.stop();
    }
    fn takes_back(&self) -> bool {
        self.keys.editing() || !self.search.text.is_empty()
    }
    fn key(&mut self, ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
        if self.keys.record(ui, e) {
            return true;
        }
        match &e.key {
            Key::Command('f') if !e.mods.shift && frame().mobile && self.section == "shortcuts" => {
                tx.focus_when_shown_and_reveal("shortcuts-filter", true);
            }
            Key::Command('f') if !e.mods.shift => {
                if frame().mobile && !matches!(ui.route(), crate::Route::Settings(None)) {
                    ui.go(crate::Route::Settings(None));
                }
                tx.focus_when_shown("settings-search", true);
            }
            Key::Escape if self.keys.editing() => self.keys.stop(),
            Key::Escape if !self.search.text.is_empty() => {
                self.search = TextEdit::new("");
                self.place.forget();
                self.enter(ui);
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undoing_a_reset_keeps_later_choices_even_on_the_same_page() {
        crate::test_window(crate::Route::Settings(Some("appearance")), |window| {
            let ui = &mut window.state;
            ui.change(|s| {
                s.appearance.theme = sumiya_core::Theme::Light;
                s.appearance.text_scale = 130;
            });
            reset(ui, Some("appearance"));
            ui.change(|s| {
                s.appearance.text_scale = 115;
                s.appearance.cover_width = 220;
                s.privacy.incognito = true;
            });
            window.click("toast-1-act");
            let s = window.state.settings();
            assert_eq!(s.appearance.theme, sumiya_core::Theme::Light);
            assert_eq!(s.appearance.text_scale, 115);
            assert_eq!(s.appearance.cover_width, 220);
            assert!(s.privacy.incognito);
        });
    }
    #[test]
    fn words_are_found_whatever_their_accents() {
        let n = needles("  VELOCITÀ dei ");
        assert_eq!(n, ["velocita", "dei"]);
        assert!(found(
            &n,
            &["Limite di velocità", "Per tutti i download dei titoli"]
        ));
        assert!(!found(&n, &["Limite di velocità"]));
        assert!(found(&[], &["anything"]));
    }
    #[test]
    fn marks_fall_on_whole_letters() {
        let text = "Velocità più alta";
        let at = |typed: &str| {
            places(&needles(typed), text)
                .into_iter()
                .map(|r| text[r].to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(at("cita"), ["cità"]);
        assert_eq!(at("piu alta"), ["più", "alta"]);
        // Words that overlap make one mark.
        assert_eq!(at("velo locita"), ["Velocità"]);
        assert!(at("zzz").is_empty() && at("").is_empty());
        assert_eq!(places(&needles("ａ"), "Ａb").first(), Some(&(0..3)));
    }
    #[test]
    fn a_search_leads_to_the_setting() {
        let _turn = crate::speak("it");
        let hits = |typed: &str| -> Vec<&'static str> {
            let n = needles(typed);
            SETTINGS
                .iter()
                .flat_map(|s| table::parts(s))
                .filter_map(|x| match x {
                    Part::Row(r) if found(&n, &[&controls::title(r.id), &controls::hint(r.id)]) => {
                        Some(r.id)
                    }
                    _ => None,
                })
                .collect()
        };
        assert!(hits("batteria").contains(&"power.save_on_battery"));
        assert_eq!(hits("dimensione lente"), ["reader.lens_size"]);
        assert!(hits("qualcosa che non esiste").is_empty());
    }
}
