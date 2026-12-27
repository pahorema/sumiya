//! Titles that look like the same work: compare them, then keep one, join them, or say
//! that they are different.
use super::tiles;
use crate::{
    Route, Ui,
    kit::*,
    overlay::{Dialog, dialog, dialog_scroll},
};
use sumiya_core::{CancellationToken, Error, MangaId, MangaSummary, NoticeLevel};
use sumiya_i18n::{number, percent, relative, t, t_args};
use sumiya_library::DuplicateReason;

struct Twins {
    titles: Vec<MangaSummary>,
    reason: DuplicateReason,
    confidence: f32,
    busy: bool,
}
#[derive(Default)]
pub struct Duplicates {
    found: Option<Result<Vec<Twins>, Error>>,
}

pub fn open(ui: &mut Ui) {
    ui.overlays().show(Duplicates::default());
    load(ui);
}
fn load(ui: &mut Ui) {
    let app = ui.app.clone();
    let scope = ui.page().scope.clone();
    let work = async move {
        app.query(|library| {
            let groups = library.find_duplicates()?;
            groups
                .into_iter()
                .map(|g| {
                    Ok(Twins {
                        titles: library.summaries_of(&g.titles)?,
                        reason: g.reason,
                        confidence: g.confidence,
                        busy: false,
                    })
                })
                .collect::<sumiya_core::Result<Vec<Twins>>>()
        })
        .await
    };
    ui.work(&scope, work, |ui, found, _| {
        if let Some(d) = ui.overlays().dialog_mut::<Duplicates>() {
            d.found = Some(found);
        }
    });
}
#[derive(Clone, Copy)]
enum Decision {
    Join,
    Part,
    Keep(MangaId),
}

impl Dialog for Duplicates {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let content = match &self.found {
            None => row().w_full().h(180.).center().child(spinner(26., c.ink3)),
            Some(Err(e)) => label(
                sumiya_i18n::error(e),
                body(13.5, 450.).lh((20. * frame().text).round()),
                c.ink2,
            )
            .w_full()
            .wrap()
            .py(30.),
            Some(Ok(list)) if list.is_empty() => {
                label(t("library-duplicates-none"), body(14., 480.), c.ink2)
                    .w_full()
                    .wrap()
                    .py(30.)
            }
            Some(Ok(list)) => dialog_scroll(
                "duplicates-list",
                col().w_full().children(
                    list.iter()
                        .take(200)
                        .enumerate()
                        .map(|(i, g)| group_of(ui, i, g)),
                ),
            ),
        };
        dialog(
            "duplicates",
            t("library-duplicates"),
            820.,
            col()
                .w_full()
                .gap(12.)
                .shrink()
                .min_h(0.)
                .child(
                    label(
                        t("library-duplicates-explain"),
                        body(13., 450.).lh((19. * frame().text).round()),
                        c.ink3,
                    )
                    .w_full()
                    .wrap(),
                )
                .child(content),
            vec![button("dismiss", t("close")).on(|ui, _| {
                ui.dismiss();
            })],
        )
    }
}

