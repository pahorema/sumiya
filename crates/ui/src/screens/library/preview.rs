//! The card that comes up when the pointer rests on a cover: what the title is about,
//! and the two things one would open it for.
use super::{LibraryScreen, act, tiles};
use crate::{Ui, kit::*};
use std::time::Duration;
use sumiya_core::{LibraryView, MangaId, Publication, ReadingState};
use sumiya_i18n::{Named, language_name, t};

const REST: Duration = Duration::from_millis(650);
/// Long enough to cross the gap between the cover and the card.
const LEAVE: Duration = Duration::from_millis(180);

#[derive(Default)]
pub struct Preview {
    /// The title, and the tile it belongs to.
    shown: Option<(MangaId, String)>,
    /// The pointer is on the card.
    held: bool,
}
impl Preview {
    pub fn close(&mut self) {
        *self = Self::default();
    }
    pub fn show(&self, ui: &Ui, screen: &LibraryScreen) {
        let Some((id, anchor)) = &self.shown else {
            return;
        };
        let view = ui.settings().library.view;
        if ui.window().overlays.busy()
            || screen.selection.is_active()
            || !ui.settings().appearance.hover_preview
            || !frame().hover
            || view == LibraryView::Detailed
        {
            return;
        }
        let Some(m) = screen
            .shelf
            .as_ref()
            .and_then(|s| s.titles.iter().find(|m| m.id == *id))
        else {
            return;
        };
        let c = p();
        let id = *id;
        let mut facts: Vec<String> = Vec::new();
        if m.state != ReadingState::Unset {
            facts.push(m.state.name().into_owned());
        }
        if m.publication != Publication::Unknown {
            facts.push(m.publication.name().into_owned());
        }
        facts.extend(m.year.map(|y| y.to_string()));
        facts.extend(m.language.as_deref().map(language_name));
        let mut details = col()
            .w_full()
            .gap(9.)
            .child(
                label(m.title.clone(), display(19., 620.), c.ink)
                    .w_full()
                    .wrap_anywhere()
                    .max_lines(3),
            )
            .child(
                row()
                    .w_full()
                    .gap(10.)
                    .center_y()
                    .child(
                        label(tiles::credit(m), body(12.5, 540.), c.ink2)
                            .grow(1.)
                            .shrink()
                            .truncate(),
                    )
                    .child(tiles::rating(m.rating)),
            );
        if !facts.is_empty() {
            details = details.child(
                label(facts.join("  ·  "), body(12., 450.), c.ink3)
                    .w_full()
                    .wrap(),
            );
        }
        if let Some(text) = screen.synopses.get(&id).filter(|s| !s.trim().is_empty()) {
            details = details.child(
                label(
                    text.trim().to_owned(),
                    body(12.5, 440.).lh((18.5 * frame().text).round()),
                    c.ink2,
                )
                .w_full()
                .wrap_anywhere()
                .max_lines(7),
            );
        }
        if !m.genres.is_empty() {
            details = details.child(
                row()
                    .w_full()
                    .gaps(5., 5.)
                    .flex_wrap()
                    .children(m.genres.iter().take(6).map(|g| tag(g.clone()))),
            );
        }
        let card = col()
            .key("preview")
            .role("dialog")
            .label(m.title.clone())
            .w(328.)
            .padding(16.)
            .gap(9.)
            .radius(5.)
            .fill(c.surface)
            .border(1., c.line_strong)
            .shadow(2., 6., c.shadow)
            .shadow(16., 40., c.shadow)
            .transition(transition(false))
            .on_escape(|ui: &mut Ui, _| {
                ui.with::<LibraryScreen, _>(|s, _| s.preview.close());
            })
            .child(
                scrolling(
                    col()
                        .key(format!("preview-details-{id}"))
                        .w_full()
                        .shrink()
                        .min_h(0.)
                        .scroll(rune::ScrollSpec::default())
                        .child(details.child(tiles::progress(m))),
                )
                .w_full()
                .shrink()
                .min_h(0.),
            )
            .child(
                row()
                    .w_full()
                    .pt(3.)
                    .gap(8.)
                    .child(
                        button(
                            "preview-read",
                            t(if m.counts.visited.is_some() {
                                "title-resume"
                            } else {
                                "title-read"
                            }),
                        )
                        .primary()
                        .glyph(&icons::PLAY)
                        .on(move |ui, _| {
                            ui.with::<LibraryScreen, _>(|s, _| s.preview.close());
                            act::resume(ui, id);
                        }),
                    )
                    .child(button("preview-more", t("more")).quiet().on(move |ui, tx| {
                        let at = tx.press_point().map_or((0., 0.), |e| (e.x, e.y));
                        ui.with::<LibraryScreen, _>(|s, _| s.preview.close());
                        act::menu(ui, vec![id], at, act::From::Anywhere);
                    })),
            );
        // A list row spans the shelf: neither side has room for a card.
        let (side, align) = if view == LibraryView::List {
            (Side::Bottom, Align::Center)
        } else {
            (Side::Right, Align::Start)
        };
        float(
            card.anchored_fit(anchor.clone(), side, align, 10.)
                .hover_delays(Duration::ZERO, LEAVE)
                .on_hover_change(|ui: &mut Ui, on, _| {
                    ui.with::<LibraryScreen, _>(|s, _| {
                        s.preview.held = on;
                        if !on {
                            s.preview.close();
                        }
                    });
                }),
        );
    }
}

