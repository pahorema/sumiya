//! The head of a title's page: its cover, large, on a wash of the cover's own colours.
use super::{TitleScreen, edit, migrate, name_of, read, screen, under};
use crate::{
    Ui,
    kit::*,
    overlay::Item,
    screens::library::{act, filters::pick_of, show, tiles},
    state::At,
};
use sumiya_core::{ContentKind, MangaSummary, Publication, ReadingState, RuleField};
use sumiya_downloads::Pick;
use sumiya_i18n::{Named, language_name, number, t, t_args};
use sumiya_services::Change;

impl TitleScreen {
    pub(super) fn head(&self, ui: &Ui, width: f32, g: f32) -> El {
        let c = p();
        let wide = width >= 720.;
        let (cw, ch) = match width {
            w if w >= 1300. => (256., 384.),
            w if w >= 960. => (224., 336.),
            w if w >= 720. => (184., 276.),
            w if w >= 520. => (136., 204.),
            _ => (112., 168.),
        };
        let mut head = el().key("head").w_full();
        if let Some((_, image)) = &self.backdrop {
            head = head.child(
                el().key("wash")
                    .pin(Some(0.), Some(0.), Some(0.), Some(0.))
                    .pixels_fit(image.pixels(), rune::SurfaceFit::Stretch)
                    .transition(transition(false))
                    .inert()
                    .a11y_hidden(),
            );
        }
        let Some(m) = &self.seed else {
            return head.child(
                row().w_full().px(g).pt(28.).pb(26.).gap(32.).child(
                    el().size(cw, ch)
                        .radius(3.)
                        .fill(c.surface)
                        .transition(transition(false))
                        .enter_delay(0.15),
                ),
            );
        };
        let art = cover(ui.covers.get(m.id, m.cover_revision, cw), &m.title, cw, ch)
            .key("cover")
            .matched(format!("cover-{}", m.id))
            .shadow(6., 18., c.shadow)
            .shadow(20., 50., c.shadow);
        let art = el().key("head-art").size(cw, ch).child(art);
        let gap = if width >= 1300. {
            40.
        } else if wide {
            30.
        } else {
            18.
        };
        let words = width - cw - gap;
        let names = self.names(m, width, words);
        // The parts keep their names while the page fills in: the cover may be in flight.
        if wide {
            head.child(
                row()
                    .key("head-body")
                    .w_full()
                    .px(g)
                    .pt(30.)
                    .pb(28.)
                    .gap(gap)
                    .items_start()
                    .child(art)
                    .child(
                        col()
                            .grow(1.)
                            .shrink()
                            .min_w(0.)
                            .min_h(ch)
                            .gap(12.)
                            .child(names)
                            .child(self.story(4))
                            .child(self.genres(m, words))
                            .child(el().grow(1.))
                            .child(self.actions(m, words)),
                    ),
            )
        } else {
            head.child(
                col()
                    .key("head-body")
                    .w_full()
                    .px(g)
                    .pt(18.)
                    .pb(18.)
                    .gap(14.)
                    .child(
                        row()
                            .key("head-top")
                            .w_full()
                            .gap(gap)
                            .items_start()
                            .child(art)
                            .child(col().grow(1.).shrink().min_w(0.).child(names)),
                    )
                    .child(self.actions(m, width))
                    .child(self.story(3))
                    .child(self.genres(m, width)),
            )
        }
    }

