//! What to offer while a search is typed: earlier searches and titles of the library.
use super::{FIELD, SearchScreen, screen};
use crate::{Ui, kit::*, screens::Ctx};
use rune::TextEdit;
use sumiya_core::CancellationToken;
use sumiya_i18n::t;
use sumiya_library::SearchHint;

const MOST: usize = 6;

#[derive(Default)]
pub struct Hints {
    list: Vec<SearchHint>,
    /// The one the arrows are on.
    at: Option<usize>,
    open: bool,
    /// The pointer is on the list, so losing the focus does not close it.
    held: bool,
    asking: CancellationToken,
    pub recent: Vec<String>,
}
impl Hints {
    pub fn close(&mut self) {
        self.open = false;
        self.at = None;
        self.asking.cancel();
    }
    pub fn is_open(&self) -> bool {
        self.open && !self.list.is_empty()
    }
    /// Move the mark among the hints. False when there are none on show.
    pub fn step(&mut self, by: isize) -> bool {
        if !self.is_open() {
            return false;
        }
        let n = self.list.len() as isize;
        self.at = match self.at {
            None if by > 0 => Some(0),
            None => Some(n as usize - 1),
            // Past either end is the text itself.
            Some(i) => usize::try_from(i as isize + by)
                .ok()
                .filter(|i| *i < n as usize),
        };
        true
    }
    pub fn chosen(&self) -> Option<String> {
        self.is_open().then_some(())?;
        Some(self.list.get(self.at?)?.text.clone())
    }
    pub fn ask(&mut self, ui: &Ui, ctx: &Ctx, text: &str) {
        self.asking.cancel();
        self.at = None;
        if text.is_empty() {
            self.list.clear();
            self.open = false;
            return;
        }
        self.asking = ctx.scope.child_token();
        let (app, page, text) = (ui.app.clone(), ctx.page, text.to_owned());
        ui.work(
            &self.asking,
            async move {
                app.query(move |library| library.search_hints(&text, MOST))
                    .await
            },
            move |ui, found, _| {
                ui.with_page::<SearchScreen, _>(page, |s, _| {
                    if let Ok(found) = found {
                        s.hints.list = found;
                        s.hints.open = true;
                    }
                });
            },
        );
    }
    pub fn recent(&self, ui: &Ui, ctx: &Ctx) {
        let (app, page) = (ui.app.clone(), ctx.page);
        ui.work(
            &ctx.scope,
            async move { app.query(|library| library.recent_searches(12)).await },
            move |ui, found, _| {
                ui.with_page::<SearchScreen, _>(page, |s, _| {
                    s.hints.recent = found.unwrap_or_default()
                });
            },
        );
    }

