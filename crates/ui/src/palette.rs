//! Ctrl+K: type what you want to do or read.
use crate::{Route, Ui, commands, kit::*};
use rune::{Key, TextEdit, text_input};
use sumiya_core::{CancellationToken, MangaId, MangaSummary, text::fold};
use sumiya_i18n::t;

pub struct Palette {
    field: TextEdit,
    /// Follow the best hit until the reader explicitly picks one with the arrows.
    chosen: Option<Choice>,
    titles: Vec<MangaSummary>,
    search: CancellationToken,
}
impl Drop for Palette {
    fn drop(&mut self) {
        self.search.cancel();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Command(&'static str),
    Title(MangaId),
    Search,
}
enum Hit<'a> {
    Command(&'static commands::Command),
    Title(&'a MangaSummary),
    /// Look for what was typed in every source.
    Search,
}
impl Hit<'_> {
    fn choice(&self) -> Choice {
        match self {
            Self::Command(c) => Choice::Command(c.id),
            Self::Title(m) => Choice::Title(m.id),
            Self::Search => Choice::Search,
        }
    }
}

pub fn open(ui: &mut Ui, tx: &mut Tx) {
    if ui.overlays().palette.take().is_some() {
        return;
    }
    ui.overlays().close();
    ui.overlays().palette = Some(Palette {
        field: TextEdit::new(""),
        chosen: None,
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
    let request = palette.begin();
    let text = palette.field.text.trim().to_owned();
    if text.is_empty() && ui.settings().privacy.incognito {
        return;
    }
    let app = ui.app.clone();
    ui.work(
        &request.clone(),
        async move { app.quick_titles(text, 8).await },
        move |ui, found, tx| {
            if !request.is_cancelled()
                && let Ok(found) = found
                && let Some(palette) = &mut ui.overlays().palette
            {
                palette.titles = found;
                if let Some(palette) = &ui.window().overlays.palette
                    && palette.chosen.is_some()
                {
                    tx.scroll_into_view(format!("hit-{}", palette.selected(&palette.hits(ui))));
                }
            }
        },
    );
}

impl Palette {
    fn begin(&mut self) -> CancellationToken {
        self.search.cancel();
        self.search = CancellationToken::new();
        self.chosen = None;
        self.titles.clear();
        self.search.clone()
    }
    fn selected(&self, hits: &[Hit<'_>]) -> usize {
        self.chosen
            .and_then(|chosen| hits.iter().position(|hit| hit.choice() == chosen))
            .unwrap_or(0)
    }
    fn hits(&self, ui: &Ui) -> Vec<Hit<'_>> {
        let needle = fold(self.field.text.trim());
        let words: Vec<&str> = needle.split_whitespace().collect();
        let mut hits: Vec<Hit<'_>> = Vec::new();
        let commands = commands::all()
            .filter(|c| c.id != "palette" && c.supported() && (c.when)(ui))
            .filter(|c| {
                if words.is_empty() {
                    return true;
                }
                let name = fold(&name(c));
                words.iter().all(|w| name.contains(w))
            })
            .map(Hit::Command);
        let titles = if !words.is_empty() {
            self.titles.len()
        } else if ui.settings().privacy.incognito {
            0
        } else {
            5
        };
        hits.extend(self.titles.iter().take(titles).map(Hit::Title));
        if frame().mobile {
            hits.extend(commands);
        } else {
            hits.extend(commands.take(12));
        }
        if !words.is_empty() {
            hits.push(Hit::Search);
        }
        hits
    }

    pub fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let f = frame();
        let width = (f.w - 32.).min(620.);
        let hits = self.hits(ui);
        let chosen = self.selected(&hits);
        let field_height = (40. * f.text).round().max(touch(0., 48.));
        let line_height = (24. * f.text).round();
        let mut list = col().role("listbox").label(t("command-palette")).w_full();
        for (i, hit) in hits.iter().enumerate() {
            let on = i == chosen;
            let mut line = row()
                .key(format!("hit-{i}"))
                .role("option")
                .checked(on)
                .w_full()
                .min_h((42. * f.text).round().max(touch(42., 48.)))
                .press(c.press)
                .px(10.)
                .gap(12.)
                .center_y()
                .radius(3.)
                .fill(if on { c.raised } else { Color::TRANSPARENT })
                .hover(c.hover)
                .cursor(Cursor::Pointer);
            line = match hit {
                Hit::Command(command) => {
                    let keys = command.chords(ui).next().filter(|_| !f.mobile);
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
                        .children(
                            keys.map(|key| label(key.to_owned(), body(12., 500.), c.ink3).nowrap()),
                        )
                }
                Hit::Title(m) => line
                    .label(m.title.clone())
                    .child(cover(
                        ui.covers.get(m.id, m.cover_revision, 28.),
                        &m.title,
                        28.,
                        40.,
                    ))
                    .child(words(m.title.clone(), m.author.clone().unwrap_or_default()).min_w(0.))
                    .child(
                        label(m.source_name.clone(), body(12., 480.), c.ink3)
                            .max_w(width * 0.32)
                            .truncate()
                            .help_when_truncated(m.source_name.clone()),
                    ),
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
            let choice = hit.choice();
            list = list.child(line.on_press(move |ui: &mut Ui, tx: &mut Tx| run(ui, tx, choice)));
        }
        let [x, y, w, h] = f.whole;
        // Above the keyboard of the screen every line counts.
        let top = if f.mobile { 10. } else { (f.h * 0.14).max(40.) };
        el().key("palette-scrim")
            .absolute(x, y)
            .size(w, h)
            .fill(c.scrim)
            .transition(transition(false))
            .child(
                col()
                    .key("palette")
                    .role("dialog")
                    .label(t("command-palette"))
                    .modal(true, |ui: &mut Ui| ui.overlays().palette = None)
                    .absolute((f.w - width) / 2. - x, top - y)
                    .w(width)
                    .max_h(if f.mobile { f.h - 20. } else { f.h * 0.7 })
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
                            .h((46. * f.text).round().max(touch(0., 48.)))
                            .px(10.)
                            .gap(12.)
                            .center_y()
                            .child(icon(&icons::SEARCH, 18.).color(c.accent_ink))
                            .child(
                                text_input(&self.field, body(16., 480.).lh(line_height))
                                    .key("palette-input")
                                    .label(t("command-palette"))
                                    .placeholder(t("palette-hint"), c.ink3)
                                    .color(c.ink)
                                    .caret(c.accent_ink, c.accent_soft)
                                    .no_focus_ring()
                                    .single_line()
                                    .input_mode(rune::InputMode::Search)
                                    .enter_key_hint(rune::EnterKeyHint::Go)
                                    .autocorrect(false)
                                    .grow(1.)
                                    .shrink()
                                    .h(field_height)
                                    .py((field_height - line_height) / 2.)
                                    .on_edit_opt(|ui: &mut Ui| {
                                        ui.overlays().palette.as_mut().map(|p| &mut p.field)
                                    })
                                    .on_input_change(|ui: &mut Ui, tx: &mut Tx| {
                                        tx.scroll_to_instant("palette-list", 0., 0.);
                                        refresh(ui);
                                    })
                                    .on_submit(|ui: &mut Ui, tx: &mut Tx| {
                                        if let Some(palette) = &ui.window().overlays.palette {
                                            let hits = palette.hits(ui);
                                            if let Some(hit) = hits.get(palette.selected(&hits)) {
                                                let choice = hit.choice();
                                                run(ui, tx, choice);
                                            }
                                        }
                                    })
                                    .on_input_key(|ui: &mut Ui, e, tx| {
                                        if !matches!(
                                            e.key,
                                            Key::Down | Key::Up | Key::PageDown | Key::PageUp
                                        ) {
                                            return false;
                                        }
                                        let Some(palette) = &ui.window().overlays.palette else {
                                            return false;
                                        };
                                        let hits = palette.hits(ui);
                                        let n = hits.len();
                                        let here = palette.selected(&hits);
                                        let next = match e.key {
                                            Key::Down => (here + 1) % n,
                                            Key::Up => (here + n - 1) % n,
                                            Key::PageDown => (here + 6).min(n - 1),
                                            _ => here.saturating_sub(6),
                                        };
                                        let choice = hits[next].choice();
                                        if let Some(palette) = &mut ui.overlays().palette {
                                            palette.chosen = Some(choice);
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
fn run(ui: &mut Ui, tx: &mut Tx, choice: Choice) {
    let Some(palette) = ui.overlays().palette.take() else {
        return;
    };
    match choice {
        Choice::Command(id) => {
            if let Some(command) = commands::find(id) {
                (command.run)(ui, tx);
            }
        }
        Choice::Title(id) => ui.go(Route::Manga(id)),
        Choice::Search => ui.go(Route::Search(palette.field.text.trim().to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_titles_follow_the_query_not_the_highlight() {
        let mut palette = Palette {
            field: TextEdit::new("one"),
            chosen: Some(Choice::Title(MangaId(3))),
            titles: vec![MangaSummary {
                id: MangaId(3),
                ..Default::default()
            }],
            search: CancellationToken::new(),
        };
        let old = palette.search.clone();
        let request = palette.begin();
        assert!(old.is_cancelled());
        assert!(
            palette.titles.is_empty(),
            "Return must not open the previous title"
        );
        let title = MangaSummary::default();
        let hits = [Hit::Title(&title), Hit::Search];
        assert_eq!(palette.selected(&hits), 0);
        palette.chosen = Some(Choice::Search);
        assert_eq!(
            palette.selected(&hits),
            1,
            "an explicit choice survives insertion"
        );
        drop(palette);
        assert!(request.is_cancelled());
    }
}
