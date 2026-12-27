//! What the keyboard, the palette and the controller can do in the reader.
use super::{Aim, Panel, Reader, act, compare, marks, showing};
use crate::{Ui, commands::Command, icons};
use rune::Tx;
use sumiya_core::{Fit, MarkKind, Mode};

fn reading(ui: &Ui) -> bool {
    showing(ui).is_some_and(|r| r.book().is_some())
}
fn paged(ui: &Ui) -> bool {
    showing(ui).is_some_and(|r| r.book().is_some() && !r.is_strip())
}
fn double(ui: &Ui) -> bool {
    showing(ui).is_some_and(|r| r.prefs.layout == Mode::Double)
}
fn enhances(ui: &Ui) -> bool {
    showing(ui).is_some_and(|r| r.engine.enhances())
}
fn can_translate(ui: &Ui) -> bool {
    has_text(ui) && ui.app.text().can_translate()
}
fn has_text(ui: &Ui) -> bool {
    showing(ui).is_some_and(|r| r.pages_on_screen().is_some() && r.has_text())
}
fn zoom(ui: &mut Ui, tx: &mut Tx, factor: f64) {
    act(ui, |r, ui| {
        let at = if ui.settings().reader.zoom_at_pointer {
            r.hand.pointer
        } else {
            None
        };
        let at = at.unwrap_or_else(|| r.middle());
        r.zoom_by(tx, factor, at);
    });
}
fn layout(ui: &mut Ui, mode: Mode) {
    act(ui, |r, ui| r.set_layout(ui, mode));
}