    /// The list under the field. It takes no focus: the field keeps it.
    pub fn show(&self) {
        if !self.is_open() {
            return;
        }
        let c = p();
        let list = self.list.iter().enumerate().map(|(i, h)| {
            let on = self.at == Some(i);
            let text = h.text.clone();
            row()
                .key(format!("hint-{i}"))
                .role("option")
                .label(h.text.clone())
                .checked(on)
                .w_full()
                .h((34. * frame().text).round())
                .px(9.)
                .gap(11.)
                .center_y()
                .radius(3.)
                .fill(if on { c.raised } else { Color::TRANSPARENT })
                .hover(c.hover)
                .cursor(Cursor::Pointer)
                .child(
                    icon(
                        if h.past {
                            &icons::HISTORY
                        } else {
                            &icons::LIBRARY
                        },
                        15.,
                    )
                    .color(c.ink3),
                )
                .child(
                    label(h.text.clone(), body(13.5, 500.), c.ink)
                        .grow(1.)
                        .shrink()
                        .truncate(),
                )
                .on_press(move |ui: &mut Ui| {
                    let text = text.clone();
                    screen(ui, |s, ui| s.search_for(ui, &text));
                })
        });
        float(
            col()
                .key("search-hints")
                .role("listbox")
                .label(t("search-suggestions"))
                .min_w(320.)
                .max_w(640.)
                .padding(4.)
                .radius(5.)
                .fill(c.surface)
                .border(1., c.line_strong)
                .shadow(2., 6., c.shadow)
                .shadow(16., 40., c.shadow)
                .children(list)
                .on_hover_change(|ui: &mut Ui, on, _| screen(ui, |s, _| s.hints.held = on))
                .anchored_fit(format!("{FIELD}-field"), Side::Bottom, Align::Start, 4.),
        );
    }
    pub fn left(&mut self) {
        if !self.held {
            self.close();
        }
    }
}
impl SearchScreen {
    pub(super) fn search_for(&mut self, ui: &mut Ui, text: &str) {
        self.field = TextEdit::new(text);
        self.hints.held = false;
        self.submit(ui);
    }
    /// What there is before anything is typed: the searches made lately.
    pub(super) fn before(&self, ui: &Ui) -> El {
        let c = p();
        let count = self.wanted_sources().count();
        let intro = if count > 0 {
            sumiya_i18n::t_args("search-intro", &[("count", &count.to_string())])
        } else {
            t("search-intro-library").into_owned()
        };
        let mut page = col().w_full().max_w(760.).pt(10.).gap(22.).child(
            label(
                intro,
                body(14.5, 450.).lh((22. * frame().text).round()),
                c.ink2,
            )
            .w_full()
            .wrap(),
        );
        if !self.hints.recent.is_empty() {
            let clear = button("recent-clear", t("clear"))
                .quiet()
                .on(|ui, _| forget(ui, None));
            let mut list = col().w_full();
            for (i, text) in self.hints.recent.iter().enumerate() {
                let (again, gone) = (text.clone(), text.clone());
                let key = format!("recent-{i}");
                list = list.child(
                    line(key.clone())
                        .min_h((42. * frame().text).round())
                        .role("button")
                        .label(text.clone())
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .child(icon(&icons::HISTORY, 16.).color(c.ink3))
                        .child(
                            label(text.clone(), body(14., 520.), c.ink)
                                .grow(1.)
                                .shrink()
                                .truncate(),
                        )
                        .child(reveal(
                            key,
                            [tool(
                                format!("recent-{i}-forget"),
                                &icons::CLOSE,
                                t("search-forget-one"),
                                move |ui, _| forget(ui, Some(gone.clone())),
                            )],
                        ))
                        .on_press(move |ui: &mut Ui| {
                            let text = again.clone();
                            screen(ui, |s, ui| s.search_for(ui, &text));
                        }),
                );
            }
            page = page.child(
                col()
                    .w_full()
                    .gap(6.)
                    .child(section(t("search-recent"), Some(clear)))
                    .child(list),
            );
        } else if ui.settings().privacy.incognito || !ui.settings().privacy.search_history {
            page = page.child(
                label(t("search-not-remembered"), body(13., 450.), c.ink3)
                    .w_full()
                    .wrap(),
            );
        }
        page
    }
}
fn forget(ui: &mut Ui, one: Option<String>) {
    let app = ui.app.clone();
    ui.act(
        async move {
            app.query(move |library| library.forget_searches(one.as_deref()))
                .await
        },
        |ui, (), _| {
            screen(ui, |s, ui| s.hints.recent(ui, &s.ctx));
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_walk_the_hints_and_come_back_to_the_text() {
        let hint = |text: &str| SearchHint {
            text: text.into(),
            past: true,
        };
        let mut h = Hints {
            list: vec![hint("a"), hint("b")],
            open: true,
            ..Hints::default()
        };
        assert_eq!(h.chosen(), None);
        assert!(h.step(1) && h.chosen().as_deref() == Some("a"));
        assert!(h.step(1) && h.chosen().as_deref() == Some("b"));
        assert!(
            h.step(1) && h.chosen().is_none(),
            "after the last comes what was typed"
        );
        assert!(h.step(-1) && h.chosen().as_deref() == Some("b"));
        h.close();
        assert!(!h.step(1) && h.chosen().is_none());
    }
}