    fn names(&self, m: &MangaSummary, width: f32, words: f32) -> El {
        let c = p();
        let id = m.id;
        let mut facts: Vec<String> = Vec::new();
        if m.kind != ContentKind::Unknown {
            facts.push(m.kind.name().into_owned());
        }
        if m.publication != Publication::Unknown {
            facts.push(m.publication.name().into_owned());
        }
        facts.extend(m.year.map(|y| y.to_string()));
        facts.extend(m.language.as_deref().map(language_name));
        let size = match width {
            w if w >= 1300. => 46.,
            w if w >= 720. => 38.,
            _ => 27.,
        };
        // A very long title should not push everything else off the page.
        let size = if m.title.chars().count() > 60 {
            size * 0.72
        } else {
            size
        };
        let mut names = col().w_full().gap(7.);
        if !facts.is_empty() {
            names = names.child(
                label(facts.join("  ·  "), body(12.5, 560.), c.ink2)
                    .w_full()
                    .wrap(),
            );
        }
        names = names.child(
            label(m.title.clone(), display(size, 650.), c.ink)
                .role("heading")
                .level(1)
                .w_full()
                .wrap()
                .max_lines(4)
                .help_when_truncated(m.title.clone())
                .selectable(true),
        );
        let others = self.other_names();
        if !others.is_empty() {
            let all = others.join("  /  ");
            names = names.child(
                label(all.clone(), body(13., 460.), c.ink2)
                    .w_full()
                    .truncate()
                    .help_when_truncated(all),
            );
        }
        names = names.child(people(m, words));
        let state = m.state;
        let stand = if state == ReadingState::Unset {
            t("title-state")
        } else {
            state.name()
        };
        names.child(
            row()
                .w_full()
                .gaps(6., 14.)
                .pt(2.)
                .center_y()
                .flex_wrap()
                .child(stars("title-stars", m.rating, move |ui, value| {
                    act::change_quietly(ui, vec![id], Change::Rating(value));
                }))
                .child(quiet_menu(
                    "title-state-menu",
                    stand,
                    state != ReadingState::Unset,
                    move |_, tx| {
                        under(tx, "title-state-menu", act::states(&[id], Some(state)));
                    },
                ))
                .children(
                    self.page
                        .iter()
                        .flat_map(|p| &p.tracked)
                        .map(|service| tag(service_name(service))),
                ),
        )
    }

    fn story(&self, lines: usize) -> El {
        let c = p();
        let Some(page) = &self.page else { return el() };
        let text = page
            .details
            .manga
            .description
            .as_deref()
            .unwrap_or_default();
        if text.is_empty() {
            return el();
        }
        let long = text.chars().count() > lines * 95 || text.lines().count() > lines;
        let open = self.told;
        let mut story = label(
            text.to_owned(),
            body(13.5, 440.).lh((21. * frame().text).round()),
            c.ink,
        )
        .w_full()
        .max_w(860.)
        .wrap()
        .selectable(true);
        // A short synopsis may wrap onto more lines in a narrow column or with
        // larger type. Never clip it without a way to see the rest.
        if long && !open {
            story = story.max_lines(lines);
        }
        let mut block = col().w_full().gap(4.).child(story);
        if long {
            block = block.child(
                row()
                    .key("story-more")
                    .role("button")
                    .label(t(if open { "less" } else { "more" }))
                    .expanded(open)
                    .focusable(true)
                    .h(touch(24., 40.))
                    .gap(5.)
                    .center_y()
                    .self_start()
                    .cursor(Cursor::Pointer)
                    .child(label(
                        t(if open { "less" } else { "more" }),
                        body(12.5, 620.),
                        c.accent_ink,
                    ))
                    .child(
                        icon(&icons::DOWN, 13.)
                            .color(c.accent_ink)
                            .icon_rotation(if open { std::f32::consts::PI } else { 0. }),
                    )
                    .on_press(|ui: &mut Ui| screen(ui, |s, _| s.told = !s.told)),
            );
        }
        block
    }

