//! A result looked at without leaving the search: what it is about, its chapters, and the
//! choice of the source to read it from.
use super::{
    Address, SearchScreen, Side, on_work,
    results::{edition_name, found_words},
    screen,
};
use crate::{
    Reading, Route, Ui,
    kit::*,
    screens::{
        library::act,
        online::{
            health,
            web::{language, ways_out},
        },
        title::name_of,
    },
    state::At,
};
use sumiya_core::{Ctl, MangaId, Priority, Publication, SourceInfo};
use sumiya_i18n::{Named, date_short, t, t_args};
use sumiya_services::online::{Offer, Peek, Work};

/// Chapters listed before "all of them".
const FEW: usize = 8;
/// Sources listed before "the others".
const PLACES: usize = 5;

impl SearchScreen {
    pub(super) fn identity(&self, o: &Offer) -> Option<MangaId> {
        o.known
            .as_ref()
            .map(|k| k.id)
            .or_else(|| self.met.get(&(o.source, o.manga.url.clone())).map(|m| m.id))
    }
    /// The source to read a work from: the one chosen, one already in the library, or the
    /// first in a language the reader wants.
    pub(super) fn chosen_offer<'a>(&self, w: &'a Work) -> Option<&'a Offer> {
        let named = |a: &Address| {
            w.offers
                .iter()
                .find(|o| (o.source, &o.manga.url) == (a.0, &a.1))
        };
        self.chosen
            .get(&w.key)
            .and_then(named)
            .or_else(|| {
                w.offers
                    .iter()
                    .find(|o| o.known.as_ref().is_some_and(|k| k.favorite))
            })
            .or_else(|| w.offers.first())
    }
    pub(super) fn show_work(&mut self, ui: &mut Ui, key: u64) {
        self.open = Some(key);
        self.side = Some(Side::Preview);
        self.whole_text = false;
        self.whole_choice = false;
        self.look_closer(ui);
    }
    /// Ask for the description and the chapters of what the preview shows.
    pub(super) fn look_closer(&mut self, ui: &mut Ui) {
        let Some(w) = self.open.and_then(|key| self.work(key)) else {
            return;
        };
        let id = match self.chosen_offer(w) {
            Some(offer) => match self.identity(offer) {
                Some(id) => id,
                None => {
                    // It comes back here once it has one.
                    let list = vec![(offer.source, offer.manga.clone())];
                    self.introduce(ui, list);
                    return;
                }
            },
            None => match w.kept.first() {
                Some(m) => m.id,
                None => return,
            },
        };
        self.peek(ui, id, false);
    }
    fn peek(&mut self, ui: &mut Ui, id: MangaId, again: bool) {
        if self.peeks.get(&id).is_some_and(|p| p.is_none() || !again) {
            return;
        }
        self.peeks.insert(id, None);
        let (app, page) = (ui.app.clone(), self.ctx.page);
        let request = self.details.clone();
        let ctl = Ctl::new(Priority::Visible).cancel_with(request.clone());
        ui.work(
            &self.details,
            async move { app.peek(id, &ctl).await },
            move |ui, result, _| {
                if request.is_cancelled() {
                    return;
                }
                ui.with_page::<Self, _>(page, |s, _| {
                    if let Ok(found) = &result {
                        // The list learns how many chapters there are.
                        for o in s.works.iter_mut().flat_map(|w| &mut w.offers) {
                            if let Some(k) = o.known.as_mut().filter(|k| k.id == id) {
                                k.chapters = found.details.counts.total;
                                k.revision = found.details.manga.cover_revision;
                            }
                        }
                        for m in s.met.values_mut().filter(|m| m.id == id) {
                            m.counts = found.details.counts;
                            m.cover_revision = found.details.manga.cover_revision;
                        }
                    }
                    s.peeks.insert(id, Some(result));
                });
            },
        );
    }

    pub(super) fn preview(&self, ui: &Ui, w: &Work, width: f32) -> El {
        let c = p();
        let offer = self.chosen_offer(w);
        let id = offer.map_or_else(|| w.kept.first().map(|m| m.id), |o| self.identity(o));
        let peek = id.and_then(|id| self.peeks.get(&id));
        let found = peek.and_then(|p| p.as_ref()).and_then(|r| r.as_ref().ok());
        let art_w = if width < 380. { 104. } else { 132. };
        let art = found
            .map(|p| (p.details.manga.id, p.details.manga.cover_revision))
            .or_else(|| self.face_of(w))
            .and_then(|(id, revision)| ui.covers.get(id, revision, art_w));
        let mut facts: Vec<String> = Vec::new();
        if let Some(Peek { details, .. }) = found {
            if details.manga.publication != Publication::Unknown {
                facts.push(details.manga.publication.name().into_owned());
            }
            if details.counts.total > 0 {
                facts.push(t_args(
                    "chapters-count",
                    &[("count", &details.counts.total.to_string())],
                ));
            }
        } else if let Some(n) = w.chapters() {
            facts.push(t_args("chapters-count", &[("count", &n.to_string())]));
        }
        let mut names = col().grow(1.).shrink().min_w(0.).gap(6.).child(
            label(w.title.clone(), display(21., 640.), c.ink)
                .role("heading")
                .level(2)
                .w_full()
                .wrap()
                .max_lines(4),
        );
        if let Some(author) = found
            .and_then(|p| p.details.manga.author.clone())
            .or_else(|| w.author.clone())
        {
            names = names.child(
                label(author, body(13., 540.), c.ink2)
                    .w_full()
                    .wrap()
                    .max_lines(2),
            );
        }
        if !facts.is_empty() {
            names = names.child(
                label(facts.join(" · "), body(12.5, 460.), c.ink3)
                    .w_full()
                    .wrap(),
            );
        }
        if !w.editions.is_empty() {
            names = names.child(
                row()
                    .w_full()
                    .gaps(5., 5.)
                    .flex_wrap()
                    .children(w.editions.iter().map(|e| tag(edition_name(*e)))),
            );
        }
        if let Some(why) = &w.found_as {
            names = names.child(
                label(found_words(why), body(12., 480.), c.ink3)
                    .w_full()
                    .wrap(),
            );
        }
        let mut page = col()
            .w_full()
            .px(18.)
            .pb(28.)
            .gap(18.)
            .child(
                row()
                    .w_full()
                    .gap(16.)
                    .items_start()
                    .child(cover(art, &w.title, art_w, (art_w * 1.5).round()))
                    .child(names),
            )
            .child(self.actions(w, offer));
        if !w.offers.is_empty() {
            page = page.child(self.choice(w, offer));
        }
        if id.is_none()
            && let Some(o) = offer
        {
            let at = (o.source, o.manga.url.clone());
            if let Some(Some(e)) = self.meeting.get(&at) {
                let retry = button("preview-retry", t("retry")).on(move |ui, _| {
                    screen(ui, |s, ui| {
                        s.meeting.remove(&at);
                        s.look_closer(ui);
                    });
                });
                return page.child(note(
                    "preview-failed",
                    &icons::WARNING,
                    sumiya_i18n::error(e),
                    Some(retry),
                ));
            }
        }
        match peek {
            Some(Some(Err(e))) => {
                let retry = id.map(|id| {
                    button("preview-retry", t("retry")).on(move |ui, _| {
                        screen(ui, |s, ui| s.peek(ui, id, true));
                    })
                });
                page = page.child(note(
                    "preview-failed",
                    &icons::WARNING,
                    sumiya_i18n::error(e),
                    retry,
                ))
            }
            Some(Some(Ok(found))) => {
                if let Some(e) = &found.trouble {
                    page = page.child(self.preview_trouble(e, offer, id));
                }
                page = page
                    .children(self.synopsis(found))
                    .children(self.chapters(found));
            }
            _ => {
                let ghost = |w: f32| el().h(9.).w_frac(w).radius(2.).fill(c.surface);
                page = page.child(
                    col()
                        .key("preview-ghost")
                        .w_full()
                        .gap(10.)
                        .role("status")
                        .label(t("loading"))
                        .enter_delay(0.15)
                        .transition(transition(false))
                        .children([0.96, 0.9, 0.94, 0.6].map(ghost)),
                );
            }
        }
        page
    }
    fn preview_trouble(
        &self,
        e: &sumiya_core::Error,
        offer: Option<&Offer>,
        id: Option<MangaId>,
    ) -> El {
        let info = offer.and_then(|o| self.sources.iter().find(|s| s.id == o.source));
        let ways = info.map(|info: &SourceInfo| {
            row()
                .gaps(6., 6.)
                .flex_wrap()
                .children(ways_out(e, info, false, move |ui, _| {
                    if let Some(id) = id {
                        screen(ui, |s, ui| s.peek(ui, id, true));
                    }
                }))
        });
        note(
            "preview-failed",
            &icons::WARNING,
            sumiya_i18n::error(e),
            ways,
        )
    }
    fn actions(&self, w: &Work, offer: Option<&Offer>) -> El {
        let own = offer.is_none_or(|o| o.known.as_ref().is_some_and(|k| k.favorite));
        let work_key = w.key;
        let open = |primary: bool| {
            let face = button("preview-open", t("search-open-page")).glyph(&icons::OPEN);
            if primary { face.primary() } else { face }.on(move |ui, _| {
                on_work(ui, work_key, |s, ui, w| s.open_page(ui, w, false));
            })
        };
        let mut line = row().w_full().gaps(8., 8.).flex_wrap();
        if own {
            line = line.child(open(true));
        } else {
            // Another edition is already there: say what adding this one means.
            let key = if w.is_kept() {
                "search-add-edition"
            } else {
                "library-add"
            };
            line = line
                .child(
                    button("preview-add", t(key))
                        .primary()
                        .glyph(&icons::PLUS)
                        .on(move |ui, _| on_work(ui, work_key, Self::keep)),
                )
                .child(open(false));
        }
        line
    }
    /// Which source to read from. The choice decides what is added and opened.
    fn choice(&self, w: &Work, chosen: Option<&Offer>) -> El {
        let c = p();
        let key = w.key;
        let mut list = col()
            .w_full()
            .role("radiogroup")
            .label(t("search-read-from"));
        // Those in the reader's languages come first; the chosen one is always on show.
        let mut offers: Vec<&Offer> = w.offers.iter().collect();
        offers.sort_by_key(|o| !self.speaks(&o.language));
        let hidden = if self.whole_choice {
            0
        } else {
            offers.len().saturating_sub(PLACES + 1)
        };
        if hidden > 0 {
            let rest = offers.split_off(PLACES);
            offers.extend(rest.into_iter().find(|o| chosen == Some(*o)));
        }
        let hidden = w.offers.len() - offers.len();
        for o in offers {
            let on = chosen == Some(o);
            let address = (o.source, o.manga.url.clone());
            let info = self.sources.iter().find(|s| s.id == o.source);
            let count = o
                .known
                .as_ref()
                .map(|k| k.chapters)
                .or_else(|| self.met.get(&address).map(|m| m.counts.total))
                .filter(|n| *n > 0);
            let own = o.known.as_ref().is_some_and(|k| k.favorite);
            // One source may have it twice: tell the two apart.
            let twins: Vec<&Offer> = w.offers.iter().filter(|t| t.source == o.source).collect();
            let mark = match twins.iter().position(|t| t.manga.url == o.manga.url) {
                Some(_) if twins.iter().any(|t| t.manga.title != o.manga.title) => {
                    Some(o.manga.title.clone())
                }
                Some(n) if n > 0 => Some((n + 1).to_string()),
                _ => None,
            };
            let mut line = row()
                .key(format!("offer-{}-{}", o.source, address_hash(&o.manga.url)))
                .role("radio")
                .label(format!(
                    "{}, {}",
                    o.source_name,
                    sumiya_i18n::language_name(&o.language)
                ))
                .checked(on)
                .focusable(true)
                .w_full()
                .min_h((38. * frame().text).round())
                .px(8.)
                .gap(10.)
                .center_y()
                .border_sides([0., 0., 1., 0.], c.line)
                .hover(c.hover)
                .cursor(Cursor::Pointer)
                .child(
                    row()
                        .size(16., 16.)
                        .center()
                        .radius(8.)
                        .border(1.5, if on { c.accent } else { c.line_strong })
                        .children(on.then(|| el().size(7., 7.).radius(3.5).fill(c.accent))),
                )
                .child(
                    label(
                        o.source_name.clone(),
                        body(13., if on { 620. } else { 520. }),
                        c.ink,
                    )
                    .shrink()
                    .truncate(),
                )
                .child(language(&o.language))
                .children(mark.map(|m| label(m, body(12., 460.), c.ink3).shrink().truncate()));
            // Only what would make one choose another.
            let verdict = info.map(|i| health::Verdict::of(&i.health));
            if let (Some(info), Some(verdict)) = (
                info,
                verdict.filter(|v| v.is_trouble() || *v == health::Verdict::Slow),
            ) {
                line = line.child(health::dot(verdict).help(health::line(&info.health)));
            }
            line = line.child(el().grow(1.));
            if own {
                line = line.child(
                    icon(&icons::CHECK, 13.)
                        .color(c.accent_ink)
                        .help(t("library-in")),
                );
            }
            if let Some(n) = count {
                line = line.child(
                    label(
                        t_args("chapters-count", &[("count", &n.to_string())]),
                        body(12., 480.),
                        c.ink3,
                    )
                    .nowrap(),
                );
            }
            list = list.child(line.on_press(move |ui: &mut Ui| {
                let address = address.clone();
                screen(ui, |s, ui| {
                    s.chosen.insert(key, address);
                    s.whole_text = false;
                    s.look_closer(ui);
                });
            }));
        }
        if hidden > 0 {
            let words = t_args("search-more-sources", &[("count", &hidden.to_string())]);
            list = list.child(
                row().pt(4.).child(
                    button("preview-sources", words)
                        .quiet()
                        .on(|ui, _| screen(ui, |s, _| s.whole_choice = true))
                        .ml(-8.),
                ),
            );
        }
        let title = if w.offers.len() > 1 {
            "search-read-from"
        } else {
            "source"
        };
        col()
            .w_full()
            .gap(4.)
            .child(label(t(title), display(15.5, 620.), c.ink))
            .child(list)
    }
    fn synopsis(&self, found: &Peek) -> Option<El> {
        let c = p();
        let text = found
            .details
            .manga
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        let long = text.chars().count() > 340;
        let words = label(
            text.to_owned(),
            body(13., 440.).lh((20. * frame().text).round()),
            c.ink2,
        )
        .w_full()
        .wrap()
        .selectable(true);
        let words = if long && !self.whole_text {
            words.max_lines(6)
        } else {
            words
        };
        let mut block = col().w_full().gap(8.).child(words);
        if long {
            let key = if self.whole_text {
                "less"
            } else {
                "title-synopsis-more"
            };
            block = block.child(
                row().child(
                    button("preview-more", t(key))
                        .quiet()
                        .on(|ui, _| screen(ui, |s, _| s.whole_text ^= true))
                        .ml(-13.),
                ),
            );
        }
        if !found.details.manga.genres.is_empty() {
            block = block.child(
                row().w_full().gaps(5., 5.).flex_wrap().children(
                    found
                        .details
                        .manga
                        .genres
                        .iter()
                        .take(10)
                        .map(|g| tag(g.clone())),
                ),
            );
        }
        Some(block)
    }
    fn chapters(&self, found: &Peek) -> Option<El> {
        let c = p();
        let all = &found.details.chapters;
        if all.is_empty() {
            return found
                .trouble
                .is_none()
                .then(|| label(t("title-no-chapters"), body(13., 480.), c.ink3));
        }
        let manga = found.details.manga.id;
        let mut list = col().w_full();
        for ch in all.iter().take(FEW) {
            let id = ch.id;
            list = list.child(
                row()
                    .key(format!("preview-chapter-{id}"))
                    .role("button")
                    .label(name_of(ch))
                    .focusable(true)
                    .w_full()
                    .min_h((34. * frame().text).round())
                    .px(8.)
                    .gap(10.)
                    .center_y()
                    .border_sides([0., 0., 1., 0.], c.line)
                    .hover(c.hover)
                    .cursor(Cursor::Pointer)
                    .child(
                        label(
                            name_of(ch),
                            body(13., 500.),
                            if ch.finished { c.ink3 } else { c.ink },
                        )
                        .grow(1.)
                        .shrink()
                        .truncate(),
                    )
                    .children(
                        ch.uploaded
                            .map(|at| label(date_short(at), body(12., 460.), c.ink3).nowrap()),
                    )
                    .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                        let to = Route::Read(Reading {
                            chapter: id,
                            at: At::Resume,
                        });
                        if tx.mods().cmd {
                            ui.open_tab(to, false)
                        } else {
                            ui.go(to)
                        }
                    }),
            );
        }
        let head = row()
            .w_full()
            .center_y()
            .child(label(t("chapters"), display(15.5, 620.), c.ink).grow(1.))
            .child(
                button(
                    "preview-read",
                    t(if found.details.counts.visited.is_some() {
                        "title-resume"
                    } else {
                        "title-read"
                    }),
                )
                .quiet()
                .glyph(&icons::PLAY)
                .on(move |ui, _| act::resume(ui, manga)),
            );
        let mut block = col().w_full().gap(4.).child(head).child(list);
        if all.len() > FEW {
            let words = t_args("search-all-chapters", &[("count", &all.len().to_string())]);
            block = block.child(
                row().pt(6.).child(
                    button("preview-all", words)
                        .quiet()
                        .on(move |ui, _| ui.go(Route::Manga(manga)))
                        .ml(-13.),
                ),
            );
        }
        Some(block)
    }
}
/// Two titles of one source can be the same work, and keys must differ.
fn address_hash(url: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut state = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut state);
    state.finish()
}
