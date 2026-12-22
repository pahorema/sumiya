//! Titles that look like the same work: compare them, then keep one, join them, or say
//! that they are different.
use super::tiles;
use crate::{
    Route, Ui,
    kit::*,
    overlay::{Dialog, dialog, dialog_scroll},
};
use sumiya_core::{Error, MangaId, MangaSummary, NoticeLevel};
use sumiya_i18n::{number, percent, relative, t, t_args};
use sumiya_library::DuplicateReason;

struct Twins {
    titles: Vec<MangaSummary>,
    reason: DuplicateReason,
    confidence: f32,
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
/// A decision about a group: it leaves the list at once.
fn settle(ui: &mut Ui, i: usize) -> Vec<MangaId> {
    let Some(Duplicates {
        found: Some(Ok(list)),
    }) = ui.overlays().dialog_mut::<Duplicates>()
    else {
        return Vec::new();
    };
    if i >= list.len() {
        return Vec::new();
    }
    list.remove(i).titles.iter().map(|m| m.id).collect()
}

impl Dialog for Duplicates {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let content = match &self.found {
            None => row().w_full().h(180.).center().child(spinner(26., c.ink3)),
            Some(Err(e)) => label(sumiya_i18n::error(e), body(13.5, 450.).lh(20.), c.ink2)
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
                        body(13., 450.).lh(19.),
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
                                .on(move |ui, _| keep(ui, i, id))
                                .self_start()
                                .ml(-13.),
                        ),
                )
        }));
    col()
        .key(format!("twins-{}", g.titles.first().map_or(0, |m| m.id.0)))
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
                        .on(move |ui, _| join(ui, i)),
                )
                .child(
                    button(format!("twins-part-{i}"), t("library-duplicates-ignore"))
                        .quiet()
                        .on(move |ui, _| part(ui, i)),
                ),
        )
        .child(books)
}
/// Editions of one work: each stays in the library, and every page leads to the others.
fn join(ui: &mut Ui, i: usize) {
    let ids = settle(ui, i);
    let app = ui.app.clone();
    ui.act(
        async move {
            app.query(move |library| library.group_editions(&ids, true))
                .await
        },
        |ui, _, _| {
            ui.overlays()
                .toast(NoticeLevel::Success, t("notice-editions-joined"));
        },
    );
}
fn part(ui: &mut Ui, i: usize) {
    let ids = settle(ui, i);
    let app = ui.app.clone();
    ui.act(
        async move {
            app.query(move |library| ids.iter().try_for_each(|id| library.separate_edition(*id)))
                .await
        },
        |_, (), _| {},
    );
}
/// Keep one: what was read of the others goes over to it, and they leave the library.
fn keep(ui: &mut Ui, i: usize, id: MangaId) {
    let others: Vec<MangaId> = settle(ui, i)
        .into_iter()
        .filter(|other| *other != id)
        .collect();
    let app = ui.app.clone();
    let count = others.len();
    ui.act(
        async move {
            app.query(move |library| {
                library.group_editions(
                    &others.iter().copied().chain([id]).collect::<Vec<_>>(),
                    true,
                )?;
                for other in &others {
                    library.migrate(*other, id)?;
                }
                library.set_favorite(&[id], true)?;
                library.prefer_edition(id)
            })
            .await
        },
        move |ui, (), _| {
            ui.overlays().toast(
                NoticeLevel::Success,
                t_args("notice-editions-kept", &[("count", &count.to_string())]),
            );
        },
    );
}