    fn genres(&self, m: &MangaSummary, width: f32) -> El {
        let c = p();
        if m.genres.is_empty() {
            return el();
        }
        row()
            .w_full()
            .gaps(6., 6.)
            .flex_wrap()
            .children(m.genres.iter().take(24).enumerate().map(|(i, genre)| {
                let name = genre.clone();
                row()
                    .key(format!("genre-{i}"))
                    .role("link")
                    .label(genre.clone())
                    .focusable(true)
                    .h((touch(24., 36.) * frame().text).round())
                    .px(8.)
                    .center()
                    .radius(3.)
                    .fill(c.ink.alpha(0.07))
                    .hover(c.hover)
                    .cursor(Cursor::Pointer)
                    .child(
                        label(genre.clone(), body(12., 520.), c.ink2)
                            .max_w(width - 16.)
                            .truncate()
                            .help_when_truncated(genre.clone()),
                    )
                    .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                        show(ui, tx, pick_of(RuleField::Genre, &name, None))
                    })
            }))
    }

    /// Start or go on, and what else one comes here for.
    fn actions(&self, m: &MangaSummary, width: f32) -> El {
        let c = p();
        let mut line = row().w_full().gaps(8., 8.).center_y().flex_wrap();
        if let Some(page) = &self.page {
            let resume = page.resume;
            let chapter = resume.and_then(|r| self.chapter(r.chapter)).or_else(|| {
                self.chapters()
                    .iter()
                    .rfind(|chapter| !self.look.hides(chapter))
            });
            if let Some(chapter) = chapter {
                let (caption, primary) = match resume {
                    Some(r) if r.started => ("title-resume", true),
                    Some(_) if m.counts.visited.is_some() => ("title-go-on", true),
                    Some(_) => ("title-read", true),
                    None => ("title-read-again", false),
                };
                let at = resume.filter(|r| r.started).map(|r| match chapter.pages {
                    Some(pages) => t_args(
                        "chapter-page-of",
                        &[
                            ("page", &(r.page + 1).to_string()),
                            ("pages", &pages.to_string()),
                        ],
                    ),
                    None => format!("{} {}", t("page"), r.page + 1),
                });
                let target = chapter.id;
                let again = resume.is_none();
                let (fill, ink) = if primary {
                    (c.accent, c.on_accent)
                } else {
                    (c.raised, c.ink)
                };
                let mut words = col()
                    .shrink()
                    .min_w(0.)
                    .gap(1.)
                    .child(label(t(caption), body(11.5, 640.), ink.alpha(0.72)).nowrap());
                let name = name_of(chapter);
                let description = format!("{}: {name}", t(caption));
                words = words.child(
                    label(name.clone(), display(17., 640.), ink)
                        .truncate()
                        .help_when_truncated(name),
                );
                let mut face = row()
                    .key("title-go")
                    .role("button")
                    .label(description)
                    .focusable(true)
                    .h((50. * frame().text).round())
                    .max_w(if width < 560. { width } else { 440. })
                    .px(16.)
                    .gap(13.)
                    .center_y()
                    .radius(4.)
                    .fill(fill)
                    .hover(if primary {
                        Color::BLACK.alpha(0.08)
                    } else {
                        c.hover
                    })
                    .press(c.press)
                    .press_scale(0.985)
                    .cursor(Cursor::Pointer)
                    .child(icon(&icons::PLAY, 18.).color(ink))
                    .child(words.grow(1.));
                if let Some(at) = at {
                    face = face.child(
                        label(at.clone(), figures(13.5, 600.), ink.alpha(0.85))
                            .max_w(width.min(440.) * 0.4)
                            .truncate()
                            .help_when_truncated(at)
                            .ml(8.),
                    );
                }
                if width < 520. {
                    face = face.w_full();
                }
                line = line.child(face.on_press(move |ui: &mut Ui| {
                    read(ui, target, if again { At::Page(0) } else { At::Resume })
                }));
            }
        }
        if frame().mobile {
            line
        } else {
            line.child(self.secondary(m, width))
        }
    }

    pub(super) fn secondary(&self, m: &MangaSummary, width: f32) -> El {
        let c = p();
        let id = m.id;
        let local = m.source.is_local();
        let kept = m.favorite;
        let (key, caption, glyph) = if kept {
            ("title-kept", t("library-in"), &icons::CHECK)
        } else {
            ("title-keep", t("library-add"), &icons::PLUS)
        };
        let press = move |ui: &mut Ui, _: &mut Tx| {
            if kept {
                act::remove(ui, vec![id]);
            } else {
                act::change(ui, vec![id], Change::Kept(true));
            }
        };
        // Reserve Back and the trailing tools before deciding whether the label fits.
        let space = room() - 56. - if local { 1. } else { 3. } * (48. + 4.);
        let keep = if frame().mobile
            && rune::text::measure(&caption, &[], body(13., 600.), None).0 + 45. > space
        {
            tool_state(key, glyph, caption, kept, press)
        } else {
            button(key, caption).glyph(glyph).on(press)
        };
        let mut actions = row().gap(touch(8., 4.)).center_y().child(keep);
        if !local {
            actions = actions.child(tool(
                "title-download",
                &icons::DOWNLOAD,
                t("chapter-download"),
                move |ui, tx| {
                    let items = ui
                        .screen::<Self>()
                        .map(Self::download_items)
                        .unwrap_or_default();
                    under(tx, "title-download", items);
                },
            ));
            actions = actions.child(if self.refreshing {
                let side = touch(32., 48.);
                row().size(side, side).center().child(spinner(17., c.ink2))
            } else {
                tool(
                    "title-refresh",
                    &icons::REFRESH,
                    t("title-refresh"),
                    |ui, _| screen(ui, |s, ui| s.refresh(ui, true)),
                )
            });
        }
        // On a narrow page these two are only in the menu.
        let roomy = width >= 690. && !frame().mobile;
        if roomy {
            actions = actions.child(tool(
                "title-edit-open",
                &icons::EDIT,
                t("title-edit"),
                move |ui, _| edit::open(ui, vec![id]),
            ));
        }
        if roomy
            && m.favorite
            && (!local
                || self
                    .page
                    .as_ref()
                    .is_some_and(|p| !p.details.editions.is_empty()))
        {
            actions = actions.child(tool(
                "title-migrate-open",
                &icons::MIGRATE,
                t("title-migrate"),
                move |ui, _| migrate::open(ui, id),
            ));
        }
        actions.child(tool("title-more", &icons::MORE, t("more"), move |_, tx| {
            tx.read_layout(
                "title-more",
                move |ui: &mut Ui, at: Option<[f32; 4]>, _: &mut Tx| {
                    let [x, y, _, h] = at.unwrap_or([0.; 4]);
                    act::menu(ui, vec![id], (x, y + h + 4.), act::From::Page);
                },
            );
        }))
    }

    pub(super) fn download_items(&self) -> Vec<Item> {
        let id = self.id;
        let mut items = act::downloads(&[id]);
        items.push(Item::new(
            "download-range",
            t("chapter-download-range"),
            super::list::Range::open,
        ));
        let mut volumes: Vec<f64> = self.chapters().iter().filter_map(|c| c.volume).collect();
        volumes.sort_by(f64::total_cmp);
        volumes.dedup();
        if !volumes.is_empty() && volumes.len() <= 14 {
            let list = volumes
                .into_iter()
                .map(|volume| {
                    let name = t_args("chapter-volume", &[("volume", &number(volume))]);
                    Item::new(format!("download-volume-{volume}"), name, move |ui, _| {
                        act::download(ui, vec![Pick::Volume { manga: id, volume }]);
                    })
                })
                .collect();
            items.push(Item::sub(
                "download-volume",
                t("chapter-download-volume"),
                list,
            ));
        }
        let saved: Vec<_> = self
            .chapters()
            .iter()
            .filter(|c| c.offline)
            .map(|c| c.id)
            .collect();
        if !saved.is_empty() {
            items.push(Item::rule());
            items.push(
                Item::new(
                    "download-delete",
                    t("chapter-download-delete"),
                    move |ui, _| super::list::ask_delete(ui, saved.clone()),
                )
                .glyph(&icons::TRASH)
                .danger(),
            );
        }
        items
    }
}

