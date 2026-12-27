//! Titles the last updates could not look at, and why.
use super::{UpdatesScreen, act, feed};
use crate::{
    Route, Ui,
    kit::*,
    overlay::{Dialog, dialog, dialog_scroll},
};
use sumiya_i18n::{t, t_args};
use sumiya_library::UpdateScope;
use sumiya_services::feed::Problem;

struct Problems(Vec<Problem>);

pub fn open(ui: &mut Ui) {
    let list = ui
        .screen::<UpdatesScreen>()
        .and_then(|s| s.overview.last.as_ref())
        .map(|l| l.problems.clone());
    if let Some(list) = list.filter(|l| !l.is_empty()) {
        ui.overlays().show(Problems(list));
    }
}

impl Dialog for Problems {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        // The same reason for many titles is told once.
        let mut groups: Vec<(String, Vec<&Problem>)> = Vec::new();
        for one in &self.0 {
            let why = one.text();
            match groups.iter_mut().find(|(text, _)| *text == why) {
                Some((_, list)) => list.push(one),
                None => groups.push((why, vec![one])),
            }
        }
        let mut list = col().w_full().gap(18.);
        for (i, (why, titles)) in groups.into_iter().enumerate() {
            let mut block = col().key(format!("reason-{i}")).w_full().child(
                row()
                    .w_full()
                    .gap(10.)
                    .items_start()
                    .pb(6.)
                    .child(icon(&icons::WARNING, 16.).color(c.danger).mt(2.))
                    .child(
                        label(why, body(13., 560.).lh((19. * frame().text).round()), c.ink)
                            .grow(1.)
                            .shrink()
                            .wrap(),
                    ),
            );
            for one in titles {
                let id = one.manga;
                block = block.child(
                    row()
                        .key(format!("problem-{id}"))
                        .role("link")
                        .label(one.title.clone())
                        .focusable(true)
                        .w_full()
                        .min_h((32. * frame().text).round())
                        .pl(26.)
                        .pr(8.)
                        .center_y()
                        .radius(3.)
                        .hover(c.hover)
                        .cursor(Cursor::Pointer)
                        .child(
                            label(one.title.clone(), body(13., 480.), c.ink2)
                                .truncate()
                                .grow(1.)
                                .shrink(),
                        )
                        .child(chevron())
                        .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                            ui.overlays().close_dialog();
                            feed::open(ui, tx, Route::Manga(id));
                        }),
                );
            }
            list = list.child(block);
        }
        let ids: Vec<_> = self.0.iter().map(|p| p.manga).collect();
        dialog(
            "problems",
            t("updates-errors"),
            560.,
            col()
                .w_full()
                .shrink()
                .gap(12.)
                .child(
                    label(
                        t_args(
                            "updates-problems-explain",
                            &[("count", &self.0.len().to_string())],
                        ),
                        body(13., 450.).lh((19. * frame().text).round()),
                        c.ink3,
                    )
                    .w_full()
                    .wrap(),
                )
                .child(dialog_scroll("problems-list", list)),
            vec![
                button("dismiss", t("close")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                button("problems-retry", t("retry"))
                    .glyph(&icons::REFRESH)
                    .on(move |ui, _| {
                        ui.overlays().close_dialog();
                        act::update(ui, UpdateScope::Titles(ids.clone()));
                    }),
            ],
        )
    }
}