pub static COMMANDS: &[Command] = &[
    // Reading on
    Command {
        id: "reader-next",
        keys: &["PageDown", "N"],
        glyph: &icons::NEXT,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.turn_page(ui, tx, true)),
    },
    Command {
        id: "reader-previous",
        keys: &["PageUp", "P"],
        glyph: &icons::PREV,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.turn_page(ui, tx, false)),
    },
    Command {
        id: "reader-forward",
        keys: &["Space"],
        glyph: &icons::DOWN,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.screenful(ui, tx, true)),
    },
    Command {
        id: "reader-backward",
        keys: &["Shift+Space"],
        glyph: &icons::UP,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.screenful(ui, tx, false)),
    },
    Command {
        id: "reader-left",
        keys: &["Left", "A"],
        glyph: &icons::PREV,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.arrow(ui, tx, 0, false)),
    },
    Command {
        id: "reader-right",
        keys: &["Right", "D"],
        glyph: &icons::NEXT,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.arrow(ui, tx, 0, true)),
    },
    Command {
        id: "reader-up",
        keys: &["Up", "W"],
        glyph: &icons::UP,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.arrow(ui, tx, 1, false)),
    },
    Command {
        id: "reader-down",
        keys: &["Down", "S"],
        glyph: &icons::DOWN,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.arrow(ui, tx, 1, true)),
    },
    Command {
        id: "reader-first",
        keys: &["Home"],
        glyph: &icons::TO_LEFT,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.go_edge(ui, tx, false)),
    },
    Command {
        id: "reader-last",
        keys: &["End"],
        glyph: &icons::TO_RIGHT,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.go_edge(ui, tx, true)),
    },
    Command {
        id: "reader-go",
        keys: &["G", "Ctrl+G"],
        glyph: &icons::SEARCH,
        when: reading,
        run: |ui, tx| act(ui, |r, _| r.ask_page(tx)),
    },
    Command {
        id: "reader-return",
        keys: &["Backspace"],
        glyph: &icons::RESTORE,
        when: |ui| showing(ui).is_some_and(|r| r.jumps.can(true)),
        run: |ui, tx| act(ui, |r, ui| r.retrace(ui, tx, true)),
    },
    Command {
        id: "reader-return-forward",
        keys: &["Shift+Backspace"],
        glyph: &icons::REFRESH,
        when: |ui| showing(ui).is_some_and(|r| r.jumps.can(false)),
        run: |ui, tx| act(ui, |r, ui| r.retrace(ui, tx, false)),
    },
    Command {
        id: "reader-chapter-next",
        keys: &["Ctrl+PageDown", "."],
        glyph: &icons::CHAPTER_NEXT,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.go_chapter(ui, tx, true)),
    },
    Command {
        id: "reader-chapter-previous",
        keys: &["Ctrl+PageUp", ","],
        glyph: &icons::CHAPTER_PREV,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.go_chapter(ui, tx, false)),
    },
    Command {
        id: "reader-advance",
        keys: &["K"],
        glyph: &icons::CLOCK_PLAY,
        when: reading,
        run: |ui, _| act(ui, |r, _| r.toggle_advance()),
    },
    Command {
        id: "reader-advance-slower",
        keys: &["["],
        glyph: &icons::MINUS,
        when: |ui| showing(ui).is_some_and(|r| r.advance.is_some()),
        run: |ui, _| act(ui, |r, ui| r.pace_advance(ui, false)),
    },
    Command {
        id: "reader-advance-faster",
        keys: &["]"],
        glyph: &icons::PLUS,
        when: |ui| showing(ui).is_some_and(|r| r.advance.is_some()),
        run: |ui, _| act(ui, |r, ui| r.pace_advance(ui, true)),
    },
    // Looking closer
    Command {
        id: "reader-zoom-in",
        keys: &["+", "=", "Ctrl++", "Ctrl+="],
        glyph: &icons::PLUS,
        when: reading,
        run: |ui, tx| zoom(ui, tx, 1.2),
    },
    Command {
        id: "reader-zoom-out",
        keys: &["-", "Ctrl+-"],
        glyph: &icons::MINUS,
        when: reading,
        run: |ui, tx| zoom(ui, tx, 1. / 1.2),
    },
    Command {
        id: "reader-zoom-reset",
        keys: &["0", "Ctrl+0"],
        glyph: &icons::EXPAND,
        when: reading,
        run: |ui, tx| {
            act(ui, |r, _| {
                let at = r.middle();
                r.zoom_to(tx, 1., at)
            })
        },
    },
    Command {
        id: "reader-peek",
        keys: &["Z"],
        glyph: &icons::LENS,
        when: reading,
        run: |ui, tx| {
            if !tx.key_repeat() {
                act(ui, |r, _| {
                    let at = r.hand.pointer.unwrap_or_else(|| r.middle());
                    r.peek(tx, true, at)
                })
            }
        },
    },
    Command {
        id: "reader-lens",
        keys: &["L"],
        glyph: &icons::LENS,
        when: reading,
        run: |ui, _| act(ui, |r, _| r.toggle_lens()),
    },
    Command {
        id: "reader-guided",
        keys: &["V"],
        glyph: &icons::PANELS,
        when: reading,
        run: |ui, _| act(ui, |r, ui| r.toggle_guided(ui)),
    },
    // How the book is shown
    Command {
        id: "reader-single",
        keys: &["1"],
        glyph: &icons::PAGE_SINGLE,
        when: reading,
        run: |ui, _| layout(ui, Mode::Single),
    },
    Command {
        id: "reader-vertical",
        keys: &["2"],
        glyph: &icons::PAGE_VERTICAL,
        when: reading,
        run: |ui, _| layout(ui, Mode::Vertical),
    },
    Command {
        id: "reader-double",
        keys: &["3"],
        glyph: &icons::PAGE_DOUBLE,
        when: reading,
        run: |ui, _| layout(ui, Mode::Double),
    },
    Command {
        id: "reader-strip",
        keys: &["4"],
        glyph: &icons::PAGE_STRIP,
        when: reading,
        run: |ui, _| layout(ui, Mode::Strip),
    },
    Command {
        id: "reader-mode",
        keys: &["M"],
        glyph: &icons::ROWS,
        when: reading,
        run: |ui, _| {
            act(ui, |r, ui| {
                let next = r.prefs.layout.next();
                r.set_layout(ui, next)
            })
        },
    },
    Command {
        id: "reader-direction",
        keys: &["R"],
        glyph: &icons::TO_LEFT,
        when: reading,
        run: |ui, _| act(ui, |r, ui| r.change(ui, |p| p.rtl ^= true)),
    },
    Command {
        id: "reader-fit",
        keys: &["F"],
        glyph: &icons::EXPAND,
        when: reading,
        run: |ui, _| {
            act(ui, |r, ui| {
                r.change(ui, |p| {
                    let at = Fit::ALL.iter().position(|f| *f == p.fit).unwrap_or(0);
                    p.fit = Fit::ALL[(at + 1) % Fit::ALL.len()];
                })
            })
        },
    },
    Command {
        id: "reader-crop",
        keys: &["X"],
        glyph: &icons::SELECT,
        when: reading,
        run: |ui, _| act(ui, |r, ui| r.change(ui, |p| p.style.crop ^= true)),
    },
    Command {
        id: "reader-split",
        keys: &["H"],
        glyph: &icons::SPLIT,
        when: paged,
        run: |ui, _| act(ui, |r, ui| r.change(ui, |p| p.split ^= true)),
    },
    Command {
        id: "reader-shift-pairs",
        keys: &["J"],
        glyph: &icons::MIGRATE,
        when: double,
        run: |ui, _| act(ui, |r, _| r.shift_pairs()),
    },
    Command {
        id: "reader-immersive",
        keys: &["I"],
        glyph: &icons::EXPAND,
        when: reading,
        run: |ui, _| ui.change(|s| s.reader.immersive ^= true),
    },
    Command {
        id: "reader-present",
        keys: &["F5"],
        glyph: &icons::PRESENT,
        when: |ui| crate::system::HAS_WINDOWS && reading(ui),
        run: |ui, tx| {
            act(ui, |r, _| {
                let on = !r.chrome.present;
                r.present(tx, on)
            })
        },
    },
    // Panels
    Command {
        id: "reader-chapters",
        keys: &["C"],
        glyph: &icons::LIST,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.set_panel(ui, tx, Some(Panel::Chapters))),
    },
    Command {
        id: "reader-pages",
        keys: &["T"],
        glyph: &icons::GRID,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.set_panel(ui, tx, Some(Panel::Pages))),
    },
    Command {
        id: "reader-options",
        keys: &["O"],
        glyph: &icons::SETTINGS,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.set_panel(ui, tx, Some(Panel::Options))),
    },
    // Better pages
    Command {
        id: "reader-upscale",
        keys: &["U"],
        glyph: &icons::SPARK,
        when: enhances,
        run: |ui, _| act(ui, |r, _| r.toggle_original()),
    },
    Command {
        id: "reader-compare",
        keys: &["Y"],
        glyph: &icons::COMPARE,
        when: enhances,
        run: |ui, _| act(ui, |r, _| r.compare_versions(compare::Kind::Divider)),
    },
    Command {
        id: "reader-compare-side",
        keys: &["Shift+Y"],
        glyph: &icons::SPLIT,
        when: enhances,
        run: |ui, _| act(ui, |r, _| r.compare_versions(compare::Kind::Side)),
    },
    Command {
        id: "reader-compare-pages",
        keys: &["Q"],
        glyph: &icons::SPLIT,
        when: |ui| !crate::theme::is_mobile() && reading(ui),
        run: |ui, _| act(ui, |r, _| r.compare_with_next()),
    },
    Command {
        id: "reader-text",
        keys: &["E"],
        glyph: &icons::TEXT,
        when: has_text,
        run: |ui, _| act(ui, |r, ui| r.show_text(ui, super::text::Mode::Words)),
    },
    Command {
        id: "reader-translate",
        keys: &["Shift+E"],
        glyph: &icons::TRANSLATE,
        when: can_translate,
        run: |ui, _| act(ui, |r, ui| r.show_text(ui, super::text::Mode::Translation)),
    },
    // This page
    Command {
        id: "reader-bookmark",
        keys: &["B"],
        glyph: &icons::BOOKMARK,
        when: reading,
        run: |ui, _| act(ui, |r, ui| r.toggle_mark(ui, MarkKind::Bookmark)),
    },
    Command {
        id: "reader-favourite",
        keys: &["Shift+B"],
        glyph: &icons::HEART,
        when: reading,
        run: |ui, _| act(ui, |r, ui| r.toggle_mark(ui, MarkKind::Favourite)),
    },
    Command {
        id: "reader-note",
        keys: &["Ctrl+M"],
        glyph: &icons::NOTE,
        when: reading,
        run: marks::write_note,
    },
    Command {
        id: "reader-copy",
        keys: &["Ctrl+C"],
        glyph: &icons::COPY,
        when: reading,
        run: |ui, _| act(ui, |r, ui| r.copy_page(ui)),
    },
    Command {
        id: "reader-save",
        keys: &["Ctrl+S"],
        glyph: &icons::EXPORT,
        when: reading,
        run: |ui, _| act(ui, |r, ui| r.save_page(ui)),
    },
    Command {
        id: "reader-cover",
        keys: &[],
        glyph: &icons::LIBRARY,
        when: reading,
        run: |ui, _| act(ui, |r, ui| r.use_as_cover(ui)),
    },
    Command {
        id: "reader-folder",
        keys: &[],
        glyph: &icons::FOLDER,
        when: |ui| crate::system::SHOWS_FOLDERS && reading(ui),
        run: |ui, _| act(ui, |r, ui| r.open_folder(ui)),
    },
    Command {
        id: "reader-download",
        keys: &[],
        glyph: &icons::DOWNLOAD,
        when: |ui| showing(ui).is_some_and(Reader::can_download),
        run: |ui, _| act(ui, |r, ui| r.download(ui)),
    },
    Command {
        id: "reader-mark-read",
        keys: &[],
        glyph: &icons::CHECK,
        when: reading,
        run: |ui, _| act(ui, |r, ui| r.mark_read(ui)),
    },
    Command {
        id: "reader-window",
        keys: &[],
        glyph: &icons::WINDOW,
        when: |ui| crate::system::HAS_WINDOWS && reading(ui),
        run: |ui, tx| marks::another_window(ui, tx),
    },
    Command {
        id: "reader-title",
        keys: &[],
        glyph: &icons::BACK,
        when: reading,
        run: |ui, _| {
            if let Some(id) = showing(ui).and_then(|r| r.book()).map(|b| b.open.manga.id) {
                ui.go(crate::Route::Manga(id));
            }
        },
    },
    Command {
        id: "reader-retry",
        keys: &["Ctrl+R"],
        glyph: &icons::REFRESH,
        when: reading,
        run: |ui, tx| act(ui, |r, ui| r.retry(ui, tx, None)),
    },
    Command {
        id: "reader-restart",
        keys: &[],
        glyph: &icons::HISTORY,
        when: reading,
        run: |ui, tx| {
            act(ui, |r, ui| {
                let chapter = r.chapter;
                r.jump(ui, tx, chapter, Aim::First)
            })
        },
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_command_has_a_name_in_every_language() {
        for tag in ["it", "en"] {
            let _turn = crate::speak(tag);
            for command in COMMANDS {
                assert!(command.id.starts_with("reader-"), "{}", command.id);
                let name = sumiya_i18n::command(command.id);
                assert!(
                    !name.is_empty() && !name.contains("reader-"),
                    "{}: {name}",
                    command.id
                );
            }
        }
    }
}