fn people(m: &MangaSummary, width: f32) -> El {
    let c = p();
    let mut line = row().w_full().gaps(4., 6.).center_y().flex_wrap();
    let mut seen: Vec<String> = Vec::new();
    for (field, names) in [
        (RuleField::Author, &m.author),
        (RuleField::Artist, &m.artist),
    ] {
        for name in names
            .iter()
            .flat_map(|n| n.split([',', ';']))
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            if seen.iter().any(|s| s.eq_ignore_ascii_case(name)) {
                continue;
            }
            seen.push(name.to_owned());
            let who = name.to_owned();
            line = line.child(
                row()
                    .key(format!("person-{}", seen.len()))
                    .role("link")
                    .label(format!("{}: {name}", field.name()))
                    .help(t_args("title-by-person", &[("name", name)]))
                    .focusable(true)
                    .h((24. * frame().text).round())
                    .px(5.)
                    .center()
                    .radius(3.)
                    .hover(c.hover)
                    .cursor(Cursor::Pointer)
                    .child(
                        label(name.to_owned(), body(14., 600.), c.ink)
                            .max_w(width - 10.)
                            .truncate(),
                    )
                    .on_press(move |ui: &mut Ui, tx: &mut Tx| {
                        show(ui, tx, pick_of(field, &who, None))
                    }),
            );
        }
    }
    let from = tiles::source(m);
    line.child(
        label(from.clone(), body(13., 480.), c.ink2)
            .max_w(width - 6.)
            .truncate()
            .help_when_truncated(from)
            .ml(if seen.is_empty() { 0. } else { 6. }),
    )
    .ml(if seen.is_empty() { 0. } else { -5. })
}

