//! Going on with a title from another source: what would move over, before it does.
use crate::{
    Route, Ui,
    kit::*,
    overlay::{Dialog, dialog, dialog_scroll},
    screens::library::tiles,
};
use sumiya_core::{CancellationToken, Ctl, Error, MangaId, MangaSummary, NoticeLevel, Priority};
use sumiya_i18n::{language_name, t, t_args};

/// What moving to the chosen edition would do.
struct Outlook {
    matched: u32,
    /// Names of chapters read here that the other side does not have.
    left: Vec<String>,
}
pub struct Migrate {
    from: MangaId,
    title: String,
    editions: Vec<MangaSummary>,
    chosen: Option<MangaId>,
    outlook: Option<Result<Outlook, Error>>,
    moving: bool,
}

pub fn open(ui: &mut Ui, from: MangaId) {
    start(ui, from, None);
}
pub fn to(ui: &mut Ui, from: MangaId, to: MangaId) {
    start(ui, from, Some(to));
}
fn start(ui: &mut Ui, from: MangaId, to: Option<MangaId>) {
    let app = ui.app.clone();
    ui.act(
        async move { app.query(move |library| library.get(from)).await },
        move |ui, details, _| {
            ui.overlays().show(Migrate {
                from,
                title: details.manga.title,
                editions: details.editions,
                chosen: None,
                outlook: None,
                moving: false,
            });
            if let Some(to) = to {
                choose(ui, to);
            }
        },
    );
}
fn choose(ui: &mut Ui, to: MangaId) {
    let Some(d) = ui.overlays().dialog_mut::<Migrate>() else {
        return;
    };
    if d.moving {
        return;
    }
    d.chosen = Some(to);
    d.outlook = None;
    let from = d.from;
    let app = ui.app.clone();
    let scope = ui.page().scope.clone();
    let ctl = Ctl::new(Priority::Visible).cancel_with(scope.clone());
    let work = async move {
        // Found in a search but never opened: its chapters are not known yet.
        let empty = app
            .query(move |library| Ok(library.manga(to)?.refreshed.is_none()))
            .await?;
        if empty {
            app.refresh_title(to, &ctl).await?;
        }
        app.query(move |library| {
            let found = library.preview_migration(from, to)?;
            let left = found
                .left_behind
                .iter()
                .map(|id| Ok(super::name_of(&library.chapter(*id)?)));
            Ok(Outlook {
                matched: found.matched,
                left: left.collect::<sumiya_core::Result<_>>()?,
            })
        })
        .await
    };
    ui.work(&scope, work, move |ui, result, _| {
        if let Some(d) = ui.overlays().dialog_mut::<Migrate>()
            && d.chosen == Some(to)
        {
            d.outlook = Some(result);
        }
    });
}
fn go(ui: &mut Ui) {
    let Some(d) = ui.overlays().dialog_mut::<Migrate>() else {
        return;
    };
    let (from, Some(to)) = (d.from, d.chosen) else {
        return;
    };
    if d.moving {
        return;
    }
    d.moving = true;
    let name = d
        .editions
        .iter()
        .find(|m| m.id == to)
        .map(tiles::source)
        .unwrap_or_default();
    let app = ui.app.clone();
    ui.work(
        &CancellationToken::new(),
        async move { app.query(move |library| library.migrate(from, to)).await },
        move |ui, result, _| {
            let open = ui
                .overlays()
                .dialog_mut::<Migrate>()
                .filter(|d| d.moving && d.from == from && d.chosen == Some(to));
            if let Err(e) = result {
                if let Some(d) = open {
                    d.moving = false;
                }
                return ui.report(&e);
            }
            if open.is_some() {
                ui.overlays().close_dialog();
            }
            ui.overlays().toast(
                NoticeLevel::Success,
                t_args("title-migrated", &[("source", &name)]),
            );
            if *ui.route() == Route::Manga(from) {
                ui.replace(Route::Manga(to));
            }
        },
    );
}

