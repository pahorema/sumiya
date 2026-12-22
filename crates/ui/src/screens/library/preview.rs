//! The card that comes up when the pointer rests on a cover: what the title is about,
//! and the two things one would open it for.
use super::{LibraryScreen, act, tiles};
use crate::{Ui, kit::*};
use std::time::Duration;
use sumiya_core::{MangaId, Publication, ReadingState};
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
        if ui.window().overlays.busy() || screen.selection.is_active() {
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
        let mut card = col()
            .key("preview")
            .role("tooltip")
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
            .child(
                label(m.title.clone(), display(19., 620.), c.ink)
                    .w_full()
                    .wrap()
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
            card = card.child(
                label(facts.join("  ·  "), body(12., 450.), c.ink3)
                    .w_full()
                    .wrap(),
            );
        }
        if let Some(text) = screen.synopses.get(&id).filter(|s| !s.trim().is_empty()) {
            card = card.child(
                label(
                    text.trim().to_owned(),
                    body(12.5, 440.).lh((18.5 * frame().text).round()),
                    c.ink2,
                )
                .w_full()
                .wrap()
                .max_lines(7),
            );
        }
        if !m.genres.is_empty() {
            card = card.child(
                row()
                    .w_full()
                    .gaps(5., 5.)
                    .flex_wrap()
                    .children(m.genres.iter().take(6).map(|g| tag(g.clone()))),
            );
        }
        card = card.child(tiles::progress(m)).child(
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
        float(
            card.anchored_fit(anchor.clone(), Side::Right, Align::Start, 10.)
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
            let key = key.clone();
            ui.with::<LibraryScreen, _>(|s, ui| {
                if on {
                    s.preview = Preview {
                        shown: Some((id, key)),
                        held: false,
                    };
                    s.want_synopses(ui, vec![id]);
                } else if !s.preview.held
                    && s.preview
                        .shown
                        .as_ref()
                        .is_some_and(|(shown, _)| *shown == id)
                {
                    s.preview.close();
                }
            });
        })
}