/// A word that opens a menu.
fn quiet_menu(
    key: &'static str,
    title: Cow<'static, str>,
    on: bool,
    press: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    let c = p();
    row()
        .key(key)
        .role("button")
        .label(title.clone())
        .has_popup(rune::HasPopup::Menu)
        .focusable(true)
        .h((touch(28., 40.) * frame().text).round())
        .pl(10.)
        .pr(7.)
        .gap(6.)
        .center_y()
        .radius(3.)
        .fill(if on { c.accent_soft } else { c.ink.alpha(0.07) })
        .hover(c.hover)
        .press(c.press)
        .cursor(Cursor::Pointer)
        .child(
            label(
                title,
                body(12.5, 580.),
                if on { c.accent_ink } else { c.ink2 },
            )
            .nowrap(),
        )
        .child(icon(&icons::DOWN, 13.).color(if on { c.accent_ink } else { c.ink3 }))
        .on_press(press)
}
fn service_name(service: &str) -> String {
    match service {
        "anilist" => "AniList".to_owned(),
        "myanimelist" | "mal" => "MyAnimeList".to_owned(),
        other => other.to_owned(),
    }
}
/// Sources wrap their synopses in tags and leave long runs of blank lines.
pub(super) fn tidy(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((before, after)) = rest.split_once('<') {
        out.push_str(before);
        if !after.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/') {
            out.push('<');
            rest = after;
            continue;
        }
        // An unmatched `<` is text, not the start of a tag.
        let Some((tag, tail)) = after.split_once('>') else {
            out.push('<');
            rest = after;
            break;
        };
        let tag = tag.trim_end_matches('/').trim_end();
        if tag.eq_ignore_ascii_case("br") || tag.eq_ignore_ascii_case("/p") {
            out.push('\n');
        }
        rest = tail;
    }
    out.push_str(rest);
    let mut lines: Vec<&str> = Vec::new();
    for line in out.lines().map(str::trim) {
        if !(line.is_empty() && lines.last().is_none_or(|l| l.is_empty())) {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::tidy;
    #[test]
    fn synopses_lose_their_markup() {
        assert_eq!(
            tidy("<p>One.</p><br><br><br>\n\nTwo <i>three</i>"),
            "One.\n\nTwo three"
        );
        assert_eq!(tidy("a < b and 3 <4"), "a < b and 3 <4");
        assert_eq!(tidy("  \n\n  "), "");
        assert_eq!(tidy("È <b"), "È <b");
        assert_eq!(tidy("<p>One</p><p>Two<BR />Three</p>"), "One\nTwo\nThree");
    }
}
