//! Ctrl+K: type what you want to do or read.
use crate::{Route, Ui, commands, kit::*};
use rune::{Key, TextEdit, text_input};
use sumiya_core::{CancellationToken, MangaSummary, text::fold};
use sumiya_i18n::t;

pub struct Palette {
    field: TextEdit,
    chosen: usize,
    titles: Vec<MangaSummary>,
    search: CancellationToken,
}
enum Hit<'a> {
    Command(&'static commands::Command),
    Title(&'a MangaSummary),
    /// Look for what was typed in every source.
    Search,
}

pub fn open(ui: &mut Ui, tx: &mut Tx) {
    if ui.overlays().palette.take().is_some() {
        return;
    }
    ui.overlays().close();
    ui.overlays().palette = Some(Palette {
        field: TextEdit::new(""),
        chosen: 0,
        titles: Vec::new(),
        search: CancellationToken::new(),
    });
    refresh(ui);
    tx.focus_when_shown("palette-input", false);
}
fn refresh(ui: &mut Ui) {
    let Some(palette) = &mut ui.overlays().palette else {
        return;
    };
    palette.chosen = 0;
    palette.search.cancel();
    palette.search = CancellationToken::new();
    let (scope, text) = (palette.search.clone(), palette.field.text.trim().to_owned());
    let app = ui.app.clone();
    ui.work(
        &scope,
        async move { app.quick_titles(text, 8).await },
        |ui, found, _| {
            if let (Some(palette), Ok(found)) = (&mut ui.overlays().palette, found) {
                palette.titles = found;
            }
        },
    );
}

impl Palette {
    fn hits(&self, ui: &Ui) -> Vec<Hit<'_>> {
        let needle = fold(self.field.text.trim());
        let words: Vec<&str> = needle.split_whitespace().collect();
        let mut hits: Vec<Hit<'_>> = Vec::new();
        let commands = commands::all()
            .filter(|c| (c.when)(ui) && c.id != "palette")
            .filter(|c| {
                let name = fold(&name(c));
                words.iter().all(|w| name.contains(w))
            })
            .map(Hit::Command);
        if words.is_empty() {
            hits.extend(self.titles.iter().take(5).map(Hit::Title));
            hits.extend(commands.take(12));
        } else {
            hits.extend(self.titles.iter().map(Hit::Title));
            hits.extend(commands.take(12));
            hits.push(Hit::Search);
        }
        hits
    }

    pub fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let f = frame();
        let width = (f.w - 32.).min(620.);
        let hits = self.hits(ui);
        let mut list = col().w_full();
        for (i, hit) in hits.iter().enumerate() {
            let on = i == self.chosen;
            let mut line = row()
                .key(format!("hit-{i}"))
                .role("option")
                .checked(on)
                .w_full()
                .min_h(42.)
                .px(10.)
                .gap(12.)
                .center_y()
                .radius(3.)
                .fill(if on { c.raised } else { Color::TRANSPARENT })
                .hover(c.hover)
                .cursor(Cursor::Pointer);
            line = match hit {
                Hit::Command(command) => {
                    let keys = commands::keys(ui, command.id)
                        .into_iter()
                        .next()
                        .unwrap_or_default();
                    line.label(name(command))
                        .child(
                            el().size(28., 20.)
                                .center()
                                .child(icon(command.glyph, 17.).color(c.ink2)),
                        )
                        .child(
                            label(name(command), body(13.5, 540.), c.ink)
                                .grow(1.)
                                .shrink()
                                .truncate(),
                        )
                        .child(label(keys, body(12., 500.), c.ink3).nowrap())
                }
                Hit::Title(m) => line
                    .label(m.title.clone())
                    .child(cover(
                        ui.covers.get(m.id, m.cover_revision, 28.),
                        &m.title,
                        28.,
                        40.,
                    ))
                    .child(words(m.title.clone(), m.author.clone().unwrap_or_default()))
                    .child(label(m.source_name.clone(), body(12., 480.), c.ink3).nowrap()),
                Hit::Search => {
                    let title = sumiya_i18n::t_args(
                        "search-everywhere-for",
                        &[("text", self.field.text.trim())],
                    );
                    line.label(title.clone())
                        .child(
                            el().size(28., 20.)
                                .center()
                                .child(icon(&icons::EXPLORE, 17.).color(c.ink2)),
                        )
                        .child(
                            label(title, body(13.5, 540.), c.ink)
                                .grow(1.)
                                .shrink()
                                .truncate(),
                        )
                }
            };
            list = list.child(line.on_press(move |ui: &mut Ui, tx: &mut Tx| run(ui, tx, i)));
        }
        el().key("palette-scrim")
            .absolute(0., 0.)
            .size(f.w, f.h)
            .fill(c.scrim)
            .transition(transition(false))
            .child(
                col()
                    .key("palette")
                    .role("dialog")
                    .label(t("command-palette"))
                    .modal(true, |ui: &mut Ui| ui.overlays().palette = None)
                    .absolute((f.w - width) / 2., (f.h * 0.14).max(40.))
                    .w(width)
                    .max_h(f.h * 0.7)
                    .padding(6.)
                    .radius(6.)
                    .fill(c.surface)
                    .border(1., c.line_strong)
                    .shadow(4., 10., c.shadow)
                    .shadow(24., 64., c.shadow)
                    .transition(transition(true))
                    .child(
                        row()
                            .w_full()
                            .h(46.)
                            .px(10.)
                            .gap(12.)
                            .center_y()
                            .child(icon(&icons::SEARCH, 18.).color(c.accent_ink))
                            .child(
                                text_input(&self.field, body(16., 480.).lh(24.))
                                    .key("palette-input")
                                    .label(t("command-palette"))
                                    .placeholder(t("palette-hint"), c.ink3)
                                    .color(c.ink)
                                    .caret(c.accent_ink, c.accent_soft)
                                    .no_focus_ring()
                                    .single_line()
                                    .grow(1.)
                                    .shrink()
                                    .h(40.)
                                    .py(8.)
                                    .on_edit_opt(|ui: &mut Ui| {
                                        ui.overlays().palette.as_mut().map(|p| &mut p.field)
                                    })
                                    .on_input_change(|ui: &mut Ui, _: &mut Tx| refresh(ui))
                                    .on_submit(|ui: &mut Ui, tx: &mut Tx| {
                                        let i =
                                            ui.overlays().palette.as_ref().map_or(0, |p| p.chosen);
                                        run(ui, tx, i);
                                    })
                                    .on_input_key(|ui: &mut Ui, e, tx| {
                                        let by = match e.key {
                                            Key::Down => 1,
                                            Key::Up => -1,
                                            _ => return false,
                                        };
                                        let window = ui.window();
                                        let Some(palette) = &window.overlays.palette else {
                                            return false;
                                        };
                                        let n = palette.hits(ui).len().max(1) as isize;
                                        let next =
                                            (palette.chosen as isize + by).rem_euclid(n) as usize;
                                        if let Some(palette) = &mut ui.overlays().palette {
                                            palette.chosen = next;
                                        }
                                        tx.scroll_into_view(format!("hit-{next}"));
                                        true
                                    }),
                            ),
                    )
                    .child(rule())
                    .child(el().h(6.))
                    .child(crate::overlay::dialog_scroll("palette-list", list)),
            )
    }
}
fn name(command: &commands::Command) -> Cow<'static, str> {
    sumiya_i18n::command(command.id)
}
fn run(ui: &mut Ui, tx: &mut Tx, i: usize) {
    enum Go {
        Run(fn(&mut Ui, &mut Tx)),
        To(Route),
    }
    let go = {
        let Some(palette) = &ui.window().overlays.palette else {
            return;
        };
        match palette.hits(ui).into_iter().nth(i) {
            Some(Hit::Command(command)) => Go::Run(command.run),
            Some(Hit::Title(m)) => Go::To(Route::Manga(m.id)),
            Some(Hit::Search) => Go::To(Route::Search(palette.field.text.trim().to_owned())),
            None => return,
        }
    };
    ui.overlays().palette = None;
    match go {
        Go::Run(run) => run(ui, tx),
        Go::To(route) => ui.go(route),
    }
}