impl Dialog for Migrate {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let mut list = col().w_full().gap(4.);
        for m in &self.editions {
            let id = m.id;
            let on = self.chosen == Some(id);
            let mut facts = Vec::new();
            facts.extend(m.language.as_deref().map(language_name));
            if m.counts.total > 0 {
                facts.push(t_args(
                    "chapters-count",
                    &[("count", &m.counts.total.to_string())],
                ));
            }
            list = list.child(
                row()
                    .key(format!("migrate-{id}"))
                    .role("radio")
                    .label(tiles::source(m))
                    .checked(on)
                    .focusable(true)
                    .w_full()
                    .h(66.)
                    .px(10.)
                    .gap(13.)
                    .center_y()
                    .radius(4.)
                    .fill(if on {
                        c.accent_soft
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(c.hover)
                    .cursor(Cursor::Pointer)
                    .child(tiles::art(ui, m, 34., 51.))
                    .child(words(tiles::source(m), facts.join("  ·  ")))
                    .child(if on {
                        icon(&icons::CHECK, 17.).color(c.accent_ink)
                    } else {
                        el().size(17., 17.)
                    })
                    .on_press(move |ui: &mut Ui| choose(ui, id)),
            );
        }
        let mut content = col().w_full().shrink().min_h(0.).gap(14.);
        let none = self.editions.is_empty();
        if none {
            content = content.child(
                label(
                    t("migrate-none"),
                    body(13.5, 450.).lh((20. * frame().text).round()),
                    c.ink2,
                )
                .w_full()
                .wrap(),
            );
        } else {
            content = content
                .child(
                    label(
                        t("title-migrate-keeps"),
                        body(13., 450.).lh((19. * frame().text).round()),
                        c.ink2,
                    )
                    .w_full()
                    .wrap(),
                )
                .child(dialog_scroll("migrate-list", list).max_h(280.));
        }
        if self.chosen.is_some() {
            content = content.child(match &self.outlook {
                None => row()
                    .h(44.)
                    .gap(10.)
                    .center_y()
                    .child(spinner(18., c.ink3))
                    .child(label(t("migrate-comparing"), body(13., 480.), c.ink3)),
                Some(Err(e)) => row()
                    .w_full()
                    .gap(10.)
                    .items_start()
                    .child(icon(&icons::WARNING, 16.).color(c.danger))
                    .child(
                        label(
                            sumiya_i18n::error(e),
                            body(13., 480.).lh((19. * frame().text).round()),
                            c.ink,
                        )
                        .grow(1.)
                        .shrink()
                        .wrap(),
                    ),
                Some(Ok(look)) => {
                    let mut told = col().w_full().gap(6.).child(
                        row()
                            .gap(9.)
                            .center_y()
                            .child(icon(&icons::CHECK, 15.).color(c.success))
                            .child(label(
                                t_args("migrate-matched", &[("count", &look.matched.to_string())]),
                                body(13., 560.),
                                c.ink,
                            )),
                    );
                    if !look.left.is_empty() {
                        let mut names = look
                            .left
                            .iter()
                            .take(6)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ");
                        if look.left.len() > 6 {
                            names.push('…');
                        }
                        told = told
                            .child(
                                row()
                                    .gap(9.)
                                    .center_y()
                                    .child(icon(&icons::WARNING, 15.).color(c.accent_ink))
                                    .child(label(
                                        t_args(
                                            "migrate-left",
                                            &[("count", &look.left.len().to_string())],
                                        ),
                                        body(13., 560.),
                                        c.ink,
                                    )),
                            )
                            .child(
                                label(
                                    names,
                                    body(12., 440.).lh((17. * frame().text).round()),
                                    c.ink3,
                                )
                                .w_full()
                                .wrap()
                                .pl(24.)
                                .max_lines(3),
                            );
                    }
                    told
                }
            });
        }
        let ready = matches!(self.outlook, Some(Ok(_))) && !self.moving;
        let name = self.title.clone();
        let find = button("migrate-search", t("title-editions-find"))
            .tone(if none { Tone::Primary } else { Tone::Quiet })
            .glyph(&icons::SEARCH)
            .on(move |ui, _| {
                ui.overlays().close_dialog();
                ui.go(Route::Search(name.clone()));
            });
        let leave = button("dismiss", t("cancel")).quiet().on(|ui, _| {
            ui.dismiss();
        });
        let actions = if none {
            vec![leave, find]
        } else {
            let confirm = button("confirm", t("title-migrate-do"))
                .primary()
                .busy(self.moving)
                .disabled(!ready);
            vec![find, leave, confirm.on(|ui, _| go(ui))]
        };
        dialog("migrate", t("title-migrate"), 520., content, actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::testing::{book, until};

    #[test]
    fn a_failed_move_can_be_tried_again_without_selecting_the_edition_again() {
        crate::test_window(Route::Library, |window| {
            let app = window.state.app.clone();
            let from = book(&app, "Spring");
            let to = book(&app, "Autumn");
            let library = app.library();
            library.set_favorite(&[from], false).unwrap();
            window.state.overlays().show(Migrate {
                from,
                title: "Spring".into(),
                editions: library.summaries_of(&[to]).unwrap(),
                chosen: Some(to),
                outlook: Some(Ok(Outlook {
                    matched: 0,
                    left: Vec::new(),
                })),
                moving: false,
            });
            go(&mut window.state);
            until(window, "ready to try again", |w| {
                w.state
                    .window()
                    .overlays
                    .dialog::<Migrate>()
                    .is_some_and(|d| !d.moving)
            });
            library.set_favorite(&[from], true).unwrap();
            go(&mut window.state);
            until(window, "moved", |w| !w.state.window().overlays.has_dialog());
            assert!(!library.manga(from).unwrap().favorite);
        });
    }
}
