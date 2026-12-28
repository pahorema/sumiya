//! A work of the public catalogue: enough to decide, and the way to where it can be read.
use super::DiscoverScreen;
use crate::{
    Route, Ui,
    kit::*,
    overlay::{Dialog, dialog_scroll, sheet_dialog},
    screens::library::tiles,
};
use sumiya_core::{CancellationToken, Ctl, Error, Priority, Publication, text::title_key};
use sumiya_i18n::{Named, t, t_args};
use sumiya_metadata::{Asked, Brief, Entry, Format, RelationKind};

pub struct Card {
    brief: Brief,
    entry: Option<Entry>,
    failed: Option<Error>,
    scope: CancellationToken,
}
pub fn open(ui: &mut Ui, brief: Brief) {
    let (id, scope) = (brief.id, CancellationToken::new());
    ui.overlays().show(Card {
        brief,
        entry: None,
        failed: None,
        scope: scope.clone(),
    });
    let app = ui.app.clone();
    let ctl = Ctl::new(Priority::Visible).cancel_with(scope.clone());
    // Pressing it is asking.
    ui.work(
        &scope,
        async move { app.catalogue().entry(id, Asked::ByReader, &ctl).await },
        move |ui, result, _| {
            let Some(d) = ui
                .overlays()
                .dialog_mut::<Card>()
                .filter(|d| d.brief.id == id)
            else {
                return;
            };
            match result {
                Ok(entry) => d.entry = Some(entry),
                Err(e) => d.failed = Some(e),
            }
        },
    );
}
/// The names worth searching for, the likeliest first, each once.
fn names(b: &Brief, entry: Option<&Entry>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let own = [&b.titles.english, &b.titles.romaji, &b.titles.native]
        .into_iter()
        .flatten();
    for name in own.chain(entry.into_iter().flat_map(|e| &e.synonyms)) {
        if !out.iter().any(|o| title_key(o) == title_key(name)) {
            out.push(name.clone());
        }
    }
    out.truncate(5);
    out
}
fn relation(kind: RelationKind) -> Cow<'static, str> {
    t(match kind {
        RelationKind::Prequel => "relation-prequel",
        RelationKind::Sequel => "relation-sequel",
        RelationKind::Parent => "relation-parent",
        RelationKind::SideStory => "relation-side-story",
        RelationKind::SpinOff => "relation-spin-off",
        RelationKind::Alternative => "relation-alternative",
        RelationKind::Adaptation => "relation-adaptation",
        RelationKind::Source => "relation-source",
        RelationKind::Compilation => "relation-compilation",
        RelationKind::Other => "relation-other",
    })
}
fn search(ui: &mut Ui, tx: &Tx, name: String) {
    if tx.mods().cmd {
        ui.open_tab(Route::Search(name), false);
    } else {
        ui.overlays().close_dialog();
        ui.go(Route::Search(name));
    }
}
impl Card {
    fn words(&self, ui: &Ui, title: &str, narrow: bool) -> El {
        let c = p();
        let b = &self.brief;
        let mut facts: Vec<String> = Vec::new();
        if b.publication != Publication::Unknown {
            facts.push(b.publication.name().into_owned());
        }
        facts.extend(b.year.map(|y| y.to_string()));
        facts.extend(
            self.entry
                .as_ref()
                .and_then(|e| e.chapters)
                .map(|n| t_args("chapters-count", &[("count", &n.to_string())])),
        );
        facts.extend(
            b.score
                .map(|s| t_args("discover-score", &[("score", &s.to_string())])),
        );
        let people = self
            .entry
            .as_ref()
            .map(|e| e.authors().join(", "))
            .filter(|p| !p.is_empty());
        let main = title.to_owned();
        col()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .gap(7.)
            .child(
                label(
                    title.to_owned(),
                    display(if narrow { 21. } else { 26. }, 640.),
                    c.ink,
                )
                .role("heading")
                .level(2)
                .w_full()
                .wrap()
                .max_lines(4),
            )
            .children(people.map(|p| {
                label(p, body(13.5, 540.), c.ink2)
                    .w_full()
                    .wrap()
                    .max_lines(2)
            }))
            .child(
                label(facts.join(" · "), body(12.5, 460.), c.ink3)
                    .w_full()
                    .wrap(),
            )
            .children(
                ui.screen::<DiscoverScreen>()
                    .filter(|s| s.is_own(b))
                    .map(|_| {
                        row()
                            .gap(6.)
                            .center_y()
                            .child(icon(&icons::CHECK, 14.).color(c.accent_ink))
                            .child(label(t("library-in"), body(12.5, 600.), c.accent_ink))
                    }),
            )
            .child(
                row().w_full().pt(8.).child(
                    button("confirm", t("discover-find-source"))
                        .primary()
                        .glyph(&icons::SEARCH)
                        .on(move |ui, tx| search(ui, tx, main.clone()))
                        .autofocus(),
                ),
            )
    }
    fn relations(e: &Entry) -> Option<El> {
        let c = p();
        // Only what can be read.
        let near: Vec<El> = e
            .relations
            .iter()
            .filter(|r| r.entry.format != Format::Animation && !r.entry.adult)
            .take(6)
            .map(|r| {
                let brief = r.entry.clone();
                line(format!("relation-{}", brief.id))
                    .min_h((42. * frame().text).round().max(touch(0., 48.)))
                    .press(c.press)
                    .role("button")
                    .label(format!("{}, {}", brief.titles.best(), relation(r.kind)))
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .child(
                        label(brief.titles.best().to_owned(), body(13., 560.), c.ink)
                            .grow(1.)
                            .shrink()
                            .truncate(),
                    )
                    .child(label(relation(r.kind), body(12.5, 460.), c.ink3).nowrap())
                    .child(chevron())
                    .on_press(move |ui: &mut Ui| {
                        ui.overlays().close_dialog();
                        open(ui, brief.clone());
                    })
            })
            .collect();
        (!near.is_empty()).then(|| {
            col()
                .w_full()
                .child(label(t("discover-relations"), display(16., 620.), c.ink))
                .children(near)
        })
    }
}
impl Dialog for Card {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let narrow = frame().w < 640.;
        let art_w = if narrow { 110. } else { 168. };
        let art_h = tiles::cover_height(art_w);
        let picture = ui
            .screen::<DiscoverScreen>()
            .and_then(|s| s.art.get(self.brief.cover.as_deref()?, art_h));
        let all = names(&self.brief, self.entry.as_ref());
        let title = all.first().cloned().unwrap_or_default();
        let head = (if frame().phone() { col() } else { row() })
            .w_full()
            .gap(if narrow { 14. } else { 22. })
            .items_start()
            .child(cover(picture, &title, art_w, art_h))
            .child(self.words(ui, &title, narrow));
        let mut content = col().w_full().gap(18.).pr(8.).child(head);
        if all.len() > 1 {
            // Sources may know it only by another name.
            let others = all.iter().skip(1).enumerate().map(|(i, name)| {
                let own = name.clone();
                chip(
                    format!("entry-name-{i}"),
                    name.clone(),
                    false,
                    move |ui, tx| search(ui, tx, own.clone()),
                )
                .max_w(300.)
            });
            content = content.child(
                col()
                    .w_full()
                    .gap(8.)
                    .child(label(t("discover-other-names"), body(12.5, 520.), c.ink3))
                    .child(row().w_full().gaps(6., 6.).flex_wrap().children(others)),
            );
        }
        content = match (&self.entry, &self.failed) {
            (Some(e), _) => {
                let text = e.description.clone().map(|d| {
                    label(d, body(13.5, 440.).lh((21. * frame().text).round()), c.ink2)
                        .w_full()
                        .wrap()
                        .selectable(true)
                });
                let genres = (!e.genres.is_empty()).then(|| {
                    row()
                        .w_full()
                        .gaps(5., 5.)
                        .flex_wrap()
                        .children(e.genres.iter().map(|g| tag(g.clone())))
                });
                content
                    .children(text)
                    .children(genres)
                    .children(Self::relations(e))
            }
            (None, Some(e)) => content.child(note(
                "entry-failed",
                &icons::WARNING,
                sumiya_i18n::error(e),
                None,
            )),
            (None, None) => {
                let ghost = |w: f32| el().h(10.).w_frac(w).radius(2.).fill(c.raised);
                content.child(
                    col()
                        .w_full()
                        .gap(11.)
                        .role("status")
                        .label(t("loading"))
                        .children([0.97, 0.92, 0.95, 0.5].map(ghost)),
                )
            }
        };
        let mut foot = Vec::new();
        if let Some(url) = self
            .entry
            .as_ref()
            .map(|e| e.page.clone())
            .filter(|u| u.starts_with("https://"))
        {
            foot.push(
                button("entry-page", t("discover-open-page"))
                    .quiet()
                    .glyph(&icons::GLOBE)
                    .on(move |_, tx| {
                        if let Err(e) = tx.open_url(&url) {
                            tracing::warn!("opening a page: {e:?}");
                        }
                    }),
            );
        }
        if frame().mobile {
            return crate::overlay::form("entry", title.into(), content.children(foot), None);
        }
        foot.push(button("dismiss", t("close")).quiet().on(|ui, _| {
            ui.dismiss();
        }));
        sheet_dialog(
            "entry",
            title,
            720.,
            dialog_scroll("entry-text", content),
            foot,
        )
    }
}
impl Drop for Card {
    fn drop(&mut self) {
        self.scope.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_metadata::Titles;

    #[test]
    fn closing_a_card_cancels_the_catalogue_request() {
        let mut overlays = crate::overlay::Overlays::default();
        let scope = CancellationToken::new();
        overlays.show(Card {
            brief: Brief::default(),
            entry: None,
            failed: None,
            scope: scope.clone(),
        });
        overlays.close_dialog();
        assert!(scope.is_cancelled());
    }

    #[test]
    fn every_name_once_and_the_best_first() {
        let titles = Titles {
            romaji: Some("Shingeki no Kyojin".into()),
            english: Some("Attack on Titan".into()),
            native: Some("進撃の巨人".into()),
        };
        let b = Brief {
            titles,
            ..Brief::default()
        };
        let synonyms = vec![
            "AoT".into(),
            "attack on titan".into(),
            "L’attacco dei giganti".into(),
            "SnK".into(),
        ];
        let e = Entry {
            synonyms,
            ..Entry::default()
        };
        assert_eq!(
            names(&b, Some(&e)),
            [
                "Attack on Titan",
                "Shingeki no Kyojin",
                "進撃の巨人",
                "AoT",
                "L’attacco dei giganti"
            ]
        );
        assert!(names(&Brief::default(), None).is_empty());
    }
}
