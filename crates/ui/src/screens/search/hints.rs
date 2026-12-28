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
    /// The pointer is on the list, so losing the focus does not close it.
    held: bool,
    asking: CancellationToken,
    history: CancellationToken,
    pub recent: Vec<String>,
    titles: Vec<sumiya_core::MangaSummary>,
}
impl Hints {
    pub fn close(&mut self) {
        self.asking.cancel();
        self.held = false;
        self.at = None;
        self.list.clear();
    }
    pub fn is_open(&self) -> bool {
        !self.list.is_empty()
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
        Some(self.list.get(self.at?)?.text.clone())
    }
    pub fn ask(&mut self, ui: &Ui, ctx: &Ctx, text: &str) {
        self.close();
        if text.is_empty() {
            return;
        }
        self.asking = ctx.scope.child_token();
        let request = self.asking.clone();
        let (app, page, text) = (ui.app.clone(), ctx.page, text.to_owned());
        ui.work(
            &self.asking,
            async move {
                app.query(move |library| library.search_hints(&text, MOST))
                    .await
            },
            move |ui, found, _| {
                ui.with_page::<SearchScreen, _>(page, |s, ui| {
                    if let Ok(mut found) = found {
                        if !show_history(ui) {
                            found.retain(|hint| !hint.past);
                        }
                        s.hints.accept(&request, found);
                    }
                });
            },
        );
    }
    fn accept(&mut self, request: &CancellationToken, found: Vec<SearchHint>) {
        // A reply already on the desk can outlive a keystroke, Escape or a blur.
        if !request.is_cancelled() {
            self.list = found;
        }
    }
    pub fn recent(&mut self, ui: &Ui, ctx: &Ctx) {
        self.history.cancel();
        self.history = ctx.scope.child_token();
        let request = self.history.clone();
        let (app, page) = (ui.app.clone(), ctx.page);
        let recent = show_history(ui);
        let titles = is_mobile() && !ui.settings().privacy.incognito;
        if !recent && !titles {
            self.recent.clear();
            self.titles.clear();
            return;
        }
        ui.work(
            &self.history,
            async move {
                app.query(move |library| {
                    let recent = if recent {
                        library.recent_searches(12)?
                    } else {
                        Vec::new()
                    };
                    let titles = if titles {
                        library
                            .continue_reading(6)?
                            .into_iter()
                            .map(|(m, _)| m)
                            .collect()
                    } else {
                        Vec::new()
                    };
                    Ok((recent, titles))
                })
                .await
            },
            move |ui, found, _| {
                if !request.is_cancelled() {
                    match found {
                        Ok((recent, titles)) => {
                            ui.with_page::<SearchScreen, _>(page, |s, _| {
                                s.hints.recent = recent;
                                s.hints.titles = titles;
                            });
                        }
                        Err(e) => ui.report(&e),
                    }
                }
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
                .h((34. * frame().text).round().max(touch(0., 48.)))
                .press(c.press)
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
                    screen(ui, |s, ui| s.search_for(ui, &text));
                })
        });
        let mut panel = col()
            .key("search-hints")
            .role("listbox")
            .label(t("search-suggestions"));
        if frame().mobile {
            panel = panel
                .w((room() - 32.).min(640.))
                .max_h((frame().h * 0.45).max(48.))
                .scroll(Default::default());
        } else {
            panel = panel.min_w(320.).max_w(640.);
        }
        float(
            panel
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
fn show_history(ui: &Ui) -> bool {
    !is_mobile() || (!ui.settings().privacy.incognito && ui.settings().privacy.search_history)
}

impl SearchScreen {
    pub(super) fn search_for(&mut self, ui: &mut Ui, text: &str) {
        self.field = TextEdit::new(text);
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
        let mut page = col().w_full().max_w(760.).pt(10.).gap(22.);
        if !self.hints.titles.is_empty() && !ui.settings().privacy.incognito {
            let mut list = col()
                .key("recent-titles")
                .w_full()
                .child(section(t("jump-recent"), None));
            for m in &self.hints.titles {
                let id = m.id;
                list = list.child(
                    line(format!("recent-title-{id}"))
                        .role("link")
                        .label(m.title.clone())
                        .min_h(62.)
                        .child(cover(
                            ui.covers.get(id, m.cover_revision, 34.),
                            &m.title,
                            34.,
                            50.,
                        ))
                        .child(
                            words(m.title.clone(), m.author.clone().unwrap_or_default()).min_w(0.),
                        )
                        .child(chevron())
                        .on_press(move |ui: &mut Ui| ui.go(crate::Route::Manga(id))),
                );
            }
            page = page.child(list);
        } else if !frame().mobile || !show_history(ui) || self.hints.recent.is_empty() {
            page = page.child(
                label(
                    intro,
                    body(14.5, 450.).lh((22. * frame().text).round()),
                    c.ink2,
                )
                .w_full()
                .wrap(),
            );
        }
        if !self.hints.recent.is_empty() && show_history(ui) {
            let clear = button("recent-clear", t("search-recent-clear"))
                .quiet()
                .on(|ui, _| forget(ui, None));
            let mut list = col().w_full();
            for (i, text) in self.hints.recent.iter().enumerate() {
                let (again, gone) = (text.clone(), text.clone());
                let key = format!("recent-{i}");
                list = list.child(
                    line(key.clone())
                        .min_h((42. * frame().text).round().max(touch(0., 48.)))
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
                            screen(ui, |s, ui| s.search_for(ui, &again));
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
    let (app, page) = (ui.app.clone(), ui.page().key);
    ui.act(
        async move {
            app.query(move |library| library.forget_searches(one.as_deref()))
                .await
        },
        move |ui, (), _| {
            ui.with_page::<SearchScreen, _>(page, |s, ui| s.hints.recent(ui, &s.ctx));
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

    #[test]
    fn editing_or_dismissing_rejects_an_already_queued_hint() {
        let hint = |text: &str| SearchHint {
            text: text.into(),
            past: true,
        };
        let mut h = Hints::default();
        let first = h.asking.clone();
        h.accept(&first, vec![hint("one")]);
        h.step(1);
        h.close();
        assert_eq!(h.chosen(), None);
        h.asking = CancellationToken::new();
        let second = h.asking.clone();
        h.accept(&second, vec![hint("two")]);
        h.accept(&first, vec![hint("one")]);
        h.step(1);
        assert_eq!(h.chosen().as_deref(), Some("two"));
        h.close();
        h.accept(&second, vec![hint("two")]);
        assert!(!h.is_open());
    }
}