/// Let a tile bring up its card.
pub fn watch(tile: El, id: MangaId, key: String) -> El {
    tile.hover_delays(REST, LEAVE)
        .on_hover_change(move |ui: &mut Ui, on, tx| {
            if tx.is_app_dragging() {
                return;
            }
            ui.with::<LibraryScreen, _>(|s, ui| {
                if on {
                    s.preview = Preview {
                        shown: Some((id, key.clone())),
                        held: false,
                    };
                    s.want_synopses(ui, vec![id]);
                } else if !s.preview.held
                    && s.preview
                        .shown
                        .as_ref()
                        .is_some_and(|(_, shown)| *shown == key)
                {
                    s.preview.close();
                }
            });
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::{MangaSummary, Motion, Paths};
    use sumiya_services::{App, lists::Shelf};

    #[test]
    fn a_list_preview_keeps_both_actions_inside_a_short_window() {
        let _turn = crate::speak("en");
        let dir = tempfile::tempdir().unwrap();
        let app = App::open(Paths::single(dir.path())).unwrap();
        app.change_settings(|s| {
            s.language = "en".into();
            s.library.view = LibraryView::List;
            s.appearance.text_scale = 160;
            s.appearance.hover_preview = true;
            s.appearance.motion = Motion::Reduced;
        });
        let mut ui = Ui::new(app.clone(), crate::Route::Library, true);
        ui.with::<LibraryScreen, _>(|s, ui| {
            let id = MangaId(1);
            let mut shelf = Shelf::default();
            shelf.titles.push(MangaSummary {
                id,
                title: "Long title ".repeat(10),
                genres: vec!["Adventure".into(), "Drama".into()],
                ..MangaSummary::default()
            });
            s.arrived(ui, shelf);
            s.synopses.insert(id, "Long synopsis ".repeat(80));
            s.preview.shown = Some((id, format!("title-{id}")));
        });
        let mut window = rune::Runtime::new(
            ui,
            crate::shell::view,
            (640., 480.),
            rune::Env::new(true, 1.),
        );
        window.frame(1. / 60.);
        let elements = window.elements();
        app.shutdown();
        let rect = |key: &str| {
            elements
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let [x, y, w, h] = rect("preview");
        for key in ["preview-read", "preview-more"] {
            let [left, top, width, height] = rect(key);
            assert!(width > 0. && height > 0.);
            assert!(left >= x && top >= y);
            assert!(left + width <= (x + w).min(640.));
            assert!(top + height <= (y + h).min(480.));
        }
    }
}