fn group_of(ui: &Ui, i: usize, g: &Twins) -> El {
    let Some(first) = g.titles.first().map(|m| m.id) else {
        return el();
    };
    let c = p();
    let reason = match g.reason {
        DuplicateReason::SameTitle => "duplicate-same-title",
        DuplicateReason::SameAlias => "duplicate-same-alias",
        DuplicateReason::SimilarTitle => "duplicate-similar-title",
    };
    let best = g.titles.iter().map(|m| m.counts.total).max().unwrap_or(0);
    let books = row()
        .w_full()
        .gaps(18., 18.)
        .flex_wrap()
        .children(g.titles.iter().map(|m| {
            let id = m.id;
            let fact = |name: Cow<'static, str>, value: String, strong: bool| {
                row()
                    .w_full()
                    .gap(8.)
                    .child(
                        label(name, body(12., 450.), c.ink3)
                            .grow(1.)
                            .shrink()
                            .truncate(),
                    )
                    .child(
                        label(
                            value,
                            body(12., if strong { 640. } else { 500. }),
                            if strong { c.ink } else { c.ink2 },
                        )
                        .nowrap(),
                    )
            };
            row()
                .key(format!("twin-{id}"))
                .w(360.)
                .max_w_full()
                .gap(14.)
                .items_start()
                .child(
                    el().key(format!("twin-open-{id}"))
                        .role("link")
                        .label(m.title.clone())
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .child(tiles::art(ui, m, 76., 114.))
                        .on_press(move |ui: &mut Ui| ui.open_tab(Route::Manga(id), false)),
                )
                .child(
                    col()
                        .grow(1.)
                        .shrink()
                        .min_w(0.)
                        .gap(4.)
                        .child(
                            label(m.title.clone(), body(13.5, 600.), c.ink)
                                .w_full()
                                .wrap()
                                .max_lines(2),
                        )
                        .child(
                            label(tiles::source(m), body(12., 500.), c.ink2)
                                .w_full()
                                .truncate(),
                        )
                        .child(fact(
                            t("chapters"),
                            number(f64::from(m.counts.total)),
                            m.counts.total == best,
                        ))
                        .child(fact(
                            t("duplicate-read"),
                            number(f64::from(m.counts.read())),
                            m.counts.read() > 0,
                        ))
                        .child(fact(
                            t("sort-updated"),
                            m.counts.latest.map_or_else(|| "–".into(), relative),
                            false,
                        ))
                        .child(
                            button(format!("twin-keep-{id}"), t("duplicate-keep"))
                                .quiet()
                                .disabled(g.busy)
                                .on(move |ui, _| settle(ui, first, Decision::Keep(id)))
                                .self_start()
                                .ml(-13.),
                        ),
                )
        }));
    col()
        .key(format!("twins-{first}"))
        .w_full()
        .py(16.)
        .gap(14.)
        .border_sides([1., 0., 0., 0.], c.line)
        .child(
            row()
                .w_full()
                .gaps(8., 8.)
                .center_y()
                .flex_wrap()
                .child(label(t(reason), body(12.5, 560.), c.ink2).grow(1.).shrink())
                .child(label(percent(g.confidence), figures(13., 560.), c.ink3))
                .child(
                    button(format!("twins-join-{i}"), t("duplicate-join"))
                        .glyph(&icons::MERGE)
                        .disabled(g.busy)
                        .on(move |ui, _| settle(ui, first, Decision::Join)),
                )
                .child(
                    button(format!("twins-part-{i}"), t("library-duplicates-ignore"))
                        .quiet()
                        .disabled(g.busy)
                        .on(move |ui, _| settle(ui, first, Decision::Part)),
                ),
        )
        .child(books)
}
/// Other groups can be settled while this one is being written.
fn settle(ui: &mut Ui, first: MangaId, decision: Decision) {
    let Some(Duplicates {
        found: Some(Ok(list)),
    }) = ui.overlays().dialog_mut::<Duplicates>()
    else {
        return;
    };
    let same = move |g: &Twins| g.titles.first().is_some_and(|m| m.id == first);
    let Some(group) = list.iter_mut().find(|g| same(g) && !g.busy) else {
        return;
    };
    group.busy = true;
    let ids: Vec<_> = group.titles.iter().map(|m| m.id).collect();
    let count = ids.len() - 1;
    let app = ui.app.clone();
    ui.work(
        &CancellationToken::new(),
        async move {
            app.query(move |library| match decision {
                Decision::Join => library.group_editions(&ids, true).map(|_| ()),
                Decision::Part => ids.iter().try_for_each(|id| library.separate_edition(*id)),
                Decision::Keep(id) => {
                    let mut editions = ids;
                    editions.retain(|other| *other != id);
                    editions.push(id);
                    library.group_editions(&editions, true)?;
                    for other in &editions[..count] {
                        library.migrate(*other, id)?;
                    }
                    library.set_favorite(&[id], true)?;
                    library.prefer_edition(id)
                }
            })
            .await
        },
        move |ui, result, _| {
            if let Some(Duplicates {
                found: Some(Ok(list)),
            }) = ui.overlays().dialog_mut::<Duplicates>()
                && let Some(at) = list.iter().position(|g| g.busy && same(g))
            {
                if result.is_ok() {
                    list.remove(at);
                } else {
                    list[at].busy = false;
                }
            }
            if let Err(e) = result {
                return ui.report(&e);
            }
            match decision {
                Decision::Join => ui
                    .overlays()
                    .toast(NoticeLevel::Success, t("notice-editions-joined")),
                Decision::Keep(_) => ui.overlays().toast(
                    NoticeLevel::Success,
                    t_args("notice-editions-kept", &[("count", &count.to_string())]),
                ),
                Decision::Part => {}
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::testing::{book, until};

    #[test]
    fn a_group_is_still_available_after_keeping_one_edition_fails() {
        crate::test_window(Route::Library, |window| {
            let app = window.state.app.clone();
            let keep = book(&app, "Spring");
            let other = book(&app, "Winter");
            let library = app.library();
            let titles = library.summaries_of(&[keep, other]).unwrap();
            library.set_favorite(&[other], false).unwrap();
            window.state.overlays().show(Duplicates {
                found: Some(Ok(vec![Twins {
                    titles,
                    reason: DuplicateReason::SameTitle,
                    confidence: 1.,
                    busy: false,
                }])),
            });
            settle(&mut window.state, keep, Decision::Keep(keep));
            until(window, "ready to decide", |w| {
                let d = w.state.window().overlays.dialog::<Duplicates>().unwrap();
                let list = d.found.as_ref().unwrap().as_ref().unwrap();
                assert_eq!(list.len(), 1);
                !list[0].busy
            });
            library.set_favorite(&[other], true).unwrap();
            settle(&mut window.state, keep, Decision::Keep(keep));
            until(window, "kept", |w| {
                let d = w.state.window().overlays.dialog::<Duplicates>().unwrap();
                d.found.as_ref().unwrap().as_ref().unwrap().is_empty()
            });
            assert!(!library.manga(other).unwrap().favorite);
        });
    }
}
